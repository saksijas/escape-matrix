//! Births keep the population (design §5.4; v0 Task 10).
//!
//! [`one`] draws the birth kind from the current `birth` rule with
//! `Rng::for_draw(rng_seed, ["birth", day, n])` (`n` = births already
//! recorded that day, so a resumed tick draws the same), tries that kind
//! first and then the others in the order child → clone → immigrant:
//!
//! - **child**: parents are the two living personas with the
//!   highest mean `rewrite_delta` over the last `stagnation_days` (only
//!   personas with at least one vitality row, so not today's newborns).
//!   One `CallKind::Blend` call, forced to `blend {name, text}` (D12),
//!   writes the child; then `persona.born` (generation = max parent + 1,
//!   the standard tool list, `inherited_memory_ids` = the originals of the
//!   top 5 distilled notes of each parent), v1 `{birth, "A+B", blend}`
//!   (`mutation = blend`), the seat, the copied notes (`links = [original]`),
//!   two relationship stubs ("I am the child of A and B"), then one
//!   [`crate::mutation::random`] → v2 `random:<op>`. Fewer than two
//!   parents, or a blend that fails twice (`reflection.failed { reason:
//!   "blend" }` on the first parent), falls through.
//! - **clone**: a random retired persona not cloned before: its current
//!   philosophy as v1 (`{birth, <id>, clone}`, no mutation), its tools, all
//!   its distilled notes copied, no episodes.
//! - **immigrant**: a random library seed never born in this room (the
//!   library comes from the engine, or the seeds dir when resumed): its
//!   philosophy and tools, and its seed memories when `seed_memories =
//!   rich`. v2 Task 2 (D53, a **mixed newcomer**): with two or more
//!   unseated seeds, a second one is drawn from the same RNG and one
//!   forced `blend` call (the child's machinery and role) writes a new
//!   persona (a fresh id, `seeds: [a, b]`, both seeds' tools and seed
//!   memories, v1 `{birth, "a+b", mix}` with `mutation = blend`), then
//!   the usual [`crate::mutation::random`]. Fewer than two unseated seeds,
//!   or a blend that fails twice or hits a provider error, falls back to
//!   the v1 single seed (`seeds: [a]`, `mix_fallback` says why); a budget
//!   clamp falls back too and then pauses the room as always. A blend
//!   failure never blocks the birth.
//!
//! v2 Task 2 (design v2 §5.2, D44, D49): with a pool, every birth carries
//! a gene. A child takes one parent's (picked by the seeded RNG), or with
//! probability `model_mutation_rate` redraws ([`child_gene`]); a clone
//! keeps its original's; an immigrant draws fresh ([`immigrant_gene`]).
//! Without a pool no birth has a gene, exactly as v1.
//!
//! `persona.born` is caused by the `persona.retired` it replaces (the
//! idempotence key: a retirement with a birth caused by it is replaced).

use room_core::config::{ModelRef, Pool, SeedMemories};
use room_core::event::{Actor, By, ByKind, NewEvent, Provenance};
use room_core::id::{EventId, MemoryId, PersonaId, prefix};
use room_core::kinds::SpendOn; // v3 Task 3
use room_core::kinds::{
    BirthKind, EventKind, MemoryKind, MemoryWritten, ModelOrigin, Mutation, PersonaBorn,
    PersonaSeated, PersonaVersioned, ReflectionFailed,
};
use room_core::kinds::{BirthOrigin, ChildWishLapsed}; // v2 Task 5
use room_core::seed::Seed;
use room_core::traits::TraitKind; // final review I2
use room_llm::{CallContext, CallKind, ChatRequest, Message, Role};
use room_store::{LivingPersona, Memory};
use room_tools::tools::{BLEND, COMPOSE}; // v2.2 Task 3: COMPOSE
use serde::Deserialize;
use serde_json::Value;

use crate::engine::{Engine, EngineError, SEED_MEMORY_IMPORTANCE};
use crate::genotype::{self, Inheritance}; // v2.2 Task 3
use crate::memory::{IMPORTANCE_MAX, IMPORTANCE_MIN};
use crate::mutation::{self, STRUCTURED_MAX_TOKENS, Structured, forced_call, text_fields};
use crate::personas::{STANDARD_TOOLS, seed_evidence};
use crate::prompt::{clean, one_line};
use crate::rng::{Rng, draw_seed};
use crate::rules;
use crate::tools::schemas;

/// The actor of births and their blend calls.
pub const BIRTH_ACTOR: &str = "birth";
/// Distilled notes a child inherits from each parent.
pub const INHERIT_PER_PARENT: usize = 5;
/// Importance of a child's relationship stub.
pub const STUB_IMPORTANCE: u8 = 5;
/// `reflection.failed.reason` of a failed blend.
pub const BLEND_FAILED: &str = "blend";
/// Longest child name a blend may give.
pub const MAX_NAME_CHARS: usize = 64;

// v2 Task 2 (D53)
/// `mix_fallback` prefix: fewer than two unseated seeds remain.
pub const MIX_FEW_SEEDS: &str = "fewer than two unseated seeds";
/// `mix_fallback` prefix: the blend failed twice or its call failed.
pub const MIX_BLEND_FAILED: &str = "blend failed";
/// `mix_fallback` prefix: the blend call was clamped by a budget wall.
pub const MIX_BLEND_CLAMPED: &str = "blend clamped";
/// `by.via` of a mixed newcomer's v1.
pub const MIX_VIA: &str = "mix";

// v2 Task 5 (design v2 §5.7, D54)
/// `by.via` of a chosen child's v1.
pub const CHOSEN_VIA: &str = "chosen";
/// `child.wish_lapsed.reason` prefix: the room is at `population_max`.
pub const LAPSE_FULL: &str = "population full";
/// `child.wish_lapsed.reason` prefix: the day already had its chosen birth.
pub const LAPSE_ONE_A_DAY: &str = "already one chosen birth today";
/// `child.wish_lapsed.reason` prefix: a parent no longer lives.
pub const LAPSE_GONE: &str = "a parent no longer lives";
/// `child.wish_lapsed.reason` prefix: no valid blend after one retry, or
/// the provider failed.
pub const LAPSE_BLEND_FAILED: &str = "blend failed";
/// `child.wish_lapsed.reason` prefix (fix round 1, ruling V-R13): the two
/// are kin. The reflection already refuses such a wish; this is the guard.
pub const LAPSE_KIN: &str = "kin";
/// `child.wish_lapsed.reason` prefix: this blend call hit a budget wall.
pub const LAPSE_BLEND_CLAMPED: &str = "blend clamped";
// Bond rule (Mustafa, 2026-11-06)
/// `child.wish_lapsed.reason` prefix: the bond has not grown both ways
/// ([`bond`]).
pub const LAPSE_BOND: &str = "bond";
/// `child.wish_lapsed.reason` prefix: a parent had a child too recently
/// ([`cooldown`]).
pub const LAPSE_COOLDOWN: &str = "cooldown";

