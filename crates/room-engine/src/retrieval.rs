//! Retrieval over a persona's memory stream (design §5.3; v0 Task 7; v1
//! Task 5: meaning-based relevance, design v1 §5.3, D28).
//!
//! `score = 0.3·recency + 0.2·importance/10 + 0.5·relevance`, where
//! `relevance` ([`relevance`]) is the cosine of the query's and the
//! memory's embeddings (same model, same length), clamped to 0..1, when
//! both exist, and otherwise v0's `jaccard(tokens(text), tokens(query))`,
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
// v1 Task 5
use room_core::json::Embedding;
use room_store::CommonsNote;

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
/// (ties by memory id). v0: word overlap only.
pub fn score_all(
    store: &Store,
    room: &RoomId,
    persona_id: &PersonaId,
    query: &str,
    day: u32,
    trust_decay: f64,
) -> Result<Vec<ScoredMemory>, StoreError> {
    score_memories(
        store,
        room,
        persona_id,
        &Query {
            text: query,
            vector: None,
        },
        day,
        trust_decay,
    )
}

// v1 Task 5
/// A retrieval query: its text (for word overlap) and, when embedding is
/// on and the call succeeded, its vector.
#[derive(Debug, Clone, Copy)]
pub struct Query<'a> {
    pub text: &'a str,
    pub vector: Option<&'a Embedding>,
}

// v1 Task 5
/// The cosine of `a` and `b`; `None` when the lengths differ or either
/// has no length (not comparable).
pub fn cosine(a: &[f32], b: &[f32]) -> Option<f64> {
    if a.len() != b.len() {
        return None;
    }
    let (mut dot, mut na, mut nb) = (0.0f64, 0.0f64, 0.0f64);
    for (x, y) in a.iter().zip(b) {
        let (x, y) = (f64::from(*x), f64::from(*y));
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 {
        return None;
    }
    let c = dot / (na.sqrt() * nb.sqrt());
    c.is_finite().then_some(c)
}

// v1 Task 5 (design v1 §5.3, D28)
/// How relevant a memory (or note) is to the query, in 0..1: the cosine
/// of their vectors clamped to 0..1 when both exist, come from the same
/// model and have the same length; otherwise v0's word-overlap Jaccard of
/// the texts (an upgraded v0 memory, one whose embed failed or was
/// clamped, or no query vector). Clamping (not `(1 + cos)/2`) keeps an
/// unrelated vector at about 0, where Jaccard puts an unrelated text, so
/// embedded and lexical candidates rank on one scale.
pub fn relevance(
    query_vec: Option<&Embedding>,
    mem_vec: Option<&Embedding>,
    query_text: &str,
    mem_text: &str,
) -> f64 {
    if let (Some(q), Some(m)) = (query_vec, mem_vec) {
        if q.model() == m.model() {
            if let Some(c) = cosine(q.vector(), m.vector()) {
                return c.clamp(0.0, 1.0);
            }
        }
    }
    jaccard(&tokens(query_text), &tokens(mem_text))
}

/// `recency = 0.5^((day − seen) / half-life)`.
fn recency(day: u32, seen: u32) -> f64 {
    0.5f64.powf(f64::from(day.saturating_sub(seen)) / RECENCY_HALF_LIFE_DAYS)
}

// v1 Task 5
/// Every memory of `persona_id` in `room`, scored for `query` on `day`,
/// best first (ties by memory id). With a query vector, each memory's
/// vector of the same model (if any) is read; nothing is written. v1 Task
/// 7: quarantined notes are left out.
pub fn score_memories(
    store: &Store,
    room: &RoomId,
    persona_id: &PersonaId,
    query: &Query<'_>,
    day: u32,
    trust_decay: f64,
) -> Result<Vec<ScoredMemory>, StoreError> {
    let vectors = match query.vector {
        Some(q) => store.memory_vectors(room, persona_id, q.model())?,
        None => Default::default(),
    };
    // v1 Task 7 (D29): a quarantined note is never recalled.
    let quarantined = store.quarantined(room)?;
    let mut scored = vec![];
    for memory in store.memories_for(room, persona_id)? {
        if quarantined.contains(&memory.memory_id) {
            continue;
        }
        let seen = store
            .last_access_day(&memory.memory_id)?
            .unwrap_or(memory.day)
            .max(memory.day);
        let recency = recency(day, seen);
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
        let overlap = relevance(
            query.vector,
            vectors.get(&memory.memory_id),
            query.text,
            &memory.text,
        );
        let score = W_RECENCY * recency + W_IMPORTANCE * importance / 10.0 + W_OVERLAP * overlap;
        scored.push(ScoredMemory { memory, score });
    }
    scored.sort_by(|a, b| match b.score.total_cmp(&a.score) {
        Ordering::Equal => a.memory.memory_id.cmp(&b.memory.memory_id),
        o => o,
    });
    Ok(scored)
}

// v1 Task 5 (R13)
/// The fixed importance a commons note scores with (mid-scale: a note
/// carries no importance of its own).
pub const NOTE_IMPORTANCE: f64 = 5.0;

// v1 Task 5 (R13)
/// A commons note with its retrieval score.
#[derive(Debug, Clone, PartialEq)]
pub struct ScoredNote {
    pub note: CommonsNote,
    pub score: f64,
}

// v1 Task 5 (R13; design v1 §5.2)
/// The commons notes of `room` (minus `exclude`, e.g. those the turn
/// already shows), scored like memories: the same weights and
/// [`relevance`], recency from the note's own day (a note has no access
/// rows: recalling it never refreshes it, and it is nobody's memory), and
/// importance [`NOTE_IMPORTANCE`]. Best first, ties by note id. v2.1 Task
/// 7 fix round 1: only notes recorded before event `before` (the beat's
/// snapshot).
pub fn score_notes(
    store: &Store,
    room: &RoomId,
    query: &Query<'_>,
    day: u32,
    exclude: &[String],
    before: i64,
) -> Result<Vec<ScoredNote>, StoreError> {
    let vectors = match query.vector {
        Some(q) => store.note_vectors(room, q.model())?,
        None => Default::default(),
    };
    let mut scored: Vec<ScoredNote> = store
        .commons_before(room, before)?
        .into_iter()
        .filter(|n| !exclude.contains(&n.note_id))
        .map(|note| {
            let overlap = relevance(
                query.vector,
                vectors.get(&note.note_id),
                query.text,
                &note.text,
            );
            let score = W_RECENCY * recency(day, note.day)
                + W_IMPORTANCE * NOTE_IMPORTANCE / 10.0
                + W_OVERLAP * overlap;
            ScoredNote { note, score }
        })
        .collect();
    scored.sort_by(|a, b| match b.score.total_cmp(&a.score) {
        Ordering::Equal => a.note.note_id.cmp(&b.note.note_id),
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
