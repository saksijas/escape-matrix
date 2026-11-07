//! Reply reaches requester; operator broadcast (2026-11-07).
//!
//! Mustafa's words to a persona (a `room reply` to its request, or a
//! `room say` to the room) are its `from_human` memory, written with the
//! `human.replied` / `operator.said` that caused it. A memory alone can be
//! ranked out by retrieval (live, a reply mid-day had no embedding yet and
//! was never recalled), so each is also shown in the persona's next called
//! turn, once, in a block of its own outside the memory block, neutralised
//! and named as Mustafa's own words.
//!
//! Shown is derived from the log: the turn writes `human.shown { persona_id,
//! memory_id }` (actor `system/human`, caused by the human event) once the
//! model call carrying it returned. A memory with no `human.shown` is still
//! to show, so a resume, a replay and a reply recorded before this fix all
//! agree. A retired persona takes no turn, so its words reach no one and
//! nothing is recorded. The memory stays, for later recall.

use room_core::event::Actor;
use room_core::id::{PersonaId, TurnId};
use room_core::kinds::{EventKind, HumanShown};

use crate::engine::{Engine, EngineError};
use crate::prompt::{HumanWordsLine, cap, one_line};

/// The actor of `human.shown`.
pub const DELIVERY_ACTOR: &str = "human";

/// How a reply is introduced: `A reply came from outside to your request
/// "<subject>": <text>`.
pub fn reply_line(subject: &str, text: &str) -> String {
    format!("A reply came from outside to your request \"{subject}\": {text}")
}

/// How a `room say` is introduced.
pub fn said_line(text: &str) -> String {
    format!("A message came from outside the room: {text}")
}

/// The request's subject, else the first line of its body, else its id;
/// on one line, capped, without double quotes.
fn subject(w: &room_store::HumanWords) -> String {
    let first = |s: &Option<String>| {
        s.as_deref()
            .and_then(|s| s.lines().map(str::trim).find(|l| !l.is_empty()))
            .map(str::to_owned)
    };
    let s = first(&w.subject)
        .or_else(|| first(&w.body))
        .or_else(|| w.action_id.clone())
        .unwrap_or_default();
    cap(&one_line(&s)).replace('"', "'")
}

/// Mustafa's words to `persona` not yet shown, written before this beat
/// began (the pre-beat snapshot, like every other block), oldest first.
pub(crate) fn prompt_lines(
    engine: &Engine,
    persona: &PersonaId,
    snap: crate::turn::Snapshot,
) -> Result<Vec<HumanWordsLine>, EngineError> {
    Ok(engine
        .store
        .lock()
        .human_words_unshown(&engine.room_id, persona, snap.before)?
        .into_iter()
        .map(|w| HumanWordsLine {
            line: if w.action_id.is_some() {
                reply_line(&subject(&w), &w.text)
            } else {
                said_line(&w.text)
            },
            memory_id: w.memory_id,
            cause: w.cause,
        })
        .collect())
}

/// One `human.shown` per line the turn's model call carried.
pub(crate) fn mark_shown(
    engine: &mut Engine,
    persona: &PersonaId,
    turn_id: &TurnId,
    lines: &[HumanWordsLine],
) -> Result<(), EngineError> {
    for l in lines {
        engine.append(
            engine
                .event_now(
                    Actor::system(DELIVERY_ACTOR),
                    EventKind::HumanShown(HumanShown {
                        persona_id: persona.clone(),
                        memory_id: l.memory_id.clone(),
                    }),
                )
                .turn(turn_id.clone())
                .caused_by(l.cause.clone()),
        )?;
    }
    Ok(())
}