// v2 Task 2 (design v2 §5.2, D44, D49)
/// A child's gene. One draw from `Rng::for_draw(rng_seed, ["gene-birth",
/// day, n])` gives the mutation coin (`< rate` → a redraw from `pool`
/// seeded by `["gene-mutate", day, n]`, origin `mutated`), the next picks
/// a parent, whose gene the child takes (`inherited {parent}`). A picked
/// parent without a gene (born before v2) yields to the other; with
/// neither, the child redraws (`mutated`).
pub fn child_gene(
    pool: &Pool,
    rate: f64,
    rng_seed: u64,
    day: u32,
    n: u32,
    parents: &[(PersonaId, Option<ModelRef>)],
) -> (ModelRef, ModelOrigin) {
    let (d, k) = (day.to_string(), n.to_string());
    let mut rng = Rng::for_draw(rng_seed, &["gene-birth", &d, &k]);
    let coin = rng.unit();
    let len = parents.len();
    let pick = if len == 0 {
        0
    } else {
        usize::try_from(rng.below(len as u64)).expect("index fits usize")
    };
    let redraw = || {
        (
            pool.draw(draw_seed(rng_seed, &["gene-mutate", &d, &k])),
            ModelOrigin::Mutated,
        )
    };
    if coin < rate {
        return redraw();
    }
    (0..len)
        .map(|i| &parents[(pick + i) % len])
        .find_map(|(p, g)| {
            g.clone()
                .map(|g| (g, ModelOrigin::Inherited { parent: p.clone() }))
        })
        .unwrap_or_else(redraw)
}

// v2 Task 2
/// An immigrant's gene: a fresh weighted draw seeded by
/// `["gene-immigrant", day, n]`.
pub fn immigrant_gene(pool: &Pool, rng_seed: u64, day: u32, n: u32) -> ModelRef {
    pool.draw(draw_seed(
        rng_seed,
        &["gene-immigrant", &day.to_string(), &n.to_string()],
    ))
}

/// The `birth` rule's value (design §5.11).
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BirthRule {
    pub child: f64,
    pub clone: f64,
    pub immigrant: f64,
}

impl BirthRule {
    /// The kind a uniform draw `u` in `[0, 1)` lands on.
    pub fn kind(&self, u: f64) -> BirthKind {
        if u < self.child {
            BirthKind::Child
        } else if u < self.child + self.clone {
            BirthKind::Clone
        } else {
            BirthKind::Immigrant
        }
    }
}

/// One birth caused by `cause` (the retirement it replaces, if any).
/// `Ok(None)`: no kind could be born (no parents, nobody left to clone, no
/// unseated seed).
pub async fn one(
    engine: &mut Engine,
    cause: Option<EventId>,
) -> Result<Option<(PersonaId, BirthKind)>, EngineError> {
    let index = engine.store.lock().births_on(&engine.room_id, engine.day)?;
    let rule: BirthRule = rules::get(&engine.store.lock(), &engine.room_id, "birth")?;
    let (day, n) = (engine.day.to_string(), index.to_string());
    let drawn = rule.kind(Rng::for_draw(engine.rng_seed, &["birth", &day, &n]).unit());
    let mut order = vec![drawn];
    for k in [BirthKind::Child, BirthKind::Clone, BirthKind::Immigrant] {
        if k != drawn {
            order.push(k);
        }
    }
    for kind in order {
        let born = match kind {
            BirthKind::Child => child(engine, cause.clone(), index).await?,
            BirthKind::Clone => clone(engine, cause.clone(), index)?,
            _ => immigrant(engine, cause.clone(), index).await?, // v2 Task 2
        };
        if let Some(id) = born {
            return Ok(Some((id, kind)));
        }
    }
    Ok(None)
}

/// The two parent candidates, best first.
fn parents(engine: &Engine) -> Result<Vec<LivingPersona>, EngineError> {
    // v2.1 Task 7 (A12): no chair; the Moderator may be a parent too.
    // Fix round 1: the one stagnation window (`stagnation.days`).
    let window = rules::get::<crate::evolution::StagnationRule>(
        &engine.store.lock(),
        &engine.room_id,
        "stagnation",
    )?
    .days;
    let to = engine.day;
    let from = (to + 1).saturating_sub(window.max(1));
    let mut ranked: Vec<(f64, usize, LivingPersona)> = vec![];
    let fetched = engine
        .store
        .lock()
        .living_personas(&engine.room_id)?
        .into_iter()
        .enumerate();
    for (i, p) in fetched {
        let rows = engine
            .store
            .lock()
            .vitality_window(&engine.room_id, &p.persona_id, from, to)?;
        if rows.is_empty() {
            continue;
        }
        let mean = rows.iter().map(|r| r.rewrite_delta).sum::<f64>() / rows.len() as f64;
        ranked.push((mean, i, p));
    }
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    Ok(ranked.into_iter().take(2).map(|(_, _, p)| p).collect())
}

/// `persona`'s best distilled notes: by importance, then newest. v1 Task
/// 7 (D29): a quarantined note is never inherited.
fn top_distilled(
    engine: &Engine,
    persona: &PersonaId,
    n: usize,
) -> Result<Vec<Memory>, EngineError> {
    let quarantined = engine.store.lock().quarantined(&engine.room_id)?; // v1 Task 7
    let mut notes: Vec<(usize, Memory)> = engine
        .store
        .lock()
        .memories_for(&engine.room_id, persona)?
        .into_iter()
        .filter(|m| m.kind == MemoryKind::Distilled && !quarantined.contains(&m.memory_id))
        .enumerate()
        .collect();
    notes.sort_by(|a, b| b.1.importance.cmp(&a.1.importance).then(b.0.cmp(&a.0)));
    Ok(notes.into_iter().take(n).map(|(_, m)| m).collect())
}

fn actor() -> Actor {
    Actor::system(BIRTH_ACTOR)
}

fn birth_provenance(id: String, via: &str, reason: String, evidence: Vec<String>) -> Provenance {
    Provenance {
        by: By {
            kind: ByKind::Birth,
            id,
            via: via.into(),
        },
        reason,
        evidence,
    }
}

// Fix round 1 (ruling D15)
/// Every event of one birth — `persona.born` → v1 → `persona.seated` →
/// its first memories — written by ONE `Store::append_all` transaction, so
/// a crash or a refusal leaves either the whole persona or nothing (no
/// orphan that is born without a philosophy, eats the retirement it
/// replaces, or holds a seed). Ids are minted as each event is built, so the
/// `caused_by` chain is complete before anything is written.
struct BirthBatch {
    persona: PersonaId,
    born: EventId,
    v1: EventId,
    events: Vec<NewEvent>,
}

impl BirthBatch {
    fn new(
        engine: &Engine,
        cause: Option<EventId>,
        born: PersonaBorn,
        philosophy: String,
        provenance: Provenance,
        mutation: Mutation,
        seat_reason: String,
    ) -> Self {
        let persona = born.persona_id.clone();
        let mut b = engine.event_now(actor(), EventKind::PersonaBorn(born));
        if let Some(c) = cause {
            b = b.caused_by(c);
        }
        let v1 = engine
            .event_now(
                actor(),
                EventKind::PersonaVersioned(PersonaVersioned {
                    persona_id: persona.clone(),
                    version: 1,
                    philosophy,
                    provenance,
                    mutation,
                    prev_version: None,
                    diff: String::new(),
                }),
            )
            .caused_by(b.id.clone());
        let seat = engine
            .event_now(
                Actor::system("chair"),
                EventKind::PersonaSeated(PersonaSeated {
                    persona_id: persona.clone(),
                    version: 1,
                    reason: seat_reason,
                }),
            )
            .caused_by(v1.id.clone());
        Self {
            persona,
            born: b.id.clone(),
            v1: v1.id.clone(),
            events: vec![b, v1, seat],
        }
    }

