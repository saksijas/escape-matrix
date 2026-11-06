//! v2.1 Task 2 (design v2.1 A4, A5; ruling O-R2): free speaking.
//!
//! - `pass {}`: the persona passes its turn. The call's result is `ok`;
//!   `take_turn` then records `turn.passed { persona_id, round }` and the
//!   turn's `turn.spoken` carries [`PASSED_TEXT`], not the model's words
//!   (they stay in `model.response`). A pass is still a finished turn: it
//!   counts for vote closing, resume and notices (a notice shown on a
//!   passed turn is not shown again). An empty reply without `pass` is no
//!   pass.
//! - `ask_floor {reason}`: on a turn the chair's order gave the persona,
//!   records `floor.asked`. At most one ask per persona per round (so at
//!   most one extra turn, O-R2). Refused plainly, nothing recorded: on an
//!   extra turn (an extra turn cannot ask again), on the Moderator's
//!   closing turn (no turn can follow it), or a second ask in the round.
//! - [`grant`]: after the round's order, the day loop grants the asks in
//!   request order (`floor.granted`, `system/chair`, caused by the ask),
//!   each followed by that persona's extra turn, which goes through the
//!   budget gate like any turn.

use room_core::event::Actor;
use room_core::id::EventId;
use room_core::kinds::{EventKind, FloorAsked, FloorGranted, ToolOutcome};
use room_tools::tools::{ASK_FLOOR, PASS};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::votes::CallSite;

/// The text of a passed turn's `turn.spoken`: what the room and the
/// transcript show.
pub const PASSED_TEXT: &str = "(passed)";

/// Which turn of the round a turn is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnKind {
    /// A slot of the chair's order (the challenge slot included).
    Order,
    /// An extra turn the chair granted; the `floor.granted` event.
    Extra { granted: EventId },
    /// The Moderator's closing slot (it speaks last).
    Closing,
}

fn message(text: &str) -> Value {
    json!({ "message": text })
}

/// A deferred `pass` or `ask_floor` call: the `tool.result` outcome and
/// value. `None` for any other tool.
pub(crate) fn handle(
    engine: &mut Engine,
    site: &CallSite<'_>,
    tool: &str,
    args: &Value,
    kind: &TurnKind,
) -> Result<Option<(ToolOutcome, Value)>, EngineError> {
    match tool {
        PASS => Ok(Some((
            ToolOutcome::Ok,
            message("You passed this turn; you said nothing."),
        ))),
        ASK_FLOOR => ask(engine, site, args, kind).map(Some),
        _ => Ok(None),
    }
}

fn ask(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
    kind: &TurnKind,
) -> Result<(ToolOutcome, Value), EngineError> {
    let Some(reason) = args.get("reason").and_then(Value::as_str) else {
        return Ok((
            ToolOutcome::Malformed,
            message(&format!(
                "ask_floor needs a string `reason`, so nothing was asked. Call it again like {}.",
                room_tools::tools::example(ASK_FLOOR)
            )),
        ));
    };
    let refused = match kind {
        TurnKind::Extra { .. } => Some(
            "This is your extra turn; ask_floor works only on a turn the chair's order gives \
             you. Nothing was asked.",
        ),
        TurnKind::Closing => Some(
            "The Moderator speaks last in a round, so no turn can follow yours. Nothing was \
             asked.",
        ),
        TurnKind::Order => None,
    };
    if let Some(text) = refused {
        return Ok((ToolOutcome::Failed, message(text)));
    }
    let already = engine
        .store
        .lock()
        .floor_asks(&engine.room_id, engine.day, engine.round)?
        .iter()
        .any(|a| a.persona_id == *site.persona);
    if already {
        return Ok((
            ToolOutcome::Failed,
            message(
                "You have already asked for the floor this round; a persona gets at most one \
                 extra turn a round. Nothing more was asked.",
            ),
        ));
    }
    let body = EventKind::FloorAsked(FloorAsked {
        persona_id: site.persona.clone(),
        round: engine.round,
        reason: reason.to_owned(),
    });
    engine.append(
        engine
            .event_now(site.actor.clone(), body)
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone()),
    )?;
    Ok((
        ToolOutcome::Ok,
        message(
            "Asked. Extra turns come after everyone has had a turn this round, in the order \
             asked.",
        ),
    ))
}

/// The `floor.granted` of `ask`, recorded now (`slot` is the extra turn's)
/// unless it already was (a day resumed mid-round). Returns its id.
pub(crate) fn grant(
    engine: &mut Engine,
    ask: &room_store::FloorAsk,
    slot: u32,
) -> Result<EventId, EngineError> {
    if let Some(id) = engine
        .store
        .lock()
        .floor_grant(&engine.room_id, &ask.event_id)?
    {
        return Ok(id);
    }
    let body = EventKind::FloorGranted(FloorGranted {
        persona_id: ask.persona_id.clone(),
        round: engine.round,
        slot,
    });
    Ok(engine
        .append(
            engine
                .event_now(Actor::system("chair"), body)
                .caused_by(ask.event_id.clone()),
        )?
        .id)
}
