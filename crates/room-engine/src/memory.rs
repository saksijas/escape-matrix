//! Writing to a persona's memory stream (design §5.3; v0 Task 7).
//!
//! A memory is one `memory.written` event (projected to `memories`); it is
//! never updated or deleted. Its `day` is the engine's current day.

use room_core::event::Actor;
use room_core::id::{EventId, MemoryId, PersonaId, prefix};
use room_core::kinds::{EventKind, MemoryKind, MemoryWritten};

pub use room_store::Memory;

use crate::engine::{Engine, EngineError};

/// Importance bounds (design §5.3).
pub const IMPORTANCE_MIN: u8 = 1;
pub const IMPORTANCE_MAX: u8 = 10;

/// What a new memory says; the id and day are the engine's.
#[derive(Debug, Clone, PartialEq)]
pub struct NewMemory {
    pub persona_id: PersonaId,
    pub kind: MemoryKind,
    pub text: String,
    pub importance: u8,
    /// The other persona a `relationship` memory is about.
    pub about: Option<PersonaId>,
    /// The episodes a `distilled` memory summarises.
    pub source_ids: Vec<MemoryId>,
    /// Memory or event ids behind it (already checked by the caller).
    pub evidence: Vec<String>,
    // v0 Task 10
    /// Ids this memory was copied from (an inherited note links its
    /// original); empty for everything else.
    pub links: Vec<String>,
}

/// Appends `memory.written` (by `actor`, caused by `caused_by`, on the
/// engine's day and round) and returns the memory as stored. Refuses
/// ([`EngineError::Memory`], nothing written) empty text or an importance
/// outside 1–10.
pub fn write(
    engine: &mut Engine,
    actor: Actor,
    caused_by: Option<EventId>,
    m: NewMemory,
) -> Result<Memory, EngineError> {
    if m.text.trim().is_empty() {
        return Err(EngineError::Memory("a memory needs text".into()));
    }
    if !(IMPORTANCE_MIN..=IMPORTANCE_MAX).contains(&m.importance) {
        return Err(EngineError::Memory(format!(
            "importance {} is outside {IMPORTANCE_MIN}–{IMPORTANCE_MAX}",
            m.importance
        )));
    }
    let memory = Memory {
        memory_id: MemoryId::new(engine.store.ids().next_id(prefix::MEMORY)),
        persona_id: m.persona_id,
        kind: m.kind,
        text: m.text,
        importance: m.importance,
        day: engine.day,
        links: m.links,
        source_ids: m.source_ids,
        evidence: m.evidence,
        about_persona_id: m.about,
    };
    let body = EventKind::MemoryWritten(MemoryWritten {
        memory_id: memory.memory_id.clone(),
        persona_id: memory.persona_id.clone(),
        kind: memory.kind,
        text: memory.text.clone(),
        importance: memory.importance,
        day: memory.day,
        links: memory.links.clone(),
        source_ids: memory.source_ids.clone(),
        evidence: memory.evidence.clone(),
        about_persona_id: memory.about_persona_id.clone(),
    });
    let mut event = engine.event_now(actor, body);
    if let Some(cause) = caused_by {
        event = event.caused_by(cause);
    }
    engine.append(event)?;
    Ok(memory)
}