    /// A `memory.written` of the newborn on the engine's day, caused by the
    /// birth (what `memory::write` would append, without appending).
    fn memory(
        &mut self,
        engine: &Engine,
        kind: MemoryKind,
        text: String,
        importance: u8,
        about: Option<PersonaId>,
        links: Vec<String>,
    ) {
        let body = EventKind::MemoryWritten(MemoryWritten {
            memory_id: MemoryId::new(engine.ids().next_id(prefix::MEMORY)),
            persona_id: self.persona.clone(),
            kind,
            text,
            importance: importance.clamp(IMPORTANCE_MIN, IMPORTANCE_MAX),
            day: engine.day,
            links,
            source_ids: vec![],
            evidence: vec![],
            about_persona_id: about,
            respect: None, // v1 Task 6
            warmth: None,
        });
        self.events
            .push(engine.event_now(actor(), body).caused_by(self.born.clone()));
    }

    /// Copies of `notes` that link their originals.
    fn inherit(&mut self, engine: &Engine, notes: &[Memory]) {
        for m in notes {
            self.memory(
                engine,
                MemoryKind::Distilled,
                m.text.clone(),
                m.importance,
                None,
                vec![m.memory_id.to_string()],
            );
        }
    }

    /// Writes the whole birth; returns the v1 event id.
    fn commit(self, engine: &mut Engine) -> Result<EventId, EngineError> {
        engine.store.lock().append_all(self.events)?;
        Ok(self.v1)
    }
}

async fn child(
    engine: &mut Engine,
    cause: Option<EventId>,
    index: u32,
) -> Result<Option<PersonaId>, EngineError> {
    let parents = parents(engine)?;
    let [a, b] = parents.as_slice() else {
        return Ok(None);
    };
    let (a, b) = (a.clone(), b.clone());
    match child_of(engine, cause, index, &a, &b, None).await? {
        Made::Born(id) => Ok(Some(id)),
        Made::Failed(response) => {
            engine.append(
                engine
                    .event_now(
                        actor(),
                        EventKind::ReflectionFailed(ReflectionFailed {
                            persona_id: a.persona_id.clone(),
                            reason: BLEND_FAILED.to_owned(),
                        }),
                    )
                    .caused_by(response),
            )?;
            Ok(None)
        }
        // Final review I2: the same failure, with no call behind it.
        Made::Uncomposable(why) => {
            engine.append(engine.event_now(
                actor(),
                EventKind::ReflectionFailed(ReflectionFailed {
                    persona_id: a.persona_id.clone(),
                    reason: format!("{BLEND_FAILED}: {why}"),
                }),
            ))?;
            Ok(None)
        }
    }
}

// v2 Task 5
/// What [`child_of`] made: a child, or no valid blend (the last response).
enum Made {
    Born(PersonaId),
    Failed(EventId),
    // Final review I2: an expressed atom the library no longer holds; no
    // compose call was made.
    Uncomposable(String),
}

// v2 Task 5 (D54)
/// The two `child.wished` events behind a chosen birth, in order.
#[derive(Clone)]
struct Chosen {
    first: EventId,
    second: EventId,
    // v3 Task 3 (R7): each wisher's offer toward the price, if it made one.
    first_coins: Option<u32>,
    second_coins: Option<u32>,
}

/// A child of `a` and `b`: the forced blend, then the whole birth and its
/// random mutation. v2 Task 5: shared by the tick's child (`chosen =
/// None`, unchanged) and a chosen birth (`origin: chosen`, the wishes as
/// evidence, no retirement behind it).
async fn child_of(
    engine: &mut Engine,
    cause: Option<EventId>,
    index: u32,
    a: &LivingPersona,
    b: &LivingPersona,
    chosen: Option<Chosen>,
) -> Result<Made, EngineError> {
    // v2.2 Task 3 (G4, G12): with a library, the child inherits genes
    // (never the parents' rewritten text) and is composed from its
    // expressed atoms; without one, today's blend, unchanged.
    let inheritance = match engine.traits {
        Some(_) => Some(inherit_from(engine, index, &a.persona_id, &b.persona_id)?),
        None => None,
    };
    let (system, user, tool) = match &inheritance {
        Some(inh) => {
            // Final review I2: never a prompt short of a line.
            let lines = match compose_user(engine, inh) {
                Ok(lines) => lines,
                Err(why) => return Ok(Made::Uncomposable(why)),
            };
            let made = if chosen.is_some() {
                "A new persona is born in the room from two parents who chose to have a child \
                 together."
            } else {
                "A new persona is born in the room from two parents."
            };
            (
                compose_system(made),
                format!(
                    "Its parents: {} and {}.\n\n{}",
                    clean(&a.name),
                    clean(&b.name),
                    lines
                ),
                COMPOSE,
            )
        }
        None => (
            if chosen.is_some() {
                // v2 Task 5
                "A new persona is born in the room from two parents who chose to have a child \
                 together. Write it: one philosophy, first person, 150 to 300 words, that blends \
                 both parents' beliefs into something that is neither of them, and a short name \
                 for it. Call blend once."
            } else {
                "A new persona is born in the room from two parents. Write it: one \
                 philosophy, first person, 150 to 300 words, that blends both parents' beliefs \
                 into something that is neither of them, and a short name for it. Call blend \
                 once."
            }
            .to_owned(),
            format!(
                "Parent A, {} (id: {}):\n{}\n\nParent B, {} (id: {}):\n{}\n\nBlend now.\n",
                clean(&a.name),
                clean(a.persona_id.as_str()),
                clean(&a.philosophy).trim_end(),
                clean(&b.name),
                clean(b.persona_id.as_str()),
                clean(&b.philosophy).trim_end(),
            ),
            BLEND,
        ),
    };
    let accepted = match blend(engine, cause.clone(), index, system, user, tool).await? {
        Structured::Accepted(acc) => acc,
        Structured::Failed { response, .. } => return Ok(Made::Failed(response)),
    };
    let (name, text) = accepted.value;
    let room = engine.room_id.clone();
    let gen_of = |p: &PersonaId| -> Result<u32, EngineError> {
        Ok(engine
            .store
            .lock()
            .persona_row(&room, p)?
            .map_or(0, |r| r.generation))
    };
    let generation = gen_of(&a.persona_id)?.max(gen_of(&b.persona_id)?) + 1;
    let mut notes = top_distilled(engine, &a.persona_id, INHERIT_PER_PARENT)?;
    notes.extend(top_distilled(engine, &b.persona_id, INHERIT_PER_PARENT)?);
    // v2 Task 2 (D44, D49): one parent's gene, or a redraw.
    let gene = match engine.router.pool().cloned() {
        Some(pool) => {
            let rate = model_mutation_rate(engine)?;
            let mut parents = vec![];
            for p in [&a.persona_id, &b.persona_id] {
                parents.push((p.clone(), engine.store.lock().persona_gene(&room, p)?));
            }
            Some(child_gene(
                &pool,
                rate,
                engine.rng_seed,
                engine.day,
                index,
                &parents,
            ))
        }
        None => None,
    };
    let (model, model_origin) = gene.unzip();
    let id = PersonaId::new(engine.ids().next_id(prefix::PERSONA));
    let pair = format!("{}+{}", a.persona_id, b.persona_id);
    // v2 Task 5 (D54): a chosen birth names its origin and cites the wishes.
    let (via, reason, mut evidence, seat) = match &chosen {
        Some(c) => (
            CHOSEN_VIA,
            format!(
                "chosen child of {} and {}: each named the other on day {}",
                a.persona_id, b.persona_id, engine.day
            ),
            vec![c.first.to_string(), c.second.to_string()],
            format!(
                "birth: chosen child of {} and {}",
                a.persona_id, b.persona_id
            ),
        ),
        None => (
            "blend",
            format!("blend of {} and {}", a.persona_id, b.persona_id),
            vec![],
            format!("birth: child of {} and {}", a.persona_id, b.persona_id),
        ),
    };
    evidence.push(accepted.called.to_string());
    let mut batch = BirthBatch::new(
        engine,
        Some(cause.unwrap_or_else(|| accepted.called.clone())),
        PersonaBorn {
            persona_id: id.clone(),
            name,
            birth_kind: BirthKind::Child,
            parents: vec![a.persona_id.clone(), b.persona_id.clone()],
            generation,
            inherited_memory_ids: notes.iter().map(|m| m.memory_id.clone()).collect(),
            // v2.1 Task 2 (O-R4): and the room's tools.
            tools_allowed: crate::society::born_tools(
                engine,
                room_tools::tools::with_room_tools(
                    &STANDARD_TOOLS
                        .iter()
                        .map(|t| (*t).to_owned())
                        .collect::<Vec<_>>(),
                ),
            ), // v3 Task 2
            model, // v2 Task 2
            model_origin,
            seeds: vec![],
            mix_fallback: None,
            origin: chosen.as_ref().map(|_| BirthOrigin::Chosen), // v2 Task 5
            // v2.2 Task 3 (G12): the inherited genes, when the room has a
            // library.
            genotype: inheritance.as_ref().map(|i| i.genes.genotype.clone()),
            expressed: inheritance.as_ref().map(|i| i.genes.expressed.clone()),
            inherited: inheritance.as_ref().map(|i| i.inherited.clone()),
            mutation: inheritance.and_then(|i| i.mutation),
        },
        text,
        birth_provenance(pair, via, reason, evidence),
        Mutation::Blend,
        seat,
    );
    // v1 Task 6 (design v1 §5.7, D32): a child gets the parents' distilled
    // notes and these two stubs, never a parent's relationship memories (or
    // their respect and warmth); `relationships.rs` child_inherits_no_grudge.
    batch.inherit(engine, &notes);
    let stub = format!(
        "I am the child of {} ({}) and {} ({}).",
        one_line(&a.name),
        a.persona_id,
        one_line(&b.name),
        b.persona_id
    );
    for parent in [&a.persona_id, &b.persona_id] {
        batch.memory(
            engine,
            MemoryKind::Relationship,
            stub.clone(),
            STUB_IMPORTANCE,
            Some(parent.clone()),
            vec![],
        );
    }
    let v1 = batch.commit(engine)?;
    // The mutation is a model call, so it cannot share the transaction; a
    // crash before it is finished by the next tick (evolution step 4a).
    mutation::random(engine, &id, Some(v1)).await?;
    Ok(Made::Born(id))
}

