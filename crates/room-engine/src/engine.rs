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
use room_core::id::IdGen;
use room_core::id::{MemoryId, PersonaId, RoomId, SessionId, prefix};
use room_core::kinds::{
    BirthKind, EventKind, HumanNudged, KillPulled, MemoryKind, MemoryWritten, Mutation,
    PersonaBorn, PersonaSeated, PersonaVersioned, RoomResumed, RoomStarted, RuleSnapshot, Seat,
};
use room_core::search::WebSearch;
use room_core::seed::Seed;
use room_core::time::Clock;
use room_core::traits::TraitLibrary; // v2.2 Task 2
use room_llm::{BudgetGate, GateCaps, Router, RouterError};
use room_store::{SharedStore, Store, StoreError};
use room_tools::KillSwitch;

use crate::personas::{INNOVATOR_ID, MODERATOR_ID, SeedError, draw_cast, seed_evidence};

/// Importance of a seed memory (1–10).
pub const SEED_MEMORY_IMPORTANCE: u8 = 5;
/// Importance of the operator's starter nudge as the Moderator's memory.
pub const NUDGE_IMPORTANCE: u8 = 8;
// v0 Task 8
/// `persona.seated.reason` of a fixed day-1 seat (resume reads it back).
pub const FIXED_SEAT_REASON: &str = "day-1 cast: fixed seat";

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
    /// The store already holds this room: its `room.started`, or one of
    /// its cast born in it (ruling D4; v1 Task 1: identities are keyed by
    /// room). Nothing is written. v1 Task 3: names the room.
    #[error("room.db already holds room {0}; use `room resume`")]
    RoomExists(RoomId),
    // v1 Task 1 (D4 → "refuse more than `room_cap` rooms")
    /// The store already holds `world.room_cap` rooms. Nothing is written.
    #[error("room.db already holds {held} room(s), the world.room_cap of {cap}; use `room resume`")]
    RoomCap { cap: u32, held: usize },
    // v1 Task 3
    /// `room run --room-id …` named `new` rooms the store does not hold;
    /// with the `held` ones that is more than `world.room_cap`. Nothing is
    /// written.
    #[error(
        "room.db holds {held} room(s) and {new} more were named, over the world.room_cap of {cap}"
    )]
    TooManyRooms { cap: u32, held: usize, new: usize },
    // v1 Task 3 fix round 1 (R12)
    /// The room's task panicked (`room run`); the other rooms were halted.
    #[error("room task panicked: {0}")]
    Panicked(String),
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
    // v0 Task 8
    /// A `self_rewrite` without evidence; nothing was written.
    #[error("a self-rewrite needs evidence")]
    NoEvidence,
    /// A new philosophy version was refused (blank, or no change).
    #[error("philosophy: {0}")]
    Philosophy(String),
    /// `Engine::resume` found no `room.started` for this room id.
    #[error("room.db holds no room {0}")]
    NoRoom(RoomId),
    /// `Engine::resume` found `room.ended`: an ended room does not resume.
    #[error("room {0} has ended")]
    RoomEnded(RoomId),
    /// The room's recorded config snapshot does not read back.
    #[error("room config snapshot: {0}")]
    Snapshot(String),
    // v0 Task 10 fix round 1 (ruling D14)
    /// `Engine::resume` without `paths.seeds`: immigrant births would have
    /// no library to draw from, so the room would starve; nothing is
    /// written.
    #[error(
        "room.toml has no paths.seeds: a resumed room needs the seed library for immigrant births"
    )]
    NoSeedsDir,
    // v0 Task 11
    /// An operator action was refused (no such action, blank reply, retired
    /// requester); nothing was written.
    #[error("action: {0}")]
    Action(String),
    /// The day report could not be written to disk.
    #[error("report: {0}")]
    Report(String),
    // v0 Task 12
    /// `room resume` from another process found no open intervention
    /// window to end; nothing was written.
    #[error("room {0} has no open intervention window")]
    NoWindow(RoomId),
    /// The export bundle could not be written to disk.
    #[error("export: {0}")]
    Export(String),
    // Chronicle backfill
    /// `room chronicle` was refused (chronicler off, kill switch held, a
    /// day that has not ended); nothing was written.
    #[error("{0}")]
    Chronicle(String),
    #[error(transparent)]
    Router(RouterError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Seed(#[from] SeedError),
    // v2.2 Task 2
    /// `paths.traits` is set but its library cannot be read or is invalid;
    /// nothing was written.
    #[error(transparent)]
    Traits(#[from] room_core::traits::TraitError),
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
    /// v1 Task 2 (R4): the store every room of the process shares. Lock it
    /// only for a read or an append; never hold the guard across `.await`.
    pub store: SharedStore,
    /// v1 Task 2: the shared budget gate over `store` (caps from the live
    /// room.toml). Every model call and search reserves through it.
    pub gate: BudgetGate,
    /// The store's id generator and clock, held so no lock is needed.
    ids: Arc<dyn IdGen>,
    clock: Arc<dyn Clock>,
    pub knobs: RoomKnobs,
    /// v1 Task 3: one router per process, shared by every room's engine.
    pub router: Arc<Router>,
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
    // v0 Task 10
    /// `paths.seeds` from `room.toml`: where an immigrant birth reads the
    /// library when `library` is empty. `resume` always loads it.
    pub seeds_dir: Option<std::path::PathBuf>,
    // v2.2 Task 2 (design v2.2 G7, G11, G14)
    /// The trait library from the live room.toml's `paths.traits` (an
    /// operational path, like `seeds_dir`). `None`: no genotype is recorded.
    pub traits: Option<Arc<TraitLibrary>>,
    // v0 Task 11
    /// `search.kind` from `room.toml` (`brave`): the search price row.
    pub search_provider: String,
    /// `paths.exports` from `room.toml`, as written; reports go under it,
    /// relative to the store's directory when relative.
    pub exports: String,
    // Chronicler
    /// Whether the end of each sim day makes the chronicler's call
    /// ([`OuterConfig::chronicler_on`] of the live `room.toml`: an
    /// operational switch, like `exports`, so editing it and restarting
    /// takes effect on a running room).
    pub chronicler: bool,
    // Chronicler role
    /// The model role the chronicler calls
    /// ([`OuterConfig::chronicler_role`] of the live `room.toml`).
    pub chronicler_role: &'static str,
    // News from outside
    /// Headlines this room receives at the start of each sim day (0 =
    /// off): [`OuterConfig::news_per_day`] of the live `room.toml`, keyed
    /// by whether the search backend is a real one with a key.
    pub news_per_day: u32,
    // Brave budget (2026-11-07)
    /// When this room's news arrives ([`OuterConfig::news_cadence`] of the
    /// live `room.toml`).
    pub news_cadence: room_core::config::NewsCadence,
    // v3 Task 2 (R1)
    /// `[society]` of the live room.toml, read at every start and resume
    /// (an operational switch, like `traits`): what is on for this room.
    pub society: room_core::config::SocietyConfig,
    // v3 Task 6 (R15)
    /// `world.room_cap`, `caps.usd_per_day` and
    /// `world.cost_pressure_usd_per_day` of the live room.toml (a founded
    /// room: the factory's), read at every start and resume.
    pub room_cap: u32,
    pub usd_per_day: f64,
    pub soft_usd: f64,
    killed: bool,
    // v0 Task 6
    /// Set by the first budget clamp; `room resume` (plan Task 12) clears it.
    paused: Option<String>,
    // v0 Task 14 (ruling D22)
    /// What the latched budget pause waits on; cleared with it.
    budget_hold: Option<BudgetHold>,
    // v1 Task 3 fix round 1 (R12)
    /// Set by another room of this process when it fails.
    halt: Option<Halt>,
    /// This engine stopped at `halt` (`room.paused "halted: …"`).
    halted: bool,
    // v3 Task 9
    /// Where [`Engine::notify_founded`] tells `run_rooms` of a room this
    /// engine founded (`None`: nobody listens; the next `room run` starts it).
    founded: Option<tokio::sync::mpsc::UnboundedSender<RoomId>>,
    /// Called at step 3 of the day start's settlement
    /// ([`crate::founding::settle`]).
    founding_hook: Option<crate::founding::FoundingHook>,
}

// v1 Task 3 fix round 1 (R12: fail fast)
/// A process's halt signal: set once, to the room that failed; every
/// other room of the process stops at its next turn boundary
/// ([`Engine::check_halt`]).
pub type Halt = Arc<std::sync::OnceLock<RoomId>>;
/// `room.paused.reason` of a room stopped because another room failed.
pub const HALTED_REASON_PREFIX: &str = "halted:";
/// `room.paused.reason` of a room whose task failed.
pub const FAILED_REASON_PREFIX: &str = "failed:";

// v1 Task 2; v1 Task 3 (m7): the gate is given, not built from the
// engine's own config, so every engine over one store enforces the same
// shared caps.
/// The id generator and clock of the gate's store.
fn shared_parts(gate: &BudgetGate) -> (Arc<dyn IdGen>, Arc<dyn Clock>) {
    let s = gate.store().lock();
    (s.ids().clone(), s.clock().clone())
}

// v1 Task 3
/// The one gate a single-room engine builds for itself: `store` with the
/// shared caps of `cfg`. Several rooms in one process share one gate
/// instead ([`Engine::start_with_gate`]).
fn own_gate(store: impl Into<SharedStore>, cfg: &OuterConfig) -> BudgetGate {
    BudgetGate::new(store, GateCaps::of(cfg))
}

// v0 Task 14 (ruling D22)
/// A budget pause the running process can wait out: the cap that clamped,
/// the clamped call's estimate, and the `room.paused` it recorded.
#[derive(Debug, Clone, PartialEq)]
pub struct BudgetHold {
    pub scope: room_core::kinds::BudgetScope,
    pub counter: room_core::kinds::BudgetCounter,
    pub est_usd: f64,
    pub est_tokens: u64,
    pub pause_event: room_core::id::EventId,
    /// v1 Task 2 (D34): no wait frees it (the estimate alone is over the
    /// cap); the room is parked, `room.paused {reason: "parked: <scope>"}`.
    pub permanent: bool,
}

// v0 Task 14 (ruling D21)
/// Who continues a room in [`Engine::resume_as`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resumer {
    /// `room resume`: the operator's act. Ends an open intervention window.
    Operator,
    /// `room run` after a process (re)start: the system's. Never ends an
    /// intervention window (only the operator's answer or the timeout
    /// does); with one open it records nothing and the run waits in it.
    Restart,
}

// v1 Task 1: room-aware (D4 → "refuse more than `room_cap` rooms").
// v1 Task 3 (Task 1 finding m4): public, so `room start` asks the engine
// instead of writing the check twice.
/// Why `room` cannot start in this store, if it cannot (ruling D4): the
/// room exists ([`EngineError::RoomExists`]), or the store already holds
/// `cap` rooms ([`EngineError::RoomCap`]). [`Engine::start`] also refuses a
/// room one of whose cast was born in it.
pub fn start_refusal(
    store: &Store,
    room: &RoomId,
    cap: u32,
) -> Result<Option<EngineError>, StoreError> {
    let rooms = store.room_ids()?;
    if rooms.contains(room) {
        return Ok(Some(EngineError::RoomExists(room.clone())));
    }
    // v3 Task 6: a room that ended empty frees its slot.
    let used = store.slot_rooms()?;
    if used >= usize::try_from(cap).unwrap_or(usize::MAX) {
        return Ok(Some(EngineError::RoomCap { cap, held: used }));
    }
    Ok(None)
}

// v0 Task 11
/// `search.kind`'s serde name (`brave`, `serper`).
fn search_provider(cfg: &OuterConfig) -> String {
    match serde_json::to_value(cfg.search.kind) {
        Ok(serde_json::Value::String(s)) => s,
        _ => "unknown".to_owned(),
    }
}

// News from outside
/// [`OuterConfig::news_per_day`] for this search backend: with `[news]`
/// absent, only a live backend with a key turns news on.
fn news_per_day(cfg: &OuterConfig, search: &dyn WebSearch) -> u32 {
    cfg.news_per_day(search.news_support() == room_core::search::NewsSupport::Live)
}

// v0 Task 12 fix round 1
/// The spend limits a room process enforces: the hard caps and the daily
/// soft cap (the router reads both from the room.toml it booted with).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapsInForce {
    pub caps: room_core::config::Caps,
    pub cost_pressure_usd_per_day: f64,
}

