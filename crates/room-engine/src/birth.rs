//! Births keep the population (design §5.4; v0 Task 10).
//!
//! [`one`] draws the birth kind from the current `birth` rule with
//! `Rng::for_draw(rng_seed, ["birth", day, n])` (`n` = births already
//! recorded that day, so a resumed tick draws the same), tries that kind
//! first and then the others in the order child → clone → immigrant:
//!
//! - **child**: parents are the two living non-chair personas with the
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
//!   rich`.
//!
//! `persona.born` is caused by the `persona.retired` it replaces (the
//! idempotence key: a retirement with a birth caused by it is replaced).

use room_core::config::SeedMemories;
use room_core::event::{Actor, By, ByKind, Provenance};
use room_core::id::{EventId, MemoryId, PersonaId, prefix};
use room_core::kinds::{
    BirthKind, EventKind, MemoryKind, Mutation, PersonaBorn, PersonaSeated, PersonaVersioned,
    ReflectionFailed,
};
use room_llm::{CallContext, CallKind, ChatRequest, Message, Role};
use room_store::{LivingPersona, Memory};
use room_tools::tools::BLEND;
use serde::Deserialize;
use serde_json::Value;

use crate::chair::ChairRule;
use crate::engine::{Engine, EngineError, SEED_MEMORY_IMPORTANCE};
use crate::memory::{self, NewMemory};
use crate::mutation::{self, STRUCTURED_MAX_TOKENS, Structured, forced_call, text_fields};
use crate::personas::{STANDARD_TOOLS, seed_evidence};
use crate::prompt::{clean, one_line};
use crate::rng::Rng;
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
    let index = engine.store.births_on(&engine.room_id, engine.day)?;
    let rule: BirthRule = rules::get(&engine.store, &engine.room_id, "birth")?;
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
            _ => immigrant(engine, cause.clone(), index)?,
        };
        if let Some(id) = born {
            return Ok(Some((id, kind)));
        }
    }
    Ok(None)
}