// v2 Task 2 (D49)
/// The room's `model_mutation_rate` rule; the knob when a pool was added
/// to a room seeded without one (the rule was never applied).
fn model_mutation_rate(engine: &Engine) -> Result<f64, EngineError> {
    let current = engine
        .store
        .lock()
        .current_rule(&engine.room_id, "model_mutation_rate")?;
    match current {
        Some(_) => rules::get(&engine.store.lock(), &engine.room_id, "model_mutation_rate"),
        None => Ok(engine.knobs.persona.model_mutation_rate),
    }
}

/// One forced `blend {name, text}` call (ruling D12) on the `persona` role
/// (ruling V-R5), shared by a child and a mixed newcomer (v2 Task 2).
/// v2.2 Task 3: `tool` is `blend`, or `compose` for a birth composed from
/// its expressed atoms (same call kind, role and budget path).
async fn blend(
    engine: &mut Engine,
    cause: Option<EventId>,
    index: u32,
    system: String,
    user: String,
    tool: &str,
) -> Result<Structured<(String, String)>, EngineError> {
    engine.check_walls()?;
    let ctx = CallContext {
        actor: actor(),
        session_id: Some(engine.session_id()),
        group_id: None,
        turn_id: None,
        caused_by: cause,
        persona: None,
        day: engine.day,
        round: engine.round,
        slot: index,
        kind: CallKind::Blend,
    };
    let req = ChatRequest {
        system,
        messages: vec![Message {
            role: Role::User,
            content: user,
        }],
        tools: schemas(&[tool.to_owned()]),
        max_tokens: STRUCTURED_MAX_TOKENS,
        temperature: None,
        // Ruling D12: the model must call blend (or compose).
        tool_choice: Some(tool.to_owned()),
    };
    let check = |args: &Value| {
        let f = text_fields(args, &["name", "text"])?;
        let name = one_line(f[0].trim());
        if name.chars().count() > MAX_NAME_CHARS {
            return Err(format!("`name` is longer than {MAX_NAME_CHARS} characters"));
        }
        Ok((name, f[1].clone()))
    };
    forced_call(engine, ctx, req, tool, &actor(), check).await
}

// v2.2 Task 3 (design v2.2 G3, G10, G12)
/// The genes of a birth from parents `a` and `b` (personas of the room; a
/// parent without a recorded genotype counts with what the upgrade would
/// record, [`genotype::genes_of`]).
fn inherit_from(
    engine: &Engine,
    index: u32,
    a: &PersonaId,
    b: &PersonaId,
) -> Result<Inheritance, EngineError> {
    let mut parents = vec![];
    for p in [a, b] {
        let Some((g, _)) = genotype::genes_of(engine, p)? else {
            return Err(EngineError::UnknownPersona(p.clone()));
        };
        parents.push(g.genotype);
    }
    inherit_genotypes(engine, index, &parents[0], &parents[1])
}

// v2.2 Task 3
/// [`genotype::inherit`] with the room's library, seed, day, current
/// `mutation_rate` rule and [`genotype::strengths`]. Only called with a
/// library.
fn inherit_genotypes(
    engine: &Engine,
    index: u32,
    a: &room_core::traits::Genotype,
    b: &room_core::traits::Genotype,
) -> Result<Inheritance, EngineError> {
    let lib = engine
        .traits
        .clone()
        .expect("inheritance needs the trait library");
    let rate: f64 = rules::get(&engine.store.lock(), &engine.room_id, "mutation_rate")?;
    let strengths = genotype::strengths(engine)?; // v2.2 Task 4
    Ok(genotype::inherit(
        &lib,
        engine.rng_seed,
        engine.day,
        index,
        a,
        b,
        rate,
        &|id| strengths.of(id),
    ))
}

// v2.2 Task 3 (G4, G15, G19)
/// The compose call's system prompt, after `made` (how the persona came
/// to be). It names no trait, kind, source or strength.
fn compose_system(made: &str) -> String {
    format!(
        "{made} It is made of the lines below; each is something it is. Write it: one \
         philosophy, first person, 150 to 300 words, that lives every line as one whole person \
         in its own words, woven together with no list and no headings. Keep every line's \
         meaning and leave none out. Give it a short name. Call compose once."
    )
}

// v2.2 Task 3 (G4, G15, G19)
/// The compose call's lines: the expressed atoms' texts, one per line in
/// kind order, unlabelled. Hidden alleles stay silent (G19).
///
/// Final review I2: an expressed atom the library does not hold is an
/// error (the birth fails as a failed compose would), never a prompt with
/// a line left out.
fn compose_user(engine: &Engine, inh: &Inheritance) -> Result<String, String> {
    let lib = engine
        .traits
        .clone()
        .expect("composition needs the trait library");
    let mut out = String::from("The lines it is made of:\n");
    for kind in TraitKind::ALL {
        let Some(id) = inh.genes.expressed.get(&kind) else {
            return Err(format!("no expressed {} atom", kind.as_str()));
        };
        let Some(atom) = lib.get(id) else {
            return Err(format!(
                "expressed {} atom {id} is not in the trait library",
                kind.as_str()
            ));
        };
        out.push_str(clean(atom.text.trim()).trim_end());
        out.push('\n');
    }
    out.push_str("\nCompose now.\n");
    Ok(out)
}

