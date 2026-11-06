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
use room_core::id::{EventId, PersonaId, TurnId};
use room_core::kinds::{EventKind, Mutation, PersonaVersioned};
// v2.1 Task 5
use room_core::event::{By, ByKind};
use room_core::kinds::ToolOutcome;
use serde_json::{Value, json};

use crate::votes::CallSite;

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
    append_version(engine, actor, caused_by, None, v)
}

// v2.1 Task 5: [`new_version`], also carrying the turn it was made in.
fn append_version(
    engine: &mut Engine,
    actor: Actor,
    caused_by: Option<EventId>,
    turn: Option<&TurnId>,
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
    if let Some(turn) = turn {
        event = event.turn(turn.clone()); // v2.1 Task 5
    }
    engine.append(event)?;
    engine
        .store
        .lock()
        .current_version(&engine.room_id, &v.persona_id)?
        .ok_or(EngineError::UnknownPersona(v.persona_id))
}

// v2.1 Task 5 (design v2.1 A9): one write path for a persona's own
// rewrite, at night (reflection) or during a turn.
/// `by.via` of a rewrite made during a turn (a night rewrite's is
/// [`crate::reflect::REWRITE_VIA`]). `Store::turn_rewrites_in_round`
/// matches this value.
pub const TURN_VIA: &str = "turn";

/// Appends a checked self-rewrite ([`crate::reflect::check_rewrite`]) as
/// the persona's next version: `by = {persona, <id>, via}`, `mutation =
/// self_rewrite`, caused by the tool call that carried it (and in `turn`,
/// when made during one).
pub(crate) fn self_rewrite(
    engine: &mut Engine,
    persona: &PersonaId,
    actor: &Actor,
    called: &EventId,
    turn: Option<&TurnId>,
    rewrite: crate::reflect::Rewrite,
    via: &str,
) -> Result<PersonaVersion, EngineError> {
    append_version(
        engine,
        actor.clone(),
        Some(called.clone()),
        turn,
        NewVersion {
            persona_id: persona.clone(),
            text: rewrite.text,
            provenance: Provenance {
                by: By {
                    kind: ByKind::Persona,
                    id: persona.to_string(),
                    via: via.to_owned(),
                },
                reason: rewrite.reason,
                evidence: rewrite.evidence,
            },
            mutation: Mutation::SelfRewrite,
        },
    )
}

/// A deferred turn `rewrite_philosophy`: the `tool.result` outcome and
/// value. At most one per persona per round (a second is clamped, nothing
/// written); checked exactly as a night rewrite (a refusal is `failed`,
/// with `rewrite_refused`, nothing written, and does not use up the
/// round); else the next version, `by.via = "turn"`, from the next turn on.
pub(crate) fn rewrite_in_turn(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    let done = engine.store.lock().turn_rewrites_in_round(
        &engine.room_id,
        site.persona,
        engine.day,
        engine.round,
    )?;
    if done >= 1 {
        return Ok((
            ToolOutcome::Clamped,
            json!({
                "message": "You can rewrite your philosophy once a round and have already done \
                            so this round, so it was not rewritten. You can rewrite it again \
                            next round."
            }),
        ));
    }
    let mut dropped_evidence = vec![];
    let checked = match args.as_object() {
        Some(r) => crate::reflect::check_rewrite(engine, site.persona, r, &mut dropped_evidence)?,
        None => Err("`rewrite_philosophy` must be an object".to_owned()),
    };
    let rewrite = match checked {
        Ok(r) => r,
        Err(why) => {
            return Ok((
                ToolOutcome::Failed,
                json!({
                    "message": format!(
                        "Your philosophy was not rewritten: {why}. It stays as it is."
                    ),
                    "rewrite_refused": why,
                }),
            ));
        }
    };
    let v = self_rewrite(
        engine,
        site.persona,
        site.actor,
        site.called,
        Some(site.turn_id),
        rewrite,
        TURN_VIA,
    )?;
    Ok((
        ToolOutcome::Ok,
        json!({
            "message": format!(
                "Your philosophy is now version {}; it stays that way. Your next turn speaks \
                 from it.",
                v.version
            ),
            "version": v.version,
            "dropped_evidence": dropped_evidence,
        }),
    ))
}
