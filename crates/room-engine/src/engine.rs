//! One room: its store, knobs, router and walls (design §5.1, §5.2;
//! retarget Task 4).
//!
//! [`Engine::start`] records the room's first events: `room.started`, then
//! the day-1 cast's births, v1 philosophies, seats and seed memories, then
//! the operator's starter nudge. Every event carries the room id
//! (`session_id`), so they all land in the room's `events.jsonl`. Turns
//! are taken by [`crate::turn::take_turn`]; the day loop (plan Task 6)
//! drives it.

use std::sync::Arc;

use room_core::config::{OuterConfig, RoomKnobs, SeedMemories};
use room_core::event::{Actor, By, ByKind, NewEvent, Provenance};
use room_core::id::{MemoryId, PersonaId, RoomId, SessionId, prefix};
use room_core::kinds::{
    BirthKind, EventKind, HumanNudged, KillPulled, MemoryKind, MemoryWritten, Mutation,
    PersonaBorn, PersonaSeated, PersonaVersioned, RoomStarted, RuleSnapshot, Seat,
};
use room_core::search::WebSearch;
use room_core::seed::Seed;
use room_llm::{Router, RouterError};
use room_store::{Store, StoreError};
use room_tools::KillSwitch;

use crate::personas::{INNOVATOR_ID, MODERATOR_ID, SeedError, draw_cast, seed_evidence};

/// Importance of a seed memory (1–10).
pub const SEED_MEMORY_IMPORTANCE: u8 = 5;
/// Importance of the operator's starter nudge as the Moderator's memory.
pub const NUDGE_IMPORTANCE: u8 = 8;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    /// The kill switch is pulled; `kill.pulled` was recorded once. Every
    /// later turn returns this without calling the router.
    #[error("kill switch pulled")]
    Killed,
    /// A budget wall clamped a call; `room.paused` was recorded. Latches
    /// (v0 Task 6): every later turn returns it without calling the router.
    #[error("room paused: {reason}")]
    Paused { reason: String },
    /// The store already holds a room (ruling D4). `personas.persona_id`
    /// and `rules.rule_id` are global keys in v0, so a second room in one
    /// DB would fail mid-start; nothing is written.
    #[error("room.db already holds a room; use `room resume`")]
    RoomExists,
    /// The cast cannot be drawn from these seeds and knobs.
    #[error("cannot seat the room: {0}")]
    Cast(String),
    #[error("{0} is not a living persona of this room")]
    UnknownPersona(PersonaId),
    // v0 Task 6
    /// A sandbox rule is missing or does not fit its schema.
    #[error("rules: {0}")]
    Rules(String),
    // v0 Task 7
    /// A memory write was refused (empty text, importance outside 1–10).
    #[error("memory: {0}")]
    Memory(String),
    #[error(transparent)]
    Router(RouterError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Seed(#[from] SeedError),
}

/// What a new room is seeded with; the rest comes from `room.toml`.
#[derive(Debug, Clone)]
pub struct RoomSetup {
    pub room_id: RoomId,
    /// Recorded in `room.started`; drives every seeded draw (design §5.11).
    pub rng_seed: u64,
    /// The seed library, e.g. `personas::load_seeds("seeds/personas")`.
    pub seeds: Vec<Seed>,
    /// `room nudge "<text>"`: lands as the Moderator's first memory.
    pub nudge: Option<String>,
}

/// One running room. Fields are public so later tasks (tools, day loop,
/// memory, evolution) can build on it; `killed` is private so only the
/// engine sets it.
pub struct Engine {
    pub store: Store,
    pub knobs: RoomKnobs,
    pub router: Router,
    pub search: Arc<dyn WebSearch>,
    pub kill: Arc<KillSwitch>,
    pub room_id: RoomId,
    pub rng_seed: u64,
    /// The sim day the next turn is recorded under. Starts at 1; the day
    /// loop (plan Task 6) advances it.
    pub day: u32,
    /// The round within `day` the next turn is recorded under. Starts at 1.
    pub round: u32,
    /// The day-1 cast in seating order (fixed seats first).
    pub cast: Vec<Seed>,
    /// The whole seed library (immigrant births draw from it, plan Task 10).
    pub library: Vec<Seed>,
    killed: bool,
    // v0 Task 6
    /// Set by the first budget clamp; `room resume` (plan Task 12) clears it.
    paused: Option<String>,
}

/// A `rooms` row exists, or a cast member is already born in this DB.
fn holds_a_room(store: &Store, cast: &[Seed]) -> Result<bool, StoreError> {
    let conn = store.conn();
    let rooms: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM rooms)", [], |r| r.get(0))?;
    if rooms {
        return Ok(true);
    }
    for seed in cast {
        let born: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM personas WHERE persona_id = ?1)",
            [seed.id.as_str()],
            |r| r.get(0),
        )?;
        if born {
            return Ok(true);
        }
    }
    Ok(false)
}