// v2 Task 5 (design v2 §5.7, D54): chosen parenthood.
/// The end-of-day chosen births of the engine's day (evolution step 4c).
///
/// Mutual pairs: A named B and B named A in today's `child.wished`, taken
/// in the order the second wish was made. Each pair not yet settled today
/// (a chosen birth or a `child.wish_lapsed`; so a resumed tick never asks
/// twice) is, in turn:
/// - (fix round 1) the walls first: a kill, halt or pause that already
///   holds propagates before anything is recorded;
/// - lapsed if either parent no longer lives (`a parent no longer lives`);
/// - lapsed if the two are kin (`kin`; ruling V-R13, a guard: the
///   reflection already refuses such a wish);
/// - (bond rule, 2026-11-06) lapsed if the bond has not grown both ways
///   (`bond`, [`bond`]) or a parent had a child within
///   `parent_cooldown_days` (`cooldown`, [`cooldown`]);
/// - lapsed if today already has its one chosen birth;
/// - lapsed if the living population is at `population_max` (`population
///   full`), so a chosen birth never takes the room past it;
/// - otherwise born: [`child_of`] with `origin: chosen`, the gene from one
///   parent ([`child_gene`]), no retirement. A blend that fails twice or
///   whose provider fails lapses the wish. Since the walls were clear just
///   before, only a clamp raised by this blend call lapses the wish
///   (`blend clamped`), and then the pause propagates as always.
///
/// Returns the child born, if one was.
pub async fn chosen(engine: &mut Engine) -> Result<Option<PersonaId>, EngineError> {
    let room = engine.room_id.clone();
    let day = engine.day;
    let wishes = engine.store.lock().child_wishes_on(&room, day)?;
    // Mutual pairs, in the order consent became mutual.
    let mut pairs: Vec<(PersonaId, PersonaId, Chosen)> = vec![];
    for (j, w) in wishes.iter().enumerate() {
        let Some(first) = wishes[..j]
            .iter()
            .find(|f| f.persona_id == w.with && f.with == w.persona_id)
        else {
            continue;
        };
        pairs.push((
            first.persona_id.clone(),
            w.persona_id.clone(),
            Chosen {
                first: first.event_id.clone(),
                second: w.event_id.clone(),
                first_coins: first.coins, // v3 Task 3
                second_coins: w.coins,    // v3 Task 3
            },
        ));
    }
    let mut born = None;
    for (a, b, wished) in pairs {
        let settled = engine.store.lock().child_wishes_settled(&room, day)?;
        let mut done_today = false;
        let mut this_settled = false;
        for (x, y, birth) in &settled {
            done_today |= *birth;
            this_settled |= (x == &a && y == &b) || (x == &b && y == &a);
        }
        if this_settled {
            continue;
        }
        // Fix round 1: a kill, halt or pause that already holds stops here,
        // before anything is recorded (no lapse, no blend); the wish stays
        // open for a resumed tick.
        engine.check_walls()?;
        let living = engine.store.lock().living_personas(&room)?;
        let find = |p: &PersonaId| living.iter().find(|l| &l.persona_id == p).cloned();
        let (Some(pa), Some(pb)) = (find(&a), find(&b)) else {
            let gone: Vec<&str> = [&a, &b]
                .into_iter()
                .filter(|p| find(p).is_none())
                .map(PersonaId::as_str)
                .collect();
            let why = format!("{LAPSE_GONE}: {} retired today", gone.join(" and "));
            lapse(engine, &a, &b, &wished, why)?;
            continue;
        };
        // Fix round 1 (ruling V-R13): kin never have a chosen child. The
        // reflection refuses such a wish; this guards the log anyway.
        if kin(engine, &a, &b)? {
            lapse(
                engine,
                &a,
                &b,
                &wished,
                format!("{LAPSE_KIN}: {a} and {b} are kin"),
            )?;
            continue;
        }
        // Bond rule (2026-11-06): a grown bond both ways, then the parent
        // cooldown; both read only from the log.
        if let Some(why) = bond(engine, &a, &b)? {
            lapse(engine, &a, &b, &wished, format!("{LAPSE_BOND}: {why}"))?;
            continue;
        }
        if let Some(why) = cooldown(engine, &a, &b)? {
            lapse(engine, &a, &b, &wished, format!("{LAPSE_COOLDOWN}: {why}"))?;
            continue;
        }
        if done_today {
            lapse(engine, &a, &b, &wished, LAPSE_ONE_A_DAY.to_owned())?;
            continue;
        }
        let max = rules::population_max(engine)?;
        if living.len() >= max as usize {
            let why = format!(
                "{LAPSE_FULL}: {} living of population_max {max}",
                living.len()
            );
            lapse(engine, &a, &b, &wished, why)?;
            continue;
        }
        // v3 Task 3 (R7): the parents pay before the blend; a shortfall
        // lapses the wish with nothing spent.
        if let Err(why) = pay_for_child(engine, &a, &b, &wished)? {
            lapse(engine, &a, &b, &wished, format!("{LAPSE_PRICE}: {why}"))?;
            continue;
        }
        let index = engine.store.lock().births_on(&room, day)?;
        let why = match child_of(
            engine,
            Some(wished.second.clone()),
            index,
            &pa,
            &pb,
            Some(wished.clone()),
        )
        .await
        {
            Ok(Made::Born(id)) => {
                crate::wealth::pay_child(engine, &id, &wished.second)?; // v3 Task 3
                born = Some(id);
                continue;
            }
            Ok(Made::Failed(response)) => {
                format!("{LAPSE_BLEND_FAILED}: no valid blend call after one retry ({response})")
            }
            Ok(Made::Uncomposable(why)) => format!("{LAPSE_BLEND_FAILED}: {why}"), // final review I2
            // The child was committed and its random mutation stopped (a
            // clamp, a kill): the birth stands; evolution step 4a finishes
            // the mutation on the resumed tick. Never a lapse.
            Err(e) if pair_born(engine, &a, &b)? => return Err(e),
            // This blend call's own clamp (the walls were clear just
            // before): the wish lapses, then the room pauses as always. A
            // halt or any other pause is not a clamp and propagates.
            Err(EngineError::Paused { reason })
                if engine.budget_hold().is_some() && !engine.is_halted() =>
            {
                // v3 Task 3; v3 final fix wave (M2): one write.
                refund_and_lapse(
                    engine,
                    &a,
                    &b,
                    &wished,
                    format!("{LAPSE_BLEND_CLAMPED}: {reason}"),
                )?;
                return Err(EngineError::Paused { reason });
            }
            Err(EngineError::Router(_)) => {
                format!("{LAPSE_BLEND_FAILED}: the provider call failed")
            }
            Err(e) => return Err(e),
        };
        refund_and_lapse(engine, &a, &b, &wished, why)?; // v3 Task 3; final fix wave (M2)
    }
    Ok(born)
}

// v3 Task 3 (R7)
/// The reason prefix of a wish that lapsed on the price.
pub const LAPSE_PRICE: &str = "price";

