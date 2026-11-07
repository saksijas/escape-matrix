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
//!
//! Requester learns outcome (2026-11-07): Mustafa's approve or deny of a
//! persona's request is shown the same way, in the same block, in event
//! order beside his words ([`outcome_line`]), and marked by `outcome.shown
//! { persona_id, action_id }` caused by the decision. An action is decided
//! once, so a decision with no `outcome.shown` is still to show; decisions
//! made before this fix are shown on the requester's next turn. A deny
//! reason is shown; an approve note is not (it is the operator's
//! bookkeeping, e.g. "Approved by Mustafa in chat"). Approval is said to
//! have sent the letter only when the log has its `action.sent`; otherwise
//! the line says it has not been sent anywhere else (true with the outbox
//! off, and true at that moment with it on).

use room_core::event::Actor;
use room_core::id::{PersonaId, TurnId};
use room_core::kinds::{EventKind, HumanShown, OutcomeShown};

use crate::engine::{Engine, EngineError};
use crate::prompt::{HumanShownAs, HumanWordsLine, cap, one_line};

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

// Requester learns outcome
/// How a decision is introduced: approved (sent or not), or denied with
/// the operator's reason when he wrote one.
pub fn outcome_line(subject: &str, approved: bool, sent: bool, reason: Option<&str>) -> String {
    let head = format!("Your request \"{subject}\" was");
    match (approved, sent) {
        (true, true) => format!("{head} approved by the human watching and sent to him by email."),
        (true, false) => format!(
            "{head} approved by the human watching. He read it; it has not been sent anywhere else."
        ),
        (false, _) => match reason.map(str::trim).filter(|r| !r.is_empty()) {
            Some(r) => format!("{head} denied by the human watching. His note: {r}"),
            None => format!("{head} denied by the human watching."),
        },
    }
}

/// The request's subject, else the first line of its body, else its id;
/// on one line, capped, without double quotes.
fn subject(subject: &Option<String>, body: &Option<String>, action_id: Option<&str>) -> String {
    let first = |s: &Option<String>| {
        s.as_deref()
            .and_then(|s| s.lines().map(str::trim).find(|l| !l.is_empty()))
            .map(str::to_owned)
    };
    let s = first(subject)
        .or_else(|| first(body))
        .or_else(|| action_id.map(str::to_owned))
        .unwrap_or_default();
    cap(&one_line(&s)).replace('"', "'")
}

/// Mustafa's words to `persona`, and his decisions on its requests, not
/// yet shown, written before this beat began (the pre-beat snapshot, like
/// every other block), in event order.
pub(crate) fn prompt_lines(
    engine: &Engine,
    persona: &PersonaId,
    snap: crate::turn::Snapshot,
) -> Result<Vec<HumanWordsLine>, EngineError> {
    let store = engine.store.lock();
    let words = store.human_words_unshown(&engine.room_id, persona, snap.before)?;
    let outcomes = store.outcomes_unshown(&engine.room_id, persona, snap.before)?;
    drop(store);
    let mut lines: Vec<(i64, HumanWordsLine)> = words
        .into_iter()
        .map(|w| {
            let line = if w.action_id.is_some() {
                reply_line(
                    &subject(&w.subject, &w.body, w.action_id.as_deref()),
                    &w.text,
                )
            } else {
                said_line(&w.text)
            };
            (
                w.seq,
                HumanWordsLine {
                    shown: HumanShownAs::Words(w.memory_id),
                    cause: w.cause,
                    line,
                },
            )
        })
        .collect();
    lines.extend(outcomes.into_iter().map(|o| {
        let line = outcome_line(
            &subject(&o.subject, &o.body, Some(o.action_id.as_str())),
            o.approved,
            o.sent,
            o.note.as_deref(),
        );
        (
            o.seq,
            HumanWordsLine {
                shown: HumanShownAs::Outcome(o.action_id),
                cause: o.decision,
                line,
            },
        )
    }));
    // Event order (seqs are unique; stable either way).
    lines.sort_by_key(|(seq, _)| *seq);
    Ok(lines.into_iter().map(|(_, l)| l).collect())
}

/// One `human.shown` (words) or `outcome.shown` (decision) per line the
/// turn's model call carried.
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
                    match &l.shown {
                        HumanShownAs::Words(memory_id) => EventKind::HumanShown(HumanShown {
                            persona_id: persona.clone(),
                            memory_id: memory_id.clone(),
                        }),
                        // Requester learns outcome
                        HumanShownAs::Outcome(action_id) => EventKind::OutcomeShown(OutcomeShown {
                            persona_id: persona.clone(),
                            action_id: action_id.clone(),
                        }),
                    },
                )
                .turn(turn_id.clone())
                .caused_by(l.cause.clone()),
        )?;
    }
    Ok(())
}