fn seed_provenance(seed: &Seed) -> Provenance {
    Provenance {
        by: By {
            kind: ByKind::System,
            id: "seed".into(),
            via: "seed".into(),
        },
        reason: "seed".into(),
        evidence: vec![seed_evidence(seed)],
    }
}

impl Engine {
    /// Starts a new room in `store`: `room.started { rng_seed, seating,
    /// rules, config }` (config from the parsed `cfg`, never env), then per
    /// cast member `persona.born` (seed, generation 0) → `persona.versioned`
    /// v1 (caused by the birth) → `persona.seated`, then its seed memories
    /// as `memory.written` (episodic, importance 5, day 0) when
    /// `social.seed_memories = "rich"`; then, with a nudge, `human.nudged`
    /// and the Moderator's `from_human` memory, both from the operator.
    ///
    /// Moderator is always fixed; Innovator is fixed unless
    /// `social.innovator_fixed = false`. Refuses a population below the
    /// fixed seats or above the library, and a library without a Moderator.
    /// Refuses ([`EngineError::RoomExists`]) a store that already holds a
    /// room or any cast persona, before writing anything (ruling D4).
    pub fn start(
        store: Store,
        cfg: &OuterConfig,
        router: Router,
        search: Arc<dyn WebSearch>,
        kill: Arc<KillSwitch>,
        setup: RoomSetup,
    ) -> Result<Engine, EngineError> {
        let knobs = cfg.knobs.clone();
        let RoomSetup {
            room_id,
            rng_seed,
            seeds,
            nudge,
        } = setup;
        let library: Vec<Seed> = seeds
            .into_iter()
            .map(|mut s| {
                if s.id.as_str() == MODERATOR_ID {
                    s.fixed = true;
                } else if s.id.as_str() == INNOVATOR_ID {
                    s.fixed = knobs.social.innovator_fixed;
                }
                s
            })
            .collect();
        if !library.iter().any(|s| s.id.as_str() == MODERATOR_ID) {
            return Err(EngineError::Cast(
                "the seed library has no moderator".into(),
            ));
        }
        let population = usize::try_from(knobs.world.population).unwrap_or(usize::MAX);
        let fixed = library.iter().filter(|s| s.fixed).count();
        if population < fixed || population > library.len() {
            return Err(EngineError::Cast(format!(
                "population {population} must be between the {fixed} fixed seats and the {} seeds",
                library.len()
            )));
        }
        let cast = draw_cast(&library, population, rng_seed);
        // Ruling D4: refuse before appending anything.
        if holds_a_room(&store, &cast)? {
            return Err(EngineError::RoomExists);
        }

        let mut engine = Engine {
            store,
            knobs,
            router,
            search,
            kill,
            room_id,
            rng_seed,
            day: 1,
            round: 1,
            cast,
            library,
            killed: false,
            paused: None,
        };
        let started = RoomStarted {
            rng_seed,
            seating: engine
                .cast
                .iter()
                .map(|s| Seat {
                    persona_id: s.id.clone(),
                    version: 1,
                })
                .collect(),
            rules: engine
                .knobs
                .sandbox_rule_seeds()
                .into_iter()
                .map(|(rule, value)| RuleSnapshot {
                    rule,
                    version: 1,
                    value,
                })
                .collect(),
            config: cfg.snapshot(),
        };
        let started =
            engine.append(engine.event(Actor::system("room"), EventKind::RoomStarted(started)))?;
        // v0 Task 6: the sandbox rules as rule.applied v1.
        crate::rules::seed_rules(&mut engine, &started.id)?;

        for seed in engine.cast.clone() {
            engine.seat_seed(&seed)?;
        }
        if let Some(text) = nudge {
            engine.record_nudge(text)?;
        }
        Ok(engine)
    }

    /// The room id as the envelope's `session_id` (plan name map).
    pub fn session_id(&self) -> SessionId {
        SessionId::new(self.room_id.as_str())
    }

    /// A new event in this room (envelope `session_id` set).
    pub fn event(&self, actor: Actor, body: EventKind) -> NewEvent {
        self.store.new_event(actor, body).session(self.session_id())
    }

    /// A new event in this room on the current day and round.
    pub fn event_now(&self, actor: Actor, body: EventKind) -> NewEvent {
        self.event(actor, body).day(self.day).round(self.round)
    }

    pub fn append(&mut self, new: NewEvent) -> Result<room_core::event::Event, EngineError> {
        Ok(self.store.append(new)?)
    }