// v3 Task 3 (R7)
/// What a chosen birth costs each parent. The first wisher pays
/// `min(offer, birth)` and the second what is left, which it must have
/// offered; both must be able to pay. Nothing is recorded unless both
/// can pay (checked beforehand, then the first is charged, then the second).
/// `Ok(Err(why))`: the wish lapses. `Ok(Ok((a, b)))`: what each paid (0, 0
/// without wealth).
fn pay_for_child(
    engine: &mut Engine,
    a: &PersonaId,
    b: &PersonaId,
    wished: &Chosen,
) -> Result<Result<(u32, u32), String>, EngineError> {
    if !engine.society.wealth {
        return Ok(Ok((0, 0)));
    }
    let Some(eco) = crate::wealth::economy(engine)? else {
        return Ok(Ok((0, 0)));
    };
    let default = eco.birth / 2;
    let first_pays = wished.first_coins.unwrap_or(default).min(eco.birth);
    let owed = eco.birth - first_pays;
    let offered = wished.second_coins.unwrap_or(default);
    if offered < owed {
        return Ok(Err(format!(
            "{b} offered {offered} of the {owed} still owed after {a} paid {first_pays}"
        )));
    }
    // Fix round 1: a resumed tick (a halt, a kill, a crash between the two
    // charges) reuses what this wish already paid and charges the rest.
    let cause = &wished.second;
    let day = engine.day;
    let room = engine.room_id.clone();
    let already: Vec<PersonaId> = engine
        .store
        .lock()
        .events_on_day(&room, &["wealth.spent"], day)?
        .into_iter()
        .filter(|e| e.caused_by.as_ref() == Some(cause))
        .filter_map(|e| match e.body {
            EventKind::WealthSpent(s) if s.on == SpendOn::Birth => Some(s.by),
            _ => None,
        })
        .collect();
    let shares = [(a, first_pays), (b, owed)];
    for (who, share) in shares {
        if already.contains(who) {
            continue;
        }
        let have = crate::wealth::try_balance(engine, who)?;
        if have < i64::from(share) {
            return Ok(Err(format!("{who} could not pay {share}: has {have}")));
        }
    }
    for (who, share) in shares {
        if !already.contains(who) {
            crate::wealth::charge_amount(engine, who, SpendOn::Birth, share, None, cause)?;
        }
    }
    Ok(Ok((first_pays, owed)))
}

// v3 Task 3 (R7)
/// A wish that lapsed after its parents paid (a failed or clamped blend)
/// gives the coins back from the treasury, so a lapse spends nothing.
/// v3 final fix wave (M2): the refunds ([`crate::wealth::refund_events`]:
/// what is still owed, at most what the treasury holds) and the lapse are
/// one write, so a crash cannot leave a refund without its lapse.
fn refund_and_lapse(
    engine: &mut Engine,
    a: &PersonaId,
    b: &PersonaId,
    wished: &Chosen,
    reason: String,
) -> Result<(), EngineError> {
    let mut events = crate::wealth::refund_events(engine, &[a, b], &wished.second)?;
    events.push(lapse_event(engine, a, b, wished, reason));
    engine.store.lock().append_all(events)?;
    Ok(())
}

// v2 Task 5
/// Whether today's chosen birth is the child of `a` and `b`.
fn pair_born(engine: &Engine, a: &PersonaId, b: &PersonaId) -> Result<bool, EngineError> {
    Ok(engine
        .store
        .lock()
        .child_wishes_settled(&engine.room_id, engine.day)?
        .iter()
        .any(|(x, y, birth)| *birth && ((x == a && y == b) || (x == b && y == a))))
}

// v2 Task 5 fix round 1 (ruling V-R13)
/// Whether `a` and `b` are kin: either's `persona.born.parents` names the
/// other (parent and child; a clone and its original too), or their two
/// parent lists share a persona (siblings, half-siblings included). The
/// day-1 cast has no parents, so it is kin to nobody but its children.
pub fn kin(engine: &Engine, a: &PersonaId, b: &PersonaId) -> Result<bool, EngineError> {
    let room = &engine.room_id;
    let parents = |p: &PersonaId| -> Result<Vec<PersonaId>, EngineError> {
        Ok(engine
            .store
            .lock()
            .persona_row(room, p)?
            .map(|r| r.parents)
            .unwrap_or_default())
    };
    let (pa, pb) = (parents(a)?, parents(b)?);
    Ok(pa.contains(b) || pb.contains(a) || pa.iter().any(|p| pb.contains(p)))
}

// Bond rule (Mustafa, 2026-11-06)
/// Why the bond between `a` and `b` has not grown, in plain words, or
/// `None` when it has. For each direction X → Y: X's `relationship`
/// memories about Y with warmth and respect both ≥ `bond_min` (a missing
/// number never counts) fall on at least `bond_days` different sim days up
/// to today, and X's latest one about Y, by event order, still has warmth
/// ≥ `bond_min`. Read from the memories projection, which replays from the
/// log, so live play, replay and resume agree.
pub fn bond(engine: &Engine, a: &PersonaId, b: &PersonaId) -> Result<Option<String>, EngineError> {
    let k = &engine.knobs.persona;
    let (need, min) = (k.bond_days, k.bond_min);
    let mut why = vec![];
    for (x, y) in [(a, b), (b, a)] {
        // Newest first.
        let views = engine
            .store
            .lock()
            .relationships_about(&engine.room_id, x, y)?;
        let days: std::collections::BTreeSet<u32> = views
            .iter()
            .filter(|m| m.day <= engine.day)
            .filter(|m| m.warmth.is_some_and(|w| w >= min) && m.respect.is_some_and(|r| r >= min))
            .map(|m| m.day)
            .collect();
        let got = u32::try_from(days.len()).unwrap_or(u32::MAX);
        if got < need {
            let unit = if need == 1 { "day" } else { "days" };
            why.push(format!(
                "{x} held {y} in warmth and respect of at least {min} on {got} of the {need} \
                 {unit} needed"
            ));
        }
        match views.first().map(|m| m.warmth) {
            Some(Some(w)) if w >= min => {}
            Some(Some(w)) => why.push(format!(
                "{x}'s latest view of {y} is no longer warm (warmth {w:.2}, at least {min} needed)"
            )),
            Some(None) => why.push(format!(
                "{x}'s latest view of {y} gives no warmth (at least {min} needed)"
            )),
            None => why.push(format!("{x} holds no relationship view of {y}")),
        }
    }
    Ok((!why.is_empty()).then(|| why.join("; ")))
}

// Bond rule (Mustafa, 2026-11-06)
/// Why `a` or `b` must still wait for another child, in plain words, or
/// `None`: a persona listed in the `parents` of a birth (any kind) on day
/// d can next be a parent on day d + `parent_cooldown_days`.
pub fn cooldown(
    engine: &Engine,
    a: &PersonaId,
    b: &PersonaId,
) -> Result<Option<String>, EngineError> {
    let wait = engine.knobs.persona.parent_cooldown_days;
    let mut why = vec![];
    for p in [a, b] {
        let last = engine.store.lock().last_parent_day(&engine.room_id, p)?;
        if let Some(d) = last {
            let next = d.saturating_add(wait);
            if engine.day < next {
                why.push(format!(
                    "{p} had a child on day {d} and can have another from day {next}"
                ));
            }
        }
    }
    Ok((!why.is_empty()).then(|| why.join("; ")))
}

