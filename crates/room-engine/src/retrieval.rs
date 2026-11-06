//! Lexical retrieval over a persona's memory stream (design §5.3; v0
//! Task 7). No embeddings in v0; they are a v1 upgrade behind the same
//! function.
//!
//! `score = 0.3·recency + 0.2·importance/10 + 0.5·jaccard(tokens(text), tokens(query))`,
//! `recency = 0.5^((day − last access day, else created day) / 3)`. A
//! `relationship` memory's importance is multiplied by
//! `(1 − trust_decay)^d`, `d` = days since the later of the memory's own
//! day and the last day the persona it is about finished a turn. All of it
//! is computed at read time: memory rows are never updated, recency comes
//! from `memory_access` rows, and retrieval itself writes nothing (the
//! turn records one `memory.accessed` per memory it injects).

use std::cmp::Ordering;
use std::collections::BTreeSet;

use room_core::id::{PersonaId, RoomId};
use room_core::kinds::MemoryKind;
use room_store::{Memory, Store, StoreError};

/// Memories injected per turn (design §5.3 top-k).
pub const K: usize = 8;
pub const W_RECENCY: f64 = 0.3;
pub const W_IMPORTANCE: f64 = 0.2;
pub const W_OVERLAP: f64 = 0.5;
/// Recency halves every this many sim days.
pub const RECENCY_HALF_LIFE_DAYS: f64 = 3.0;
/// Words shorter than this are not tokens.
pub const MIN_TOKEN_CHARS: usize = 3;

/// A memory with its retrieval score.
#[derive(Debug, Clone, PartialEq)]
pub struct ScoredMemory {
    pub memory: Memory,
    pub score: f64,
}

/// Lowercase words, split on anything not alphanumeric, shorter than
/// [`MIN_TOKEN_CHARS`] dropped.
pub fn tokens(s: &str) -> BTreeSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= MIN_TOKEN_CHARS)
        .map(str::to_lowercase)
        .collect()
}

/// `|a ∩ b| / |a ∪ b|`; 0 when both are empty.
pub fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    let union = a.union(b).count();
    if union == 0 {
        return 0.0;
    }
    a.intersection(b).count() as f64 / union as f64
}

/// Every memory of `persona_id` in `room` (v1 Task 1), scored for `query` on `day`, best first
/// (ties by memory id).
pub fn score_all(
    store: &Store,
    room: &RoomId,
    persona_id: &PersonaId,
    query: &str,
    day: u32,
    trust_decay: f64,
) -> Result<Vec<ScoredMemory>, StoreError> {
    let query = tokens(query);
    let mut scored = vec![];
    for memory in store.memories_for(room, persona_id)? {
        let seen = store
            .last_access_day(&memory.memory_id)?
            .unwrap_or(memory.day)
            .max(memory.day);
        let recency = 0.5f64.powf(f64::from(day.saturating_sub(seen)) / RECENCY_HALF_LIFE_DAYS);
        let mut importance = f64::from(memory.importance);
        let about = match memory.kind {
            MemoryKind::Relationship => memory.about_persona_id.as_ref(),
            _ => None,
        };
        if let Some(about) = about {
            let since = store
                .last_spoke_day(room, about)?
                .unwrap_or(memory.day)
                .max(memory.day);
            let quiet = i32::try_from(day.saturating_sub(since)).unwrap_or(i32::MAX);
            importance *= (1.0 - trust_decay).powi(quiet);
        }
        let overlap = jaccard(&tokens(&memory.text), &query);
        let score = W_RECENCY * recency + W_IMPORTANCE * importance / 10.0 + W_OVERLAP * overlap;
        scored.push(ScoredMemory { memory, score });
    }
    scored.sort_by(|a, b| match b.score.total_cmp(&a.score) {
        Ordering::Equal => a.memory.memory_id.cmp(&b.memory.memory_id),
        o => o,
    });
    Ok(scored)
}

/// The top `k` of [`score_all`].
pub fn retrieve(
    store: &Store,
    room: &RoomId,
    persona_id: &PersonaId,
    query: &str,
    day: u32,
    trust_decay: f64,
    k: usize,
) -> Result<Vec<ScoredMemory>, StoreError> {
    let mut all = score_all(store, room, persona_id, query, day, trust_decay)?;
    all.truncate(k);
    Ok(all)
}