impl CapsInForce {
    pub fn of(cfg: &OuterConfig) -> Self {
        Self {
            caps: cfg.caps.clone(),
            cost_pressure_usd_per_day: cfg.knobs.world.cost_pressure_usd_per_day,
        }
    }
}

/// The caps in force for `room` as of `until_seq` (all when `None`): the
/// latest `room.resumed.caps_in_force` (with its seq), else the
/// `room.started` snapshot's (seq `None`). A pure read of the log.
pub fn caps_in_force(
    store: &Store,
    room: &RoomId,
    until_seq: Option<u64>,
) -> Result<(CapsInForce, Option<u64>), EngineError> {
    if let Some((seq, v)) = store.caps_in_force_at(room, until_seq)? {
        let c = serde_json::from_value(v).map_err(|e| EngineError::Snapshot(e.to_string()))?;
        return Ok((c, Some(seq)));
    }
    let row = store
        .room_row(room)?
        .ok_or_else(|| EngineError::NoRoom(room.clone()))?;
    let cfg: OuterConfig =
        serde_json::from_value(row.config).map_err(|e| EngineError::Snapshot(e.to_string()))?;
    Ok((CapsInForce::of(&cfg), None))
}

/// `before → now` for every limit that differs, as `name a → b, …`;
/// `None` when they are the same.
pub fn caps_change(recorded: &CapsInForce, live: &CapsInForce) -> Option<String> {
    let flat = |c: &CapsInForce| -> Option<serde_json::Map<String, serde_json::Value>> {
        let mut m = serde_json::to_value(&c.caps).ok()?.as_object()?.clone();
        m.insert(
            "cost_pressure_usd_per_day".into(),
            serde_json::to_value(c.cost_pressure_usd_per_day).ok()?,
        );
        Some(m)
    };
    let (a, b) = (flat(recorded)?, flat(live)?);
    // Final review C1: an optional cap (the lifetime session caps) may be
    // set on one side only; a key on either side counts, missing = unset.
    let keys: std::collections::BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    let show = |v: Option<&serde_json::Value>| match v {
        Some(v) if !v.is_null() => v.to_string(),
        _ => "unset".to_owned(),
    };
    let changes: Vec<String> = keys
        .into_iter()
        .filter_map(|k| {
            let (v, w) = (show(a.get(k)), show(b.get(k)));
            (v != w).then(|| format!("{k} {v} → {w}"))
        })
        .collect();
    (!changes.is_empty()).then(|| changes.join(", "))
}