// v2 Task 5
/// `child.wish_lapsed {a, b, reason}`, caused by the second wish.
fn lapse(
    engine: &mut Engine,
    a: &PersonaId,
    b: &PersonaId,
    wished: &Chosen,
    reason: String,
) -> Result<(), EngineError> {
    engine.append(lapse_event(engine, a, b, wished, reason))?;
    Ok(())
}

// v3 final fix wave (M2)
/// The `child.wish_lapsed` [`lapse`] appends, unappended.
fn lapse_event(
    engine: &Engine,
    a: &PersonaId,
    b: &PersonaId,
    wished: &Chosen,
    reason: String,
) -> room_core::event::NewEvent {
    let body = EventKind::ChildWishLapsed(ChildWishLapsed {
        a: a.clone(),
        b: b.clone(),
        reason,
    });
    engine
        .event_now(actor(), body)
        .caused_by(wished.second.clone())
}

fn clone(
    engine: &mut Engine,
    cause: Option<EventId>,
    index: u32,
) -> Result<Option<PersonaId>, EngineError> {
    let room = engine.room_id.clone();
    let done = engine.store.lock().cloned_from(&room)?;
    let pool: Vec<_> = engine
        .store
        .lock()
        .retired_personas(&room)?
        .into_iter()
        .filter(|r| !done.contains(&r.persona_id))
        .collect();
    if pool.is_empty() {
        return Ok(None);
    }
    let (day, n) = (engine.day.to_string(), index.to_string());
    let mut rng = Rng::for_draw(engine.rng_seed, &["birth-clone", &day, &n]);
    let orig = &pool[usize::try_from(rng.below(pool.len() as u64)).expect("index fits usize")];
    let row = engine.store.lock().persona_row(&room, &orig.persona_id)?;
    let version = engine
        .store
        .lock()
        .current_version(&room, &orig.persona_id)?;
    let (Some(row), Some(version)) = (row, version) else {
        return Err(EngineError::UnknownPersona(orig.persona_id.clone()));
    };
    let notes = top_distilled(engine, &orig.persona_id, usize::MAX)?;
    // v2 Task 2 (D44): a clone keeps its original's gene, whatever the rate.
    let model = match engine.router.pool() {
        Some(_) => engine.store.lock().persona_gene(&room, &orig.persona_id)?,
        None => None,
    };
    let model_origin = model.as_ref().map(|_| ModelOrigin::Cloned);
    // v2.2 Task 2 (G13): with a library, the original's genotype and
    // expressed set, exactly.
    let genes = crate::genotype::genes_of(engine, &orig.persona_id)?.map(|(g, _)| g);
    let id = PersonaId::new(engine.ids().next_id(prefix::PERSONA));
    let mut batch = BirthBatch::new(
        engine,
        cause,
        PersonaBorn {
            persona_id: id.clone(),
            name: format!("{} (clone)", row.name),
            birth_kind: BirthKind::Clone,
            parents: vec![orig.persona_id.clone()],
            generation: row.generation + 1,
            inherited_memory_ids: notes.iter().map(|m| m.memory_id.clone()).collect(),
            // v1 Task 4 (D5): a clone is a new birth, so it gets the
            // commons tool even when its original was born without it.
            tools_allowed: crate::society::born_tools(engine, with_commons(&row.tools_allowed)), // v3 Task 2
            model, // v2 Task 2
            model_origin,
            seeds: vec![],
            mix_fallback: None,
            origin: None,                                         // v2 Task 5
            genotype: genes.as_ref().map(|g| g.genotype.clone()), // v2.2 Task 2
            expressed: genes.map(|g| g.expressed),
            inherited: None, // v2.2 Task 3
            mutation: None,
        },
        version.philosophy,
        birth_provenance(
            orig.persona_id.to_string(),
            "clone",
            format!(
                "clone of {}: its last philosophy (v{})",
                orig.persona_id, version.version
            ),
            vec![orig.event_id.to_string()],
        ),
        Mutation::None,
        format!("birth: clone of {}", orig.persona_id),
    );
    batch.inherit(engine, &notes);
    batch.commit(engine)?;
    Ok(Some(id))
}

// v1 Task 4
/// `tools` with `note_commons` appended when it is missing (v2.1 Task 2:
/// then the room's tools).
fn with_commons(tools: &[String]) -> Vec<String> {
    let mut out = tools.to_vec();
    if !out.iter().any(|t| t == room_tools::tools::NOTE_COMMONS) {
        out.push(room_tools::tools::NOTE_COMMONS.to_owned());
    }
    // v2.1 Task 2 (O-R4): every new birth holds the room's tools too.
    room_tools::tools::with_room_tools(&out)
}

// v2 Task 2 (design v2 §5.2, D53): mixed newcomers.
async fn immigrant(
    engine: &mut Engine,
    cause: Option<EventId>,
    index: u32,
) -> Result<Option<PersonaId>, EngineError> {
    let library = engine.seed_library()?;
    let pool = engine
        .store
        .lock()
        .unseated_seeds(&engine.room_id, &library)?;
    if pool.is_empty() {
        return Ok(None);
    }
    let (day, n) = (engine.day.to_string(), index.to_string());
    let mut rng = Rng::for_draw(engine.rng_seed, &["birth-immigrant", &day, &n]);
    let i = usize::try_from(rng.below(pool.len() as u64)).expect("index fits usize");
    let a = pool[i].clone();
    // A fresh weighted draw (D44), whichever way the newcomer is made.
    let gene = engine
        .router
        .pool()
        .map(|p| immigrant_gene(p, engine.rng_seed, engine.day, index));
    if pool.len() < 2 {
        let why = format!("{MIX_FEW_SEEDS}: only {} remains", a.id);
        return single_seed(engine, cause, &a, gene, why).map(Some);
    }
    let mut rest = pool;
    rest.remove(i);
    let j = usize::try_from(rng.below(rest.len() as u64)).expect("index fits usize");
    let b = rest[j].clone();
    // v2.2 Task 3 (G12): with a library, the newcomer inherits from its two
    // seeds as from two parents and is composed from its expressed atoms;
    // the seeds are not its parents, so the call names neither.
    let inheritance = match engine.traits.clone() {
        Some(lib) => {
            // Only the seeds' alleles are inherited; the newborn is
            // expressed by strength in `inherit_genotypes` (G10).
            let ga = genotype::seed_genes(&lib, engine.rng_seed, a.id.as_str());
            let gb = genotype::seed_genes(&lib, engine.rng_seed, b.id.as_str());
            Some(inherit_genotypes(
                engine,
                index,
                &ga.genotype,
                &gb.genotype,
            )?)
        }
        None => None,
    };
    let (system, user, tool) = match &inheritance {
        Some(inh) => (
            compose_system(
                "A newcomer arrives in the room, made of lines that have never been in it \
                 together.",
            ),
            // Final review I2: never a prompt short of a line; the mix
            // fails as a failed blend would, to a single-seed newcomer.
            match compose_user(engine, inh) {
                Ok(lines) => lines,
                Err(why) => {
                    engine.check_walls()?;
                    let why = format!("{MIX_BLEND_FAILED}: {why}");
                    return single_seed(engine, cause, &a, gene, why).map(Some);
                }
            },
            COMPOSE,
        ),
        None => (
            "A newcomer arrives in the room, made from two philosophies that have never \
             been in it. Write it: one philosophy, first person, 150 to 300 words, that blends \
             both into something that is neither of them, and a short name for it. Call blend \
             once."
                .to_owned(),
            format!(
                "Philosophy A, {}:\n{}\n\nPhilosophy B, {}:\n{}\n\nBlend now.\n",
                clean(&a.name),
                clean(&a.philosophy).trim_end(),
                clean(&b.name),
                clean(&b.philosophy).trim_end(),
            ),
            BLEND,
        ),
    };
    // Fix round 1: a pause, halt or kill that already holds propagates
    // here, before any mix is tried; only a clamp raised by the blend
    // call itself falls back below.
    engine.check_walls()?;
    let why = match blend(engine, cause.clone(), index, system, user, tool).await {
        Ok(Structured::Accepted(acc)) => {
            return mixed(engine, cause, &a, &b, gene, acc, inheritance)
                .await
                .map(Some);
        }
        Ok(Structured::Failed { response }) => {
            format!("{MIX_BLEND_FAILED}: no valid blend call after one retry ({response})")
        }
        // A budget wall hit by this blend call (its clamp latched a budget
        // hold; the walls were clear just before): the birth still happens,
        // then the room pauses as it would have. Fix round 1: a halt (or
        // any other pause) is not a clamp and propagates untouched.
        Err(EngineError::Paused { reason })
            if engine.budget_hold().is_some() && !engine.is_halted() =>
        {
            let why = format!("{MIX_BLEND_CLAMPED}: {reason}");
            single_seed(engine, cause, &a, gene, why)?;
            return Err(EngineError::Paused { reason });
        }
        // The provider failed (recorded by the router); never a reason to
        // block the birth. Kill, halt and store errors still propagate.
        Err(EngineError::Router(_)) => format!("{MIX_BLEND_FAILED}: the provider call failed"),
        Err(e) => return Err(e),
    };
    single_seed(engine, cause, &a, gene, why).map(Some)
}