/// The two parent candidates, best first.
fn parents(engine: &Engine) -> Result<Vec<LivingPersona>, EngineError> {
    let chair: ChairRule = rules::get(&engine.store, &engine.room_id, "chair")?;
    let window: u32 = rules::get(&engine.store, &engine.room_id, "stagnation_days")?;
    let to = engine.day;
    let from = (to + 1).saturating_sub(window.max(1));
    let mut ranked: Vec<(f64, usize, LivingPersona)> = vec![];
    for (i, p) in engine
        .store
        .living_personas(&engine.room_id)?
        .into_iter()
        .enumerate()
    {
        if p.persona_id.as_str() == chair.moderator_id {
            continue;
        }
        let rows = engine
            .store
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

/// `persona`'s best distilled notes: by importance, then newest.
fn top_distilled(
    engine: &Engine,
    persona: &PersonaId,
    n: usize,
) -> Result<Vec<Memory>, EngineError> {
    let mut notes: Vec<(usize, Memory)> = engine
        .store
        .memories_for(persona)?
        .into_iter()
        .filter(|m| m.kind == MemoryKind::Distilled)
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

/// `persona.born` → v1 → `persona.seated`; returns the v1 event id and the
/// birth event id.
fn record_birth(
    engine: &mut Engine,
    cause: Option<EventId>,
    born: PersonaBorn,
    philosophy: String,
    provenance: Provenance,
    mutation: Mutation,
    seat_reason: String,
) -> Result<(EventId, EventId), EngineError> {
    let id = born.persona_id.clone();
    let mut e = engine.event_now(actor(), EventKind::PersonaBorn(born));
    if let Some(c) = cause {
        e = e.caused_by(c);
    }
    let born = engine.append(e)?;
    let v1 = engine.append(
        engine
            .event_now(
                actor(),
                EventKind::PersonaVersioned(PersonaVersioned {
                    persona_id: id.clone(),
                    version: 1,
                    philosophy,
                    provenance,
                    mutation,
                    prev_version: None,
                    diff: String::new(),
                }),
            )
            .caused_by(born.id.clone()),
    )?;
    engine.append(
        engine
            .event_now(
                Actor::system("chair"),
                EventKind::PersonaSeated(PersonaSeated {
                    persona_id: id,
                    version: 1,
                    reason: seat_reason,
                }),
            )
            .caused_by(v1.id.clone()),
    )?;
    Ok((v1.id, born.id))
}

/// Copies `notes` into `persona`'s stream as new distilled memories that
/// link their originals.
fn inherit(
    engine: &mut Engine,
    persona: &PersonaId,
    born: &EventId,
    notes: &[Memory],
) -> Result<(), EngineError> {
    for m in notes {
        memory::write(
            engine,
            actor(),
            Some(born.clone()),
            NewMemory {
                persona_id: persona.clone(),
                kind: MemoryKind::Distilled,
                text: m.text.clone(),
                importance: m.importance,
                about: None,
                source_ids: vec![],
                evidence: vec![],
                links: vec![m.memory_id.to_string()],
            },
        )?;
    }
    Ok(())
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
    engine.check_walls()?;
    let system = "A new persona is born in the room from two parents. Write it: one \
         philosophy, first person, 150 to 300 words, that blends both parents' beliefs into \
         something that is neither of them, and a short name for it. Call blend once."
        .to_owned();
    let user = format!(
        "Parent A, {} (id: {}):\n{}\n\nParent B, {} (id: {}):\n{}\n\nBlend now.\n",
        clean(&a.name),
        clean(a.persona_id.as_str()),
        clean(&a.philosophy).trim_end(),
        clean(&b.name),
        clean(b.persona_id.as_str()),
        clean(&b.philosophy).trim_end(),
    );
    let ctx = CallContext {
        actor: actor(),
        session_id: Some(engine.session_id()),
        group_id: None,
        turn_id: None,
        caused_by: cause.clone(),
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
        tools: schemas(&[BLEND.to_owned()]),
        max_tokens: STRUCTURED_MAX_TOKENS,
        temperature: None,
        // Ruling D12: the model must call blend.
        tool_choice: Some(BLEND.to_owned()),
    };
    let check = |args: &Value| {
        let f = text_fields(args, &["name", "text"])?;
        let name = one_line(f[0].trim());
        if name.chars().count() > MAX_NAME_CHARS {
            return Err(format!("`name` is longer than {MAX_NAME_CHARS} characters"));
        }
        Ok((name, f[1].clone()))
    };
    let accepted = match forced_call(engine, ctx, req, BLEND, &actor(), check).await? {
        Structured::Accepted(acc) => acc,
        Structured::Failed { response, .. } => {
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
            return Ok(None);
        }
    };
    let (name, text) = accepted.value;
    let room = engine.room_id.clone();
    let gen_of = |p: &PersonaId| -> Result<u32, EngineError> {
        Ok(engine
            .store
            .persona_row(&room, p)?
            .map_or(0, |r| r.generation))
    };
    let generation = gen_of(&a.persona_id)?.max(gen_of(&b.persona_id)?) + 1;
    let mut notes = top_distilled(engine, &a.persona_id, INHERIT_PER_PARENT)?;
    notes.extend(top_distilled(engine, &b.persona_id, INHERIT_PER_PARENT)?);
    let id = PersonaId::new(engine.store.ids().next_id(prefix::PERSONA));
    let pair = format!("{}+{}", a.persona_id, b.persona_id);
    let (v1, born) = record_birth(
        engine,
        Some(cause.unwrap_or_else(|| accepted.called.clone())),
        PersonaBorn {
            persona_id: id.clone(),
            name,
            birth_kind: BirthKind::Child,
            parents: vec![a.persona_id.clone(), b.persona_id.clone()],
            generation,
            inherited_memory_ids: notes.iter().map(|m| m.memory_id.clone()).collect(),
            tools_allowed: STANDARD_TOOLS.iter().map(|t| (*t).to_owned()).collect(),
        },
        text,
        birth_provenance(
            pair,
            "blend",
            format!("blend of {} and {}", a.persona_id, b.persona_id),
            vec![accepted.called.to_string()],
        ),
        Mutation::Blend,
        format!("birth: child of {} and {}", a.persona_id, b.persona_id),
    )?;
    inherit(engine, &id, &born, &notes)?;
    let stub = format!(
        "I am the child of {} ({}) and {} ({}).",
        one_line(&a.name),
        a.persona_id,
        one_line(&b.name),
        b.persona_id
    );
    for parent in [&a.persona_id, &b.persona_id] {
        memory::write(
            engine,
            actor(),
            Some(born.clone()),
            NewMemory {
                persona_id: id.clone(),
                kind: MemoryKind::Relationship,
                text: stub.clone(),
                importance: STUB_IMPORTANCE,
                about: Some(parent.clone()),
                source_ids: vec![],
                evidence: vec![],
                links: vec![],
            },
        )?;
    }
    mutation::random(engine, &id, Some(v1)).await?;
    Ok(Some(id))
}

fn clone(
    engine: &mut Engine,
    cause: Option<EventId>,
    index: u32,
) -> Result<Option<PersonaId>, EngineError> {
    let room = engine.room_id.clone();
    let done = engine.store.cloned_from(&room)?;
    let pool: Vec<_> = engine
        .store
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
    let (Some(row), Some(version)) = (
        engine.store.persona_row(&room, &orig.persona_id)?,
        engine.store.current_version(&orig.persona_id)?,
    ) else {
        return Err(EngineError::UnknownPersona(orig.persona_id.clone()));
    };
    let notes = top_distilled(engine, &orig.persona_id, usize::MAX)?;
    let id = PersonaId::new(engine.store.ids().next_id(prefix::PERSONA));
    let (_, born) = record_birth(
        engine,
        cause,
        PersonaBorn {
            persona_id: id.clone(),
            name: format!("{} (clone)", row.name),
            birth_kind: BirthKind::Clone,
            parents: vec![orig.persona_id.clone()],
            generation: row.generation + 1,
            inherited_memory_ids: notes.iter().map(|m| m.memory_id.clone()).collect(),
            tools_allowed: row.tools_allowed.clone(),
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
    )?;
    inherit(engine, &id, &born, &notes)?;
    Ok(Some(id))
}

fn immigrant(
    engine: &mut Engine,
    cause: Option<EventId>,
    index: u32,
) -> Result<Option<PersonaId>, EngineError> {
    let library = engine.seed_library()?;
    let pool = engine.store.unseated_seeds(&engine.room_id, &library)?;
    if pool.is_empty() {
        return Ok(None);
    }
    let (day, n) = (engine.day.to_string(), index.to_string());
    let mut rng = Rng::for_draw(engine.rng_seed, &["birth-immigrant", &day, &n]);
    let seed =
        pool[usize::try_from(rng.below(pool.len() as u64)).expect("index fits usize")].clone();
    let (_, born) = record_birth(
        engine,
        cause,
        PersonaBorn {
            persona_id: seed.id.clone(),
            name: seed.name.clone(),
            birth_kind: BirthKind::Immigrant,
            parents: vec![],
            generation: 0,
            inherited_memory_ids: Vec::<MemoryId>::new(),
            tools_allowed: seed.tools_allowed.clone(),
        },
        seed.philosophy.clone(),
        birth_provenance(
            seed.id.to_string(),
            "immigrant",
            "immigrant from the seed library".into(),
            vec![seed_evidence(&seed)],
        ),
        Mutation::None,
        "birth: immigrant from the seed library".into(),
    )?;
    if engine.knobs.social.seed_memories == SeedMemories::Rich {
        for text in &seed.seed_memories {
            memory::write(
                engine,
                actor(),
                Some(born.clone()),
                NewMemory {
                    persona_id: seed.id.clone(),
                    kind: MemoryKind::Episodic,
                    text: text.clone(),
                    importance: SEED_MEMORY_IMPORTANCE,
                    about: None,
                    source_ids: vec![],
                    evidence: vec![],
                    links: vec![],
                },
            )?;
        }
    }
    Ok(Some(seed.id))
}