// v1 Task 3 fix round 1 (minor 6)
/// Everything [`Engine::start`] checks before it writes: the library has a
/// Moderator, the population fits the fixed seats and the library, the
/// room is not there yet and the store holds fewer than `room_cap` rooms
/// (D4). Returns the library (fixed seats marked) and the drawn cast.
fn prepare_start(
    store: &Store,
    knobs: &RoomKnobs,
    room_id: &RoomId,
    rng_seed: u64,
    seeds: Vec<Seed>,
) -> Result<(Vec<Seed>, Vec<Seed>), EngineError> {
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
    // Ruling D4 (v1 Task 1: up to `room_cap` rooms): refuse before
    // appending anything.
    if let Some(r) = start_refusal(store, room_id, knobs.world.room_cap)? {
        return Err(r);
    }
    if let Some(r) = cast_refusal(store, room_id, &cast)? {
        return Err(r);
    }
    Ok((library, cast))
}

// v1 Task 3: split from `start_refusal` (it needs the drawn cast).
/// [`EngineError::RoomExists`] when one of `cast` was born in `room`
/// although the room has no `rooms` row.
fn cast_refusal(
    store: &Store,
    room: &RoomId,
    cast: &[Seed],
) -> Result<Option<EngineError>, StoreError> {
    for seed in cast {
        if store.persona_in_room(room, seed.id.as_str())? {
            return Ok(Some(EngineError::RoomExists(room.clone())));
        }
    }
    Ok(None)
}

// v2.2 Task 2
/// The trait library `paths.traits` names, if set.
fn load_traits(cfg: &OuterConfig) -> Result<Option<Arc<TraitLibrary>>, EngineError> {
    match cfg.traits_dir() {
        Some(dir) => Ok(Some(Arc::new(TraitLibrary::load(&dir)?))),
        None => Ok(None),
    }
}