// v3 Task 10
/// The day-1 immigrant of a room founded by two: the immigrant path
/// (including the mixed newcomer), seeded as any refill birth, caused by
/// the room's `room.started`.
pub async fn immigrant_for_founding(
    engine: &mut Engine,
    cause: EventId,
) -> Result<Option<PersonaId>, EngineError> {
    let index = engine.store.lock().births_on(&engine.room_id, engine.day)?;
    immigrant(engine, Some(cause), index).await
}

// v3.1 Task 2
/// The newcomer a passed `invite_newcomer` brings: the immigrant path
/// (including the mixed newcomer), caused by the invite's `act.passed`.
/// `None` when no seed of the library is left unseated.
pub async fn immigrant_invited(
    engine: &mut Engine,
    cause: EventId,
) -> Result<Option<PersonaId>, EngineError> {
    let index = engine.store.lock().births_on(&engine.room_id, engine.day)?;
    immigrant(engine, Some(cause), index).await
}

/// The v1 immigrant: `seed` as-is, recorded with `seeds: [seed]` and why
/// it is not a mix.
fn single_seed(
    engine: &mut Engine,
    cause: Option<EventId>,
    seed: &Seed,
    gene: Option<ModelRef>,
    why: String,
) -> Result<PersonaId, EngineError> {
    let genes = genotype::founder(engine, seed.id.as_str())?; // v2.2 Task 3
    let mut batch = BirthBatch::new(
        engine,
        cause,
        PersonaBorn {
            persona_id: seed.id.clone(),
            name: seed.name.clone(),
            birth_kind: BirthKind::Immigrant,
            parents: vec![],
            generation: 0,
            inherited_memory_ids: Vec::<MemoryId>::new(),
            tools_allowed: crate::society::born_tools(
                engine,
                room_tools::tools::with_room_tools(&seed.tools_allowed),
            ), // v2.1 Task 2 (O-R4); v3 Task 2
            model_origin: gene.as_ref().map(|_| ModelOrigin::Immigrant),
            model: gene, // v2 Task 2
            seeds: vec![seed.id.clone()],
            mix_fallback: Some(why),
            origin: None, // v2 Task 5
            // v2.2 Task 3: with a library, the seed's own genes, as a
            // founder of it would carry (G11); nothing to inherit.
            genotype: genes.as_ref().map(|g| g.genotype.clone()),
            expressed: genes.map(|g| g.expressed),
            inherited: None,
            mutation: None,
        },
        seed.philosophy.clone(),
        birth_provenance(
            seed.id.to_string(),
            "immigrant",
            "immigrant from the seed library".into(),
            vec![seed_evidence(seed)],
        ),
        Mutation::None,
        "birth: immigrant from the seed library".into(),
    );
    seed_memories(engine, &mut batch, &[seed]);
    batch.commit(engine)?;
    Ok(seed.id.clone())
}

/// A mixed newcomer from seeds `a` and `b` and their accepted blend.
async fn mixed(
    engine: &mut Engine,
    cause: Option<EventId>,
    a: &Seed,
    b: &Seed,
    gene: Option<ModelRef>,
    acc: crate::mutation::Accepted<(String, String)>,
    inheritance: Option<Inheritance>, // v2.2 Task 3
) -> Result<PersonaId, EngineError> {
    let (name, text) = acc.value;
    let mut tools = a.tools_allowed.clone();
    for t in &b.tools_allowed {
        if !tools.contains(t) {
            tools.push(t.clone());
        }
    }
    let id = PersonaId::new(engine.ids().next_id(prefix::PERSONA));
    let mut batch = BirthBatch::new(
        engine,
        Some(cause.unwrap_or_else(|| acc.called.clone())),
        PersonaBorn {
            persona_id: id.clone(),
            name,
            birth_kind: BirthKind::Immigrant,
            parents: vec![],
            generation: 0,
            inherited_memory_ids: Vec::<MemoryId>::new(),
            // Both seeds' tools; a new birth always gets the commons.
            tools_allowed: crate::society::born_tools(engine, with_commons(&tools)), // v3 Task 2
            model_origin: gene.as_ref().map(|_| ModelOrigin::Immigrant),
            model: gene,
            seeds: vec![a.id.clone(), b.id.clone()],
            mix_fallback: None,
            origin: None, // v2 Task 5
            // v2.2 Task 3 (G12): inherited from its two seeds.
            genotype: inheritance.as_ref().map(|i| i.genes.genotype.clone()),
            expressed: inheritance.as_ref().map(|i| i.genes.expressed.clone()),
            inherited: inheritance.as_ref().map(|i| i.inherited.clone()),
            mutation: inheritance.and_then(|i| i.mutation),
        },
        text,
        birth_provenance(
            format!("{}+{}", a.id, b.id),
            MIX_VIA,
            format!(
                "mixed newcomer: a blend of library seeds {} and {}",
                a.id, b.id
            ),
            vec![seed_evidence(a), seed_evidence(b), acc.called.to_string()],
        ),
        Mutation::Blend,
        format!("birth: immigrant, a mix of seeds {} and {}", a.id, b.id),
    );
    seed_memories(engine, &mut batch, &[a, b]);
    let v1 = batch.commit(engine)?;
    // As a child: the mutation is a model call outside the transaction; a
    // crash before it is finished by evolution step 4a.
    mutation::random(engine, &id, Some(v1)).await?;
    Ok(id)
}

/// Each seed's seed memories, when `seed_memories = rich`.
fn seed_memories(engine: &Engine, batch: &mut BirthBatch, seeds: &[&Seed]) {
    if engine.knobs.social.seed_memories != SeedMemories::Rich {
        return;
    }
    for seed in seeds {
        for text in &seed.seed_memories {
            batch.memory(
                engine,
                MemoryKind::Episodic,
                text.clone(),
                SEED_MEMORY_IMPORTANCE,
                None,
                vec![],
            );
        }
    }
}
