//! Vitality: three numbers per living persona per day (design §5.4; v0
//! Task 10). Computed from the projections at the evolution tick, recorded
//! as `vitality.computed`, never edited.
//!
//! - `rewrite_delta`: `1 − similar::TextDiff::from_chars(start, end).ratio()`
//!   where `end` is the persona's last philosophy written today and `start`
//!   the text it held before today's first new version. 0 when it wrote no
//!   version today.
//! - `memory_novelty`: over today's new memories (every kind but
//!   `distilled`, which summarises old episodes), the mean of
//!   `1 − max jaccard(tokens)` against **all** the persona's memories from
//!   earlier days (seed memories, day 0, included). 1.0 when it has no
//!   earlier memory; 0.0 when it wrote nothing new today.
//! - `relational_shift`: the fraction of the other living personas whose
//!   latest `relationship` memory about this persona was written today and
//!   differs from their previous one (a first view counts as a change).
//!   v1 Task 6 (design v1 §5.7): it differs when its text, its `respect`
//!   or its `warmth` does (a number written or dropped is a change too).

use room_core::event::{Actor, Event};
use room_core::id::{PersonaId, RoomId};
use room_core::json::Finite;
use room_core::kinds::{EventKind, MemoryKind, VitalityComputed};
use room_store::Store;

use crate::engine::{Engine, EngineError};
use crate::retrieval::{jaccard, tokens};

/// The actor of `vitality.computed`, `stagnation.nominated` (v2 Task 4;
/// `stagnation.flagged` before v2) and `persona.retired`.
pub const EVOLUTION_ACTOR: &str = "evolution";

/// One persona's numbers for one day.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vitality {
    pub rewrite_delta: f64,
    pub memory_novelty: f64,
    pub relational_shift: f64,
}

/// `persona`'s vitality on `day`; `living` is the room's living personas
/// at the tick (the persona itself included).
pub fn compute(
    store: &Store,
    room: &RoomId,
    persona: &PersonaId,
    day: u32,
    living: &[PersonaId],
) -> Result<Vitality, EngineError> {
    Ok(Vitality {
        rewrite_delta: rewrite_delta(store, room, persona, day)?,
        memory_novelty: memory_novelty(store, room, persona, day)?,
        relational_shift: relational_shift(store, room, persona, day, living)?,
    })
}

/// Normalised edit distance between two texts, in `[0, 1]`.
pub fn text_delta(old: &str, new: &str) -> f64 {
    1.0 - f64::from(similar::TextDiff::from_chars(old, new).ratio())
}

fn rewrite_delta(
    store: &Store,
    room: &RoomId,
    persona: &PersonaId,
    day: u32,
) -> Result<f64, EngineError> {
    let versions = store.versions_by_day(room, persona)?;
    let Some(first_today) = versions.iter().position(|v| v.day == Some(day)) else {
        return Ok(0.0);
    };
    let Some(start) = first_today.checked_sub(1).map(|i| &versions[i]) else {
        return Ok(0.0);
    };
    let end = versions
        .iter()
        .rev()
        .find(|v| v.day == Some(day))
        .expect("a version of today exists");
    Ok(text_delta(&start.philosophy, &end.philosophy))
}

fn memory_novelty(
    store: &Store,
    room: &RoomId,
    persona: &PersonaId,
    day: u32,
) -> Result<f64, EngineError> {
    // v2.1 final fix I3: a whisper received is not the persona's own memory.
    let whispered = store.whisper_memory_ids(room, persona)?;
    let memories: Vec<_> = store
        .memories_for(room, persona)?
        .into_iter()
        .filter(|m| !whispered.contains(&m.memory_id))
        .collect();
    let earlier: Vec<_> = memories
        .iter()
        .filter(|m| m.day < day)
        .map(|m| tokens(&m.text))
        .collect();
    if earlier.is_empty() {
        return Ok(1.0);
    }
    let today: Vec<_> = memories
        .iter()
        .filter(|m| m.day == day && m.kind != MemoryKind::Distilled)
        .collect();
    if today.is_empty() {
        return Ok(0.0);
    }
    let sum: f64 = today
        .iter()
        .map(|m| {
            let t = tokens(&m.text);
            let best = earlier.iter().map(|e| jaccard(&t, e)).fold(0.0, f64::max);
            1.0 - best
        })
        .sum();
    Ok(sum / today.len() as f64)
}

fn relational_shift(
    store: &Store,
    room: &RoomId,
    persona: &PersonaId,
    day: u32,
    living: &[PersonaId],
) -> Result<f64, EngineError> {
    let others: Vec<&PersonaId> = living.iter().filter(|p| *p != persona).collect();
    if others.is_empty() {
        return Ok(0.0);
    }
    let mut changed = 0usize;
    for other in &others {
        // Newest first.
        let views = store.relationships_about(room, other, persona)?;
        let Some(today) = views.iter().find(|m| m.day == day) else {
            continue;
        };
        let before = views.iter().find(|m| m.day < day);
        // v1 Task 6: a change in either number counts as well as the text.
        if before.is_none_or(|b| {
            b.text != today.text || b.respect != today.respect || b.warmth != today.warmth
        }) {
            changed += 1;
        }
    }
    Ok(changed as f64 / others.len() as f64)
}

fn finite(x: f64) -> Finite {
    Finite::new(x).unwrap_or_else(|_| Finite::new(0.0).expect("0 is finite"))
}

/// Appends `vitality.computed` for `persona` on the engine's day.
pub fn record(
    engine: &mut Engine,
    persona: &PersonaId,
    v: &Vitality,
) -> Result<Event, EngineError> {
    let body = EventKind::VitalityComputed(VitalityComputed {
        persona_id: persona.clone(),
        rewrite_delta: finite(v.rewrite_delta),
        memory_novelty: finite(v.memory_novelty),
        relational_shift: finite(v.relational_shift),
    });
    engine.append(engine.event_now(Actor::system(EVOLUTION_ACTOR), body))
}