// v2.2 Task 5 (G16)
/// Attaches a room's library to its store for the report and the web view.
/// Only ever attaches: a store shared by several rooms keeps the library
/// one of them loaded (they share one room.toml).
fn attach_traits(store: &mut Store, traits: &Option<Arc<TraitLibrary>>) {
    if traits.is_some() {
        store.set_traits(traits.clone());
    }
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
    /// Refuses, before writing anything (ruling D4; v1 Task 1): a store
    /// that already holds this room or one of its cast in it
    /// ([`EngineError::RoomExists`]), or `world.room_cap` rooms
    /// ([`EngineError::RoomCap`]).
    pub fn start(
        store: impl Into<SharedStore>,
        cfg: &OuterConfig,
        router: impl Into<Arc<Router>>,
        search: Arc<dyn WebSearch>,
        kill: Arc<KillSwitch>,
        setup: RoomSetup,
    ) -> Result<Engine, EngineError> {
        Self::start_with_gate(own_gate(store, cfg), cfg, router, search, kill, setup)
    }

    // v1 Task 3 fix round 1 (minor 6)
    /// Whether [`Engine::start`] with `cfg` and `setup` would be refused,
    /// without writing anything: `room start` asks before it releases a
    /// pulled kill switch, so a refused start never undoes `stop-all`.
    pub fn start_check(
        store: &Store,
        cfg: &OuterConfig,
        setup: &RoomSetup,
    ) -> Result<(), EngineError> {
        load_traits(cfg)?; // v2.2 Task 2
        prepare_start(
            store,
            &cfg.knobs,
            &setup.room_id,
            setup.rng_seed,
            setup.seeds.clone(),
        )
        .map(|_| ())
    }

    // v1 Task 3 (m7)
    /// [`Engine::start`] over `gate`'s store, enforcing `gate`'s shared
    /// caps: what `room run` uses for each of its rooms, with one gate (built
    /// from the outer room.toml) and one router for all of them. The room's
    /// knobs still come from `cfg`.
    pub fn start_with_gate(
        gate: BudgetGate,
        cfg: &OuterConfig,
        router: impl Into<Arc<Router>>,
        search: Arc<dyn WebSearch>,
        kill: Arc<KillSwitch>,
        setup: RoomSetup,
    ) -> Result<Engine, EngineError> {
        let router = router.into();
        let knobs = cfg.knobs.clone();
        let RoomSetup {
            room_id,
            rng_seed,
            seeds,
            nudge,
        } = setup;
        let store = gate.store().clone(); // v1 Task 2
        let traits = load_traits(cfg)?; // v2.2 Task 2: refused before any write
        let (library, cast) = {
            let mut s = store.lock();
            attach_traits(&mut s, &traits); // v2.2 Task 5
            prepare_start(&s, &knobs, &room_id, rng_seed, seeds)?
        };
        let (ids, clock) = shared_parts(&gate);

        let news = news_per_day(cfg, &*search); // news from outside
        let mut engine = Engine {
            store,
            gate,
            ids,
            clock,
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
            seeds_dir: cfg.seeds_dir(), // v0 Task 10; ruling D41: resolved
            traits,                     // v2.2 Task 2
            search_provider: search_provider(cfg), // v0 Task 11
            exports: cfg.paths.exports.clone(),
            chronicler: cfg.chronicler_on(),          // chronicler
            chronicler_role: cfg.chronicler_role(),   // chronicler role
            news_per_day: news,                       // news from outside
            news_cadence: cfg.news_cadence(),         // Brave budget
            society: cfg.society.unwrap_or_default(), // v3 Task 2
            room_cap: cfg.knobs.world.room_cap,       // v3 Task 6
            usd_per_day: cfg.caps.usd_per_day,        // v3 Task 6
            soft_usd: cfg.knobs.world.cost_pressure_usd_per_day, // v3 Task 6
            killed: false,
            paused: None,
            budget_hold: None, // v0 Task 14
            halt: None,        // v1 Task 3 fix round 1
            halted: false,
            founded: None,       // v3 Task 9
            founding_hook: None, // v3 Task 9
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
            founding: None, // v3 Task 1: a founded room sets this (Task 9)
        };
        let started =
            engine.append(engine.event(Actor::system("room"), EventKind::RoomStarted(started)))?;
        // v0 Task 6: the sandbox rules as rule.applied v1.
        crate::rules::seed_rules(&mut engine, &started.id)?;
        crate::rules::v3_economy(&mut engine)?; // v3 Task 2 (R4)

        for seed in engine.cast.clone() {
            engine.seat_seed(&seed)?;
        }
        if let Some(text) = nudge {
            engine.record_nudge(text)?;
        }
        // v2.2 Task 2 (G14): founders already carry theirs; a no-op today.
        crate::genotype::upgrade(&mut engine)?;
        Ok(engine)
    }

    // v0 Task 8
    /// Continues a room after its process stopped (crash, kill, pause):
    /// the recovery path, never `Engine::start` (ruling D4).
    ///
    /// Everything comes from the event log's projections, never from seed
    /// files (ruling D5): the rng seed and the room's knobs from `rooms`
    /// (the `room.started` config snapshot; `cfg` built the router and, v0
    /// Task 10, gives `paths.seeds` for immigrant births),
    /// the day from the last `day.*` event (an open day is continued by
    /// [`crate::day::run_day`] at its next slot, an ended one moves to the
    /// next day), and every persona's self from `current_persona_versions`
    /// as the turns read it. `cast` is the day-1 cast rebuilt from its
    /// births (v1 text, birth tools, no seed memories); `library` is read
    /// from `cfg.paths.seeds` (v0 Task 10 fix round 1; refused with
    /// [`EngineError::NoSeedsDir`] when unset).
    /// Appends `room.resumed { reason }` (`system/engine`). The kill switch
    /// is not cleared and a budget wall is checked again on the next call.
    ///
    /// Refuses, writing nothing: no `room.started` for `room_id`
    /// ([`EngineError::NoRoom`]), or a room that recorded `room.ended`
    /// ([`EngineError::RoomEnded`]).
    pub fn resume(
        store: impl Into<SharedStore>,
        cfg: &OuterConfig,
        router: impl Into<Arc<Router>>,
        search: Arc<dyn WebSearch>,
        kill: Arc<KillSwitch>,
        room_id: RoomId,
    ) -> Result<Engine, EngineError> {
        Self::resume_as(store, cfg, router, search, kill, room_id, Resumer::Operator)
    }

    // v0 Task 14 (ruling D21)
    /// [`Engine::resume`] by `by`. `Resumer::Restart` (`room run`): the
    /// `room.resumed` is `system/engine` and says it is a restart; an open
    /// intervention window is left open, and then nothing is recorded (a
    /// `room.resumed` would end it). The caps check still applies.
    pub fn resume_as(
        store: impl Into<SharedStore>,
        cfg: &OuterConfig,
        router: impl Into<Arc<Router>>,
        search: Arc<dyn WebSearch>,
        kill: Arc<KillSwitch>,
        room_id: RoomId,
        by: Resumer,
    ) -> Result<Engine, EngineError> {
        Self::resume_with_gate(own_gate(store, cfg), cfg, router, search, kill, room_id, by)
    }

    // v1 Task 3 (m7)
    /// [`Engine::resume_as`] over `gate`'s store, enforcing `gate`'s shared
    /// caps (see [`Engine::start_with_gate`]).
    pub fn resume_with_gate(
        gate: BudgetGate,
        cfg: &OuterConfig,
        router: impl Into<Arc<Router>>,
        search: Arc<dyn WebSearch>,
        kill: Arc<KillSwitch>,
        room_id: RoomId,
        by: Resumer,
    ) -> Result<Engine, EngineError> {
        let router = router.into();
        let shared: SharedStore = gate.store().clone(); // v1 Task 2
        let store = shared.lock();
        let Some(room) = store.room_row(&room_id)? else {
            return Err(EngineError::NoRoom(room_id));
        };
        if store.room_ended(&room_id)? {
            return Err(EngineError::RoomEnded(room_id));
        }
        // v0 Task 10 fix round 1 (ruling D14): the library is read now, so a
        // missing or unreadable seeds dir is refused before anything is
        // written, not discovered at the first immigrant birth.
        let Some(seeds_dir) = cfg.seeds_dir() else {
            // ruling D41: resolved
            return Err(EngineError::NoSeedsDir);
        };
        let library = crate::personas::load_seeds(&seeds_dir)?;
        let traits = load_traits(cfg)?; // v2.2 Task 2: refused before any write
        let mut store = store;
        attach_traits(&mut store, &traits); // v2.2 Task 5
        let snapshot: OuterConfig = serde_json::from_value(room.config.clone())
            .map_err(|e| EngineError::Snapshot(e.to_string()))?;
        let (day, round, reason) = match store.last_day(&room_id)? {
            None => (
                1,
                1,
                "resumed from the event log; day 1 has not started".to_owned(),
            ),
            Some((d, true)) => (
                d + 1,
                1,
                format!(
                    "resumed from the event log; day {d} ended, day {} is next",
                    d + 1
                ),
            ),
            Some((d, false)) => {
                let r = store.last_round_on(&room_id, d)?.unwrap_or(1);
                let reason = format!(
                    "resumed from the event log; day {d} started and did not end, it continues at round {r}"
                );
                (d, r, reason)
            }
        };
        // v0 Task 12 (carried item 8; fix round 1): the router enforces the
        // live room.toml caps. When they differ from the ones in force before
        // (room.started's, or an earlier resume's), `room.resumed` records
        // them (`caps_in_force`), so the reports, a pure function of the log,
        // show the caps in force on each day.
        let live = CapsInForce::of(cfg);
        let (before, _) = caps_in_force(&store, &room_id, None)?;
        let (reason, caps_record) = match caps_change(&before, &live) {
            Some(change) => (
                format!(
                    "{reason}; caps in force are room.toml's, not the ones recorded before: {change}"
                ),
                Some(
                    serde_json::to_value(&live)
                        .map_err(|e| EngineError::Snapshot(e.to_string()))?,
                ),
            ),
            None => (reason, None),
        };
        let mut cast = vec![];
        for id in &room.seating {
            let Some(born) = store.born_persona(&room_id, id)? else {
                return Err(EngineError::UnknownPersona(id.clone()));
            };
            cast.push(Seed {
                id: born.persona_id,
                name: born.name,
                philosophy: born.philosophy,
                seed_memories: vec![],
                tools_allowed: born.tools_allowed,
                fixed: born.seated_reason.as_deref() == Some(FIXED_SEAT_REASON),
            });
        }
        drop(store);
        let (ids, clock) = shared_parts(&gate);
        let news = news_per_day(cfg, &*search); // news from outside
        let mut engine = Engine {
            store: shared,
            gate,
            ids,
            clock,
            knobs: snapshot.knobs,
            router,
            search,
            kill,
            room_id,
            rng_seed: room.rng_seed,
            day,
            round,
            cast,
            // v0 Task 10: the live room.toml's seeds dir (an operational
            // path, not a room knob). Only immigrant births and
            // `adopt_foreign_value` read it; no living persona does (D5).
            library,
            seeds_dir: Some(seeds_dir),
            traits, // v2.2 Task 2
            // v0 Task 11: operational, like the seeds dir.
            search_provider: search_provider(cfg),
            exports: cfg.paths.exports.clone(),
            chronicler: cfg.chronicler_on(),          // chronicler
            chronicler_role: cfg.chronicler_role(),   // chronicler role
            news_per_day: news,                       // news from outside
            news_cadence: cfg.news_cadence(),         // Brave budget
            society: cfg.society.unwrap_or_default(), // v3 Task 2
            room_cap: cfg.knobs.world.room_cap,       // v3 Task 6
            usd_per_day: cfg.caps.usd_per_day,        // v3 Task 6
            soft_usd: cfg.knobs.world.cost_pressure_usd_per_day, // v3 Task 6
            killed: false,
            paused: None,
            budget_hold: None, // v0 Task 14
            halt: None,        // v1 Task 3 fix round 1
            halted: false,
            founded: None,       // v3 Task 9
            founding_hook: None, // v3 Task 9
        };
        // v1 Task 2 (Review Focus 2): a call this room had in flight when
        // its process died is settled at its estimate (flagged), so it stays
        // spent. No call of this room is in flight now.
        engine.gate.settle_open(&engine.room_id)?;
        // v0 Task 14 (ruling D21): a restart is the system's, and it never
        // answers an intervention window for the operator.
        if by == Resumer::Restart {
            let window_open = engine
                .store
                .lock()
                .last_pause(&engine.room_id, crate::human::INTERVENTION_REASON)?
                .is_some_and(|p| !p.resumed);
            if !window_open {
                let body = EventKind::RoomResumed(RoomResumed {
                    reason: format!(
                        "continued by `room run` after the room process started (a restart, \
                         not an operator resume); {reason}"
                    ),
                    caps_in_force: caps_record,
                });
                engine.append(engine.event_now(Actor::system("engine"), body))?;
            }
            crate::genes::reconcile(&mut engine, None)?; // v2 Task 3 (D51, D52)
            crate::rules::v2_stagnation_default(&mut engine)?; // v2 Task 6 (V-R12)
            crate::rules::stagnation_5_days(&mut engine)?; // stagnation 5 days (2026-11-07)
            crate::rules::stagnation_30_days(&mut engine, &cfg.knobs)?; // stagnation 30 days (2026-11-16)
            crate::grants::reconcile(&mut engine)?; // v2.1 Task 2 (O-R4)
            crate::rules::retire_chair(&mut engine)?; // v2.1 Task 7 (A12)
            crate::genotype::upgrade(&mut engine)?; // v2.2 Task 2 (G14)
            crate::rules::v2_2_speak_beats(&mut engine)?; // v2.2 Task 5b (G18)
            crate::rules::v3_economy(&mut engine)?; // v3 Task 2 (R4)
            crate::rules::reseed(&mut engine, &cfg.knobs)?; // v3.1 Task 1
            crate::rules::v3_2_stipend_end(&mut engine)?; // v3.2 Task 1
            return Ok(engine);
        }
        // v0 Task 11: an open intervention window is ended by this resume
        // (or, past its timeout, recorded as silence first).
        // Fix round 1: `room resume` is the operator's act, recorded as theirs.
        if !crate::human::resume_window(&mut engine, &reason, caps_record.clone())? {
            let body = EventKind::RoomResumed(RoomResumed {
                reason,
                caps_in_force: caps_record,
            });
            engine.append(engine.event_now(Actor::operator(), body))?;
        }
        crate::genes::reconcile(&mut engine, None)?; // v2 Task 3 (D51, D52)
        crate::rules::v2_stagnation_default(&mut engine)?; // v2 Task 6 (V-R12)
        crate::rules::stagnation_5_days(&mut engine)?; // stagnation 5 days (2026-11-07)
        crate::rules::stagnation_30_days(&mut engine, &cfg.knobs)?; // stagnation 30 days (2026-11-16)
        crate::grants::reconcile(&mut engine)?; // v2.1 Task 2 (O-R4)
        crate::rules::retire_chair(&mut engine)?; // v2.1 Task 7 (A12)
        crate::genotype::upgrade(&mut engine)?; // v2.2 Task 2 (G14)
        crate::rules::v2_2_speak_beats(&mut engine)?; // v2.2 Task 5b (G18)
        crate::rules::v3_economy(&mut engine)?; // v3 Task 2 (R4)
        crate::rules::reseed(&mut engine, &cfg.knobs)?; // v3.1 Task 1
        crate::rules::v3_2_stipend_end(&mut engine)?; // v3.2 Task 1
        Ok(engine)
    }

    // v3 Task 9 (plan Architecture, R18, R19; Review Focus 2)
    /// Starts the room a `room.founded` (in its home room's log) names:
    /// what `run_rooms`' [`crate::rooms::RoomFactory`] runs for a room
    /// founded in the running process, and `room run` for one founded
    /// before a stop ([`crate::rooms::Plan::Found`]). Appends, in the new
    /// room's log: `room.started {rng_seed (the founding's, R19), seating
    /// (the founders, v1), rules (the live room.toml's defaults with
    /// `population` per R18: founders + 1 for two founders, else the
    /// founders' count, never below [`crate::day::MIN_LIVING`]), config,
    /// founding}`, the rules as `rule.applied` v1, the economy (v4 Task 5,
    /// V5: a rule the origin voted is copied, via `inherited`), then each
    /// founder's arrival ([`crate::moves::arrive`], in departure order,
    /// caused by the `room.started`) and (v4 Task 5) the credit half of
    /// each endowment the origin paid it. Returns an engine on day 1.
    ///
    /// Refuses, writing nothing: a room that has a `rooms` row
    /// ([`EngineError::RoomExists`]: started already, so a restart starts
    /// it exactly once), no `room.founded` naming it
    /// ([`EngineError::NoRoom`]), no `paths.seeds`
    /// ([`EngineError::NoSeedsDir`], as [`Engine::resume`]), a pulled kill
    /// switch ([`EngineError::Killed`]; fix round 1). Everything it writes
    /// is one transaction (fix round 1): a failure writes nothing.
    pub fn found_with_gate(
        gate: BudgetGate,
        cfg: &OuterConfig,
        router: impl Into<Arc<Router>>,
        search: Arc<dyn WebSearch>,
        kill: Arc<KillSwitch>,
        room: RoomId,
    ) -> Result<Engine, EngineError> {
        let router = router.into();
        let store = gate.store().clone();
        let (founded, departures) = {
            let s = store.lock();
            if s.room_row(&room)?.is_some() {
                return Err(EngineError::RoomExists(room));
            }
            let Some(f) = crate::founding::founded_record(&s, &room)? else {
                return Err(EngineError::NoRoom(room));
            };
            let deps = crate::founding::departures_to(&s, &f.home, &room)?;
            (f, deps)
        };
        let Some(seeds_dir) = cfg.seeds_dir() else {
            return Err(EngineError::NoSeedsDir);
        };
        // v3 Task 9 fix round 1: stop-all holds a founded room down too;
        // the next permitted run plans it as `Found`.
        if kill.is_pulled() {
            return Err(EngineError::Killed);
        }
        let library = crate::personas::load_seeds(&seeds_dir)?;
        let traits = load_traits(cfg)?;
        attach_traits(&mut store.lock(), &traits);
        let mut knobs = cfg.knobs.clone();
        let n = u32::try_from(founded.body.founders.len()).unwrap_or(u32::MAX);
        let population = if n == 2 { n + 1 } else { n };
        knobs.world.population = population.max(u32::try_from(crate::day::MIN_LIVING).unwrap_or(2));
        let (ids, clock) = shared_parts(&gate);
        let news = news_per_day(cfg, &*search);
        let mut engine = Engine {
            store,
            gate,
            ids,
            clock,
            knobs,
            router,
            search,
            kill,
            room_id: room,
            rng_seed: founded.body.rng_seed,
            day: 1,
            round: 1,
            cast: vec![],
            library,
            seeds_dir: Some(seeds_dir),
            traits,
            search_provider: search_provider(cfg),
            exports: cfg.paths.exports.clone(),
            chronicler: cfg.chronicler_on(),
            chronicler_role: cfg.chronicler_role(),
            news_per_day: news,
            news_cadence: cfg.news_cadence(),
            society: cfg.society.unwrap_or_default(),
            room_cap: cfg.knobs.world.room_cap,
            usd_per_day: cfg.caps.usd_per_day,
            soft_usd: cfg.knobs.world.cost_pressure_usd_per_day,
            killed: false,
            paused: None,
            budget_hold: None,
            halt: None,
            halted: false,
            founded: None,
            founding_hook: None,
        };
        let seating: Vec<Seat> = departures
            .iter()
            .filter_map(|e| match &e.body {
                EventKind::PersonaDeparted(d) => Some(Seat {
                    // A new room never held anyone: each keeps its id (R11).
                    persona_id: d.persona_id.clone(),
                    version: 1,
                }),
                _ => None,
            })
            .collect();
        let started = RoomStarted {
            rng_seed: engine.rng_seed,
            seating: seating.clone(),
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
            founding: Some(room_core::kinds::FoundingRef {
                founding_id: founded.body.founding_id.clone(),
                from_room: founded.home.clone(),
                name: founded.body.name.clone(),
                pitch: founded.body.pitch.clone(),
            }),
        };
        // v3 Task 9 fix round 1 (Review Focus 2): the whole start is one
        // transaction, so a crash or a store error leaves either nothing
        // (the next `room run` plans `Found` again) or a complete room.
        let started = engine.event(Actor::system("room"), EventKind::RoomStarted(started));
        let cause = started.id.clone();
        let mut batch = vec![started];
        // v4 Task 5 (ruling V5): the origin's voted rules travel.
        batch.extend(crate::rules::founded_rule_events(
            &engine,
            &founded.home,
            &cause,
        )?);
        for d in &departures {
            batch.extend(crate::moves::arrival_events(&engine, d, &cause)?.1);
        }
        // v4 Task 5 (design §5): the endowment's credit half, with the
        // arrivals.
        batch.extend(crate::founding::endowment_credits(
            &engine,
            &founded.home,
            &cause,
        )?);
        engine.store.lock().append_all(batch)?;
        let mut cast = vec![];
        {
            let s = engine.store.lock();
            for seat in &seating {
                if let Some(born) = s.born_persona(&engine.room_id, &seat.persona_id)? {
                    cast.push(Seed {
                        id: born.persona_id,
                        name: born.name,
                        philosophy: born.philosophy,
                        seed_memories: vec![],
                        tools_allowed: born.tools_allowed,
                        fixed: false,
                    });
                }
            }
        }
        engine.cast = cast;
        Ok(engine)
    }

    // Chronicle backfill
    /// An engine over `room_id` for one operator call (`room chronicle`)
    /// beside the room's own process, which may be running: it writes
    /// nothing on open (no `room.resumed`, no settle of open reservations,
    /// no intervention window touched) and never runs a day. The room's
    /// knobs come from its `room.started` snapshot; `chronicler` and
    /// `exports` from the live `cfg`, as [`Engine::resume`] reads them.
    /// `day` and `round` are 0 until the caller sets them. Refuses a room
    /// the store does not hold ([`EngineError::NoRoom`]).
    pub fn attach(
        gate: BudgetGate,
        cfg: &OuterConfig,
        router: impl Into<Arc<Router>>,
        search: Arc<dyn WebSearch>,
        kill: Arc<KillSwitch>,
        room_id: RoomId,
    ) -> Result<Engine, EngineError> {
        let row = gate.store().lock().room_row(&room_id)?;
        let Some(room) = row else {
            return Err(EngineError::NoRoom(room_id));
        };
        let snapshot: OuterConfig = serde_json::from_value(room.config.clone())
            .map_err(|e| EngineError::Snapshot(e.to_string()))?;
        let (ids, clock) = shared_parts(&gate);
        let news = news_per_day(cfg, &*search); // news from outside
        Ok(Engine {
            store: gate.store().clone(),
            gate,
            ids,
            clock,
            knobs: snapshot.knobs,
            router: router.into(),
            search,
            kill,
            room_id,
            rng_seed: room.rng_seed,
            day: 0,
            round: 0,
            cast: vec![],
            library: vec![],
            seeds_dir: None,
            traits: None, // v2.2 Task 2: attach never births
            search_provider: search_provider(cfg),
            exports: cfg.paths.exports.clone(),
            chronicler: cfg.chronicler_on(),
            chronicler_role: cfg.chronicler_role(),
            news_per_day: news,
            news_cadence: cfg.news_cadence(),         // Brave budget
            society: cfg.society.unwrap_or_default(), // v3 Task 2
            room_cap: cfg.knobs.world.room_cap,       // v3 Task 6
            usd_per_day: cfg.caps.usd_per_day,        // v3 Task 6
            soft_usd: cfg.knobs.world.cost_pressure_usd_per_day, // v3 Task 6
            killed: false,
            paused: None,
            budget_hold: None,
            halt: None,
            halted: false,
            founded: None,       // v3 Task 9
            founding_hook: None, // v3 Task 9
        })
    }

    // v1 Task 3 (moved from the CLI)
    /// The last day of this room that ended (0 when none has).
    pub fn days_ended(&self) -> Result<u32, EngineError> {
        Ok(match self.store.lock().last_day(&self.room_id)? {
            None => 0,
            Some((d, true)) => d,
            Some((d, false)) => d - 1,
        })
    }

    // v1 Task 3 (moved from the CLI; ruling D14)
    /// Records `room.ended { reason, days }` (`system/room`): final, the
    /// room never runs again. Returns `days`.
    pub fn record_ended(
        &mut self,
        reason: room_core::kinds::StopReason,
    ) -> Result<u32, EngineError> {
        let days = self.days_ended()?;
        let body = EventKind::RoomEnded(room_core::kinds::RoomEnded {
            reason,
            days,
            note: None,
        });
        self.append(self.event(Actor::system("room"), body))?;
        Ok(days)
    }

    // v1 Task 2
    /// The store's id generator (no lock needed).
    pub fn ids(&self) -> &Arc<dyn IdGen> {
        &self.ids
    }

    // v1 Task 2
    /// The store's clock (no lock needed).
    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    /// The room id as the envelope's `session_id` (plan name map).
    pub fn session_id(&self) -> SessionId {
        SessionId::new(self.room_id.as_str())
    }

    /// A new event in this room (envelope `session_id` set).
    pub fn event(&self, actor: Actor, body: EventKind) -> NewEvent {
        self.store
            .lock()
            .new_event(actor, body)
            .session(self.session_id())
    }

    /// A new event in this room on the current day and round.
    pub fn event_now(&self, actor: Actor, body: EventKind) -> NewEvent {
        self.event(actor, body).day(self.day).round(self.round)
    }

    pub fn append(&mut self, new: NewEvent) -> Result<room_core::event::Event, EngineError> {
        Ok(self.store.lock().append(new)?)
    }

    // v0 Task 10
    /// The seed library: `library` when the engine holds one (a room
    /// started in this process), else read from `seeds_dir`; empty when
    /// neither is there.
    pub fn seed_library(&self) -> Result<Vec<Seed>, EngineError> {
        if !self.library.is_empty() {
            return Ok(self.library.clone());
        }
        match &self.seeds_dir {
            Some(dir) => Ok(crate::personas::load_seeds(dir)?),
            None => Ok(vec![]),
        }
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

    // v1 Task 3 fix round 1 (R12)
    /// Joins this engine to its process's halt signal.
    pub fn set_halt(&mut self, halt: Halt) {
        self.halt = Some(halt);
    }

    // v3 Task 9
    /// Joins this engine to its process's founded-room channel
    /// (`run_rooms` sets it on every engine it runs).
    pub fn set_founded(&mut self, tx: tokio::sync::mpsc::UnboundedSender<RoomId>) {
        self.founded = Some(tx);
    }

    // v3 Task 9
    /// Tells `run_rooms` that this engine founded `room`, so it starts it
    /// on the same `LocalSet`. A no-op without a sender (or once the
    /// receiver is gone): the room stays founded and the next `room run`
    /// starts it ([`crate::rooms::Plan::Found`]).
    pub fn notify_founded(&self, room: RoomId) {
        if let Some(tx) = &self.founded {
            let _ = tx.send(room);
        }
    }

    // v3 Task 9
    /// The hook called at step 3 of every day start's settlement
    /// ([`crate::founding::settle`]).
    pub fn set_founding_hook(&mut self, hook: crate::founding::FoundingHook) {
        self.founding_hook = Some(hook);
    }

    // v3 Task 9
    pub(crate) fn founding_hook(&self) -> Option<crate::founding::FoundingHook> {
        self.founding_hook.clone()
    }

    /// Whether this engine stopped because another room failed.
    pub fn is_halted(&self) -> bool {
        self.halted
    }

    /// The halt wall: once another room of the process has failed, records
    /// `room.paused {reason: "halted: room <id> failed; …"}` (`system/engine`)
    /// once and latches it as a pause (a clean stop, as a wall is; not a
    /// kill). `room run` then exits 1 and a restart continues every room.
    pub fn check_halt(&mut self) -> Result<(), EngineError> {
        if self.halted {
            return Err(EngineError::Paused {
                reason: self.paused.clone().unwrap_or_default(),
            });
        }
        let Some(failed) = self.halt.as_ref().and_then(|h| h.get()).cloned() else {
            return Ok(());
        };
        let reason = format!(
            "{HALTED_REASON_PREFIX} room {failed} of this process failed; this room stops at a \
             turn boundary so the process exits and a restart continues every room"
        );
        let body = EventKind::RoomPaused(room_core::kinds::RoomPaused {
            reason: reason.clone(),
        });
        self.append(self.event_now(Actor::system("engine"), body))?;
        self.halted = true;
        self.paused = Some(reason.clone());
        Err(EngineError::Paused { reason })
    }

    // Final whole-branch review M4
    /// The router stopped a call because the process's halt is set
    /// ([`room_llm::RouterError::Halted`]): records the halt as
    /// [`Engine::check_halt`] does and returns its pause.
    pub(crate) fn halted_by_router(&mut self) -> EngineError {
        match self.check_halt() {
            Err(e) => e,
            // The router watched a halt this engine was not joined to.
            Ok(()) => EngineError::Router(room_llm::RouterError::Halted),
        }
    }

    // v0 Task 6
    /// Whether a budget clamp paused this engine.
    pub fn is_paused(&self) -> bool {
        self.paused.is_some()
    }

    /// The walls in front of every turn: the kill switch
    /// ([`Engine::check_kill`]), v1 Task 3 fix round 1: the process's halt
    /// ([`Engine::check_halt`]), then a latched budget pause (no event).
    pub fn check_walls(&mut self) -> Result<(), EngineError> {
        self.check_kill()?;
        self.check_halt()?;
        match &self.paused {
            Some(reason) => Err(EngineError::Paused {
                reason: reason.clone(),
            }),
            None => Ok(()),
        }
    }

    // v0 Task 14 (ruling D22)
    /// A budget clamp recorded `room.paused` (`hold.pause_event`): the
    /// pause latches, and the running process may wait it out.
    pub(crate) fn mark_budget_paused(&mut self, reason: String, hold: BudgetHold) {
        self.paused = Some(reason);
        self.budget_hold = Some(hold);
    }

    /// What a latched budget pause waits on (`None`: no budget pause).
    pub fn budget_hold(&self) -> Option<&BudgetHold> {
        self.budget_hold.as_ref()
    }

    // v1 Task 2 (D34)
    /// The cap that parked this room, when a clamp no wait can free holds
    /// it (`room.paused {reason: "parked: <scope>"}`). A parked room's
    /// [`Engine::run_attended`] returns `Paused` at once; other rooms are
    /// not affected. Only the operator (raise the cap, `room resume`)
    /// unparks it.
    pub fn parked(&self) -> Option<room_core::kinds::BudgetScope> {
        self.budget_hold
            .as_ref()
            .filter(|h| h.permanent)
            .map(|h| h.scope)
    }

    /// The pause is released (`room.resumed` was recorded): calls may go
    /// out again, each checked against the caps as always.
    pub(crate) fn clear_budget_pause(&mut self) {
        self.paused = None;
        self.budget_hold = None;
    }

    /// The router saw the kill switch and recorded `kill.pulled`.
    pub(crate) fn mark_killed(&mut self) {
        self.killed = true;
    }

    fn seat_seed(&mut self, seed: &Seed) -> Result<(), EngineError> {
        let actor = || Actor::system("seed");
        // v2 Task 1 (D44): first birth draws the gene, when a pool is set.
        let gene = self
            .router
            .pool()
            .map(|p| crate::personas::draw_gene(p, self.rng_seed, &seed.id));
        // v2.2 Task 2 (G11): a founder's genotype, with a library.
        let genes = crate::genotype::founder(self, seed.id.as_str())?;
        let born = self.append(self.event(
            actor(),
            EventKind::PersonaBorn(PersonaBorn {
                persona_id: seed.id.clone(),
                name: seed.name.clone(),
                birth_kind: BirthKind::Seed,
                parents: vec![],
                generation: 0,
                inherited_memory_ids: vec![],
                // v2.1 Task 2 (O-R4): a new birth holds the room's tools.
                tools_allowed: room_tools::tools::with_room_tools(&seed.tools_allowed),
                model_origin: gene.as_ref().map(|_| room_core::kinds::ModelOrigin::Drawn),
                seeds: vec![], // v2 Task 2
                mix_fallback: None,
                origin: None,                                         // v2 Task 5
                model: gene,                                          // v2 Task 1
                genotype: genes.as_ref().map(|g| g.genotype.clone()), // v2.2 Task 2
                expressed: genes.map(|g| g.expressed),
                inherited: None, // v2.2 Task 3
                mutation: None,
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
            FIXED_SEAT_REASON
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
            memory_id: MemoryId::new(self.ids().next_id(prefix::MEMORY)),
            persona_id,
            kind,
            text,
            importance: SEED_MEMORY_IMPORTANCE,
            day: 0,
            links: vec![],
            source_ids: vec![],
            evidence: vec![],
            about_persona_id: None,
            respect: None, // v1 Task 6
            warmth: None,
        }
    }
}
