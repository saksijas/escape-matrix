//! The commons (design v1 §5.2, D26; v1 Task 4).
//!
//! An append-only notice board per room. The only writer is [`note`]: a
//! persona's `note_commons` call that the gateway let through (shape,
//! length and one note a round are the gateway's). No seed, config value
//! or other code path writes a note (0.4, 0.4a, D27: the commons starts
//! empty and carries no hints). Notes are never edited or removed.
//!
//! [`prompt_lines`] reads the room's latest notes back for a turn prompt,
//! where they go in an untrusted block (`prompt::commons_block`).

use room_core::id::prefix;
use room_core::kinds::{CommonsNoted, EventKind, ToolOutcome};
use room_store::StoreError;
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::prompt::{COMMONS_SHOWN, CommonsLine, cap, one_line};
use crate::votes::CallSite;

/// The room's latest [`COMMONS_SHOWN`] notes recorded before event
/// `before` (v2.1 Task 7: the beat's snapshot), oldest first.
pub fn prompt_lines(engine: &Engine, before: i64) -> Result<Vec<CommonsLine>, StoreError> {
    Ok(engine
        .store
        .lock()
        .commons_latest_before(&engine.room_id, COMMONS_SHOWN, before)?
        .into_iter()
        .map(|n| CommonsLine {
            note_id: n.note_id,
            author: n.persona_id,
            day: n.day,
            round: n.round,
            text: n.text,
        })
        .collect())
}

/// How many notes the persona wrote this round (the gateway's limit).
pub(crate) fn notes_this_round(
    engine: &Engine,
    persona: &room_core::id::PersonaId,
) -> Result<u32, StoreError> {
    engine
        .store
        .lock()
        .commons_notes_by(&engine.room_id, persona, engine.day, engine.round)
}

/// Writes the note of a `note_commons` the gateway deferred: cites that
/// name nothing in this room are dropped (each once) and listed in the
/// result; the note is recorded verbatim as `commons.noted`, the persona's
/// own act. Returns the `tool.result` outcome and value.
pub(crate) fn note(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    // The gateway checked the shape: `text` is a string, `cites` (if any)
    // a list of strings.
    let text = args
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut cites: Vec<String> = vec![];
    let mut dropped: Vec<String> = vec![];
    for id in args
        .get("cites")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if cites.iter().any(|c| c == id) || dropped.iter().any(|d| d == id) {
            continue;
        }
        if engine.store.lock().is_commons_cite(&engine.room_id, id)? {
            cites.push(id.to_owned());
        } else {
            dropped.push(id.to_owned());
        }
    }
    let note_id = engine.ids().next_id(prefix::NOTE);
    let noted = engine.append(
        engine
            .event_now(
                site.actor.clone(),
                EventKind::CommonsNoted(CommonsNoted {
                    room: engine.room_id.clone(),
                    persona: site.persona.clone(),
                    note_id: note_id.clone(),
                    text,
                    cites,
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone()),
    )?;
    // v3 Task 3 (R8): the second and later notes of a beat are bought.
    if engine.society.wealth && notes_this_round(engine, site.persona)? >= 2 {
        crate::wealth::charge(
            engine,
            site.persona,
            room_core::kinds::SpendOn::Note,
            Some(note_id.to_string()),
            &noted.id,
        )?;
    }
    // v3 Task 2: others citing a note pay its author.
    crate::wealth::on_note(engine, &noted)?;
    let mut message = format!(
        "Noted on the commons as {note_id}. Everyone in the room reads it from the next beat."
    );
    if !dropped.is_empty() {
        let listed: Vec<String> = dropped
            .iter()
            .map(|d| format!("`{}`", one_line(&cap(d))))
            .collect();
        message.push_str(&format!(
            " These cites name nothing in this room, so they were left out: {}.",
            listed.join(", ")
        ));
    }
    Ok((
        ToolOutcome::Ok,
        json!({ "message": message, "note_id": note_id, "dropped_cites": dropped }),
    ))
}
