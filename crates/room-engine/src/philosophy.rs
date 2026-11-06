//! A persona's philosophy, versioned (design §5.1; v0 Task 8).
//!
//! The self is the current `persona_versions` row. A change is a new
//! version: [`new_version`] reads the current one and appends
//! `persona.versioned { version: cur + 1, prev_version: cur }` with the
//! full new text and a unified diff of the text (the projection writes the
//! `persona_versions` row and the `persona_changes` diff row). The schema's
//! trigger refuses anything but `cur + 1`.
//!
//! There is no way back: nothing here, or anywhere else, writes an older
//! text as current. A persona that wants an old text again writes it as a
//! new version, with its own reason and evidence.

use room_core::event::{Actor, Provenance};
use room_core::id::{EventId, PersonaId};
use room_core::kinds::{EventKind, Mutation, PersonaVersioned};

pub use room_store::PersonaVersion;

use crate::engine::{Engine, EngineError};

/// What a new version says; the number and diff are computed here.
#[derive(Debug, Clone, PartialEq)]
pub struct NewVersion {
    pub persona_id: PersonaId,
    /// The whole new philosophy text.
    pub text: String,
    /// `by`, `reason`, `evidence` (memory or event ids).
    pub provenance: Provenance,
    pub mutation: Mutation,
}

/// The `persona_changes` diff between two versions' texts: a unified diff
/// with headers `v<from>` / `v<to>`.
pub fn diff(old: &str, new: &str, from: u32, to: u32) -> String {
    similar::TextDiff::from_lines(old, new)
        .unified_diff()
        .header(&format!("v{from}"), &format!("v{to}"))
        .to_string()
}

/// The persona's current version, or `None` if it has none.
pub fn current_version(
    engine: &Engine,
    persona: &PersonaId,
) -> Result<Option<PersonaVersion>, EngineError> {
    Ok(engine
        .store
        .lock()
        .current_version(&engine.room_id, persona)?)
}

/// Appends the persona's next version (by `actor`, caused by `caused_by`,
/// on the engine's day and round) and returns it as stored.
///
/// Refuses, writing nothing: a persona that is not living in this room
/// ([`EngineError::UnknownPersona`]); a `self_rewrite` without evidence
/// ([`EngineError::NoEvidence`]); a blank text, or one identical to the
/// current text ([`EngineError::Philosophy`]).
pub fn new_version(
    engine: &mut Engine,
    actor: Actor,
    caused_by: Option<EventId>,
    v: NewVersion,
) -> Result<PersonaVersion, EngineError> {
    if engine
        .store
        .lock()
        .living_persona(&engine.room_id, &v.persona_id)?
        .is_none()
    {
        return Err(EngineError::UnknownPersona(v.persona_id));
    }
    let Some(current) = engine
        .store
        .lock()
        .current_version(&engine.room_id, &v.persona_id)?
    else {
        return Err(EngineError::UnknownPersona(v.persona_id));
    };
    if v.mutation == Mutation::SelfRewrite && v.provenance.evidence.is_empty() {
        return Err(EngineError::NoEvidence);
    }
    if v.text.trim().is_empty() {
        return Err(EngineError::Philosophy("a philosophy needs text".into()));
    }
    if v.text == current.philosophy {
        return Err(EngineError::Philosophy(
            "the new text is the current philosophy; nothing would change".into(),
        ));
    }
    let to = current.version + 1;
    let body = EventKind::PersonaVersioned(PersonaVersioned {
        persona_id: v.persona_id.clone(),
        version: to,
        diff: diff(&current.philosophy, &v.text, current.version, to),
        philosophy: v.text,
        provenance: v.provenance,
        mutation: v.mutation,
        prev_version: Some(current.version),
    });
    let mut event = engine.event_now(actor, body);
    if let Some(cause) = caused_by {
        event = event.caused_by(cause);
    }
    engine.append(event)?;
    engine
        .store
        .lock()
        .current_version(&engine.room_id, &v.persona_id)?
        .ok_or(EngineError::UnknownPersona(v.persona_id))
}
