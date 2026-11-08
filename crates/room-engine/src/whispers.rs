//! v2.1 Task 4 (design v2.1 A8, §2 walls; ruling O-R3): private whispers.
//!
//! A persona says something to exactly one other persona of the room.
//! **Nobody else in the room ever sees it.** Who does:
//! - the recipient, on its next turn, in a block of its own
//!   ([`crate::prompt::whisper_block`]), and as an episodic memory written
//!   for it when the whisper is sent: `memory.written` by `system/whispers`,
//!   caused by the `whisper.sent`, whose `links` name that event (the
//!   memory's marker: its source is a whisper). Retrieval can surface it
//!   later like any memory of the recipient's;
//! - the sender, in its own reflection that day ("you whispered to …");
//! - the operator: the transcripts, the web view, the exports, the daily
//!   report's count;
//! - the chronicler (O-R3), marked private.
//!
//! It never reaches another persona: whispers are not turns, so they are in
//! no transcript line, day summary, commons or other persona's memory; the
//! sender's tool result says it was sent, not what.
//!
//! [`send`] runs a `whisper` the gateway let through (the gateway checked
//! the form and records structure touching a wall as an escape attempt):
//! at most one whisper per persona per round (a second is clamped, nothing
//! recorded); `to` must be another living persona of the room (else a plain
//! refusal, nothing recorded, no escape).

use room_core::event::Actor;
use room_core::id::PersonaId;
use room_core::kinds::{EventKind, MemoryKind, ToolOutcome, WhisperSent};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::memory::{self, NewMemory};
use crate::prompt::{WhisperLine, cap, one_line};
use crate::votes::CallSite;

/// The actor of the recipient's whisper memory.
pub const WHISPERS_ACTOR: &str = "whispers";
/// The importance of the recipient's whisper memory.
pub const WHISPER_IMPORTANCE: u8 = 6;

fn message(text: String) -> Value {
    json!({ "message": text })
}

/// The recipient's memory of a whisper: `<Name> (id: <id>) whispered to
/// you: <text>`.
pub fn memory_text(from_name: &str, from: &PersonaId, text: &str) -> String {
    format!("{from_name} (id: {from}) whispered to you: {text}")
}

/// A deferred `whisper`: the `tool.result` outcome and value.
pub(crate) fn send(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    let to = args
        .get("to")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let text = args
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let sent = engine.store.lock().whispers_in_round(
        &engine.room_id,
        site.persona,
        engine.day,
        engine.round,
    )?;
    if sent >= 1 {
        return Ok((
            ToolOutcome::Clamped,
            message(
                "You can send one whisper a beat and have already sent this beat's, so this \
                 one was not sent. You can whisper again next beat, or say it in the room now."
                    .to_owned(),
            ),
        ));
    }
    if to == site.persona.as_str() {
        return Ok((
            ToolOutcome::Failed,
            message("You cannot whisper to yourself; nothing was sent.".to_owned()),
        ));
    }
    let target = PersonaId::new(to.clone());
    let living = engine.store.lock().living_personas(&engine.room_id)?;
    // v3 Task 8 (R9): a guest of today can be whispered to, and whispers.
    let guest_to = crate::envoys::guest_named(engine, &target)?;
    let recipient_name = match (living.iter().find(|p| p.persona_id == target), &guest_to) {
        (Some(p), _) => Some(p.name.clone()),
        (None, Some((_, name))) => Some(name.clone()),
        (None, None) => None,
    };
    let Some(recipient_name) = recipient_name else {
        let others: Vec<String> = living
            .iter()
            .filter(|p| p.persona_id != *site.persona)
            .map(|p| p.persona_id.to_string())
            .collect();
        return Ok((
            ToolOutcome::Failed,
            message(format!(
                "There is no one in the room with the id {}, so nothing was sent. You can \
                 whisper to: {}.",
                one_line(&cap(&to)),
                if others.is_empty() {
                    "no one".to_owned()
                } else {
                    others.join(", ")
                }
            )),
        ));
    };
    let sender_name = match crate::envoys::guest_named(engine, site.persona)? {
        Some((_, name)) => name, // v3 Task 8
        None => engine
            .store
            .lock()
            .living_persona(&engine.room_id, site.persona)?
            .map_or_else(|| site.persona.to_string(), |p| p.name),
    };
    let whispered = engine.append(
        engine
            .event_now(
                site.actor.clone(),
                EventKind::WhisperSent(WhisperSent {
                    from: site.persona.clone(),
                    to: target.clone(),
                    round: engine.round,
                    text: text.clone(),
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone()),
    )?;
    // v3 Task 8: a guest's memory of it is its self's: in its home log,
    // naming the sender as its home names it.
    let (owner, from) = match &guest_to {
        Some((seat, _)) => (
            seat.home_id.clone(),
            crate::society::qualified(&engine.room_id, site.persona),
        ),
        None => (target.clone(), site.persona.clone()),
    };
    let m = NewMemory {
        persona_id: owner,
        kind: MemoryKind::Episodic,
        text: memory_text(&sender_name, &from, &text),
        importance: WHISPER_IMPORTANCE,
        about: None,
        source_ids: vec![],
        evidence: vec![],
        links: vec![whispered.id.to_string()],
        respect: None,
        warmth: None,
    };
    let actor = Actor::system(WHISPERS_ACTOR);
    match &guest_to {
        Some((seat, _)) => {
            memory::write_home(engine, &seat.home, actor, Some(whispered.id.clone()), m)?;
        }
        None => {
            memory::write(engine, actor, Some(whispered.id.clone()), m)?;
        }
    }
    Ok((
        ToolOutcome::Ok,
        message(format!(
            "Whispered to {} ({target}). Only they see it; it reaches them in the next beat.",
            one_line(&cap(&recipient_name))
        )),
    ))
}

/// The whispers `persona` has not yet been shown, for its turn prompt.
/// v2.1 Task 7 (A13): those sent since its last beat began and before this
/// beat did ("next turn" is the next beat).
pub(crate) fn prompt_lines(
    engine: &Engine,
    persona: &PersonaId,
    snap: crate::turn::Snapshot,
) -> Result<Vec<WhisperLine>, EngineError> {
    Ok(engine
        .store
        .lock()
        .whispers_to_between(&engine.room_id, persona, snap.from, snap.before)?
        .into_iter()
        .map(|w| WhisperLine {
            from_name: w.from_name.unwrap_or_else(|| w.from.to_string()),
            from: w.from,
            text: w.text,
            memory_id: w.memory_id,
        })
        .collect())
}