    /// Whether this engine has seen the kill switch.
    pub fn is_killed(&self) -> bool {
        self.killed
    }

    /// The wall in front of every turn: once killed, always killed (no
    /// event); a newly pulled switch records `kill.pulled` from
    /// `system/engine` once.
    pub fn check_kill(&mut self) -> Result<(), EngineError> {
        if self.killed {
            return Err(EngineError::Killed);
        }
        if !self.kill.is_pulled() {
            return Ok(());
        }
        self.killed = true;
        let body = EventKind::KillPulled(KillPulled {
            source: "kill_file".into(),
            reason: None,
        });
        self.append(self.event_now(Actor::system("engine"), body))?;
        Err(EngineError::Killed)
    }

    // v0 Task 6
    /// Whether a budget clamp paused this engine.
    pub fn is_paused(&self) -> bool {
        self.paused.is_some()
    }

    /// The walls in front of every turn: the kill switch
    /// ([`Engine::check_kill`]), then a latched budget pause (no event).
    pub fn check_walls(&mut self) -> Result<(), EngineError> {
        self.check_kill()?;
        match &self.paused {
            Some(reason) => Err(EngineError::Paused {
                reason: reason.clone(),
            }),
            None => Ok(()),
        }
    }

    /// A budget clamp recorded `room.paused`.
    pub(crate) fn mark_paused(&mut self, reason: String) {
        self.paused = Some(reason);
    }

    /// The router saw the kill switch and recorded `kill.pulled`.
    pub(crate) fn mark_killed(&mut self) {
        self.killed = true;
    }

    fn seat_seed(&mut self, seed: &Seed) -> Result<(), EngineError> {
        let actor = || Actor::system("seed");
        let born = self.append(self.event(
            actor(),
            EventKind::PersonaBorn(PersonaBorn {
                persona_id: seed.id.clone(),
                name: seed.name.clone(),
                birth_kind: BirthKind::Seed,
                parents: vec![],
                generation: 0,
                inherited_memory_ids: vec![],
                tools_allowed: seed.tools_allowed.clone(),
            }),
        ))?;
        let versioned = self.append(
            self.event(
                actor(),
                EventKind::PersonaVersioned(PersonaVersioned {
                    persona_id: seed.id.clone(),
                    version: 1,
                    philosophy: seed.philosophy.clone(),
                    provenance: seed_provenance(seed),
                    mutation: Mutation::None,
                    prev_version: None,
                    diff: String::new(),
                }),
            )
            .caused_by(born.id.clone()),
        )?;
        let reason = if seed.fixed {
            "day-1 cast: fixed seat"
        } else {
            "day-1 cast: drawn"
        };
        self.append(
            self.event(
                Actor::system("chair"),
                EventKind::PersonaSeated(PersonaSeated {
                    persona_id: seed.id.clone(),
                    version: 1,
                    reason: reason.into(),
                }),
            )
            .caused_by(versioned.id),
        )?;
        if self.knobs.social.seed_memories == SeedMemories::Rich {
            for text in &seed.seed_memories {
                let memory = self.memory(seed.id.clone(), MemoryKind::Episodic, text.clone());
                let memory = MemoryWritten {
                    importance: SEED_MEMORY_IMPORTANCE,
                    ..memory
                };
                self.append(
                    self.event(actor(), EventKind::MemoryWritten(memory))
                        .caused_by(born.id.clone()),
                )?;
            }
        }
        Ok(())
    }

    fn record_nudge(&mut self, text: String) -> Result<(), EngineError> {
        let memory = self.memory(
            PersonaId::new(MODERATOR_ID),
            MemoryKind::FromHuman,
            text.clone(),
        );
        let nudged = self.append(self.event(
            Actor::operator(),
            EventKind::HumanNudged(HumanNudged {
                text,
                memory_id: memory.memory_id.clone(),
            }),
        ))?;
        let memory = MemoryWritten {
            importance: NUDGE_IMPORTANCE,
            ..memory
        };
        self.append(
            self.event(Actor::operator(), EventKind::MemoryWritten(memory))
                .caused_by(nudged.id),
        )?;
        Ok(())
    }

    /// A day-0 memory with a fresh id and no links.
    fn memory(&self, persona_id: PersonaId, kind: MemoryKind, text: String) -> MemoryWritten {
        MemoryWritten {
            memory_id: MemoryId::new(self.store.ids().next_id(prefix::MEMORY)),
            persona_id,
            kind,
            text,
            importance: SEED_MEMORY_IMPORTANCE,
            day: 0,
            links: vec![],
            source_ids: vec![],
            evidence: vec![],
            about_persona_id: None,
        }
    }
}
