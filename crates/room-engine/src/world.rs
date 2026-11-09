//! v3.2 Task 4 (Mustafa 2026-11-09): the world desk.
//!
//! The outside world, as the operator plays it, outside the agent loop.
//! Like [`crate::actions`], these functions take a [`Store`] and no engine
//! or persona; every event is the operator's (`Actor::operator()`) and the
//! store refuses `world.*` and a world `claim.settled` from anyone else.
//! Only the CLI (`room world …`) calls them.
//!
//! - [`profit`]: `world.profit {amount, reason}`: new coins into a room's
//!   treasury.
//! - [`loss`]: `world.loss {asked, amount, reason}`: out of the treasury, at
//!   most what it holds.
//! - [`cost`]: `world.cost {knob, from, to, reason}` and the `economy`
//!   rule's next version, by `system/world` (via `world_desk`). Not
//!   `system/config`, so the v3.1 reseed never sets it back (it never touches
//!   `economy` anyway), and the v3.2 stipend step changes only
//!   `income_ends`.
//! - [`settle_claim`]: a world work claim's answer: pay it in full, less, or
//!   nothing; new coins to the claimant, nothing when it has left.
//!
//! Residents read each of these once, in their first turn after it
//! ([`prompt_lines`]).

use room_core::event::{Actor, By, ByKind, Event, Provenance};
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{
    Account, ClaimSettled, ClaimTo, EventKind, RuleApplied, WorldCost, WorldLoss, WorldProfit,
};
use room_store::Store;

use crate::claims::Claim;
use crate::engine::{Engine, EngineError};
use crate::prompt::{cap, one_line};

/// The prices `room world cost` may change (fields of `economy`).
pub const COST_KNOBS: &[&str] = &["beat", "note", "web_search", "email", "birth"];
/// The most one world-desk event may move or set.
pub const AMOUNT_MAX: u32 = 1_000_000;
/// The most a price may be set to (the `economy` rule's own bound).
pub const PRICE_MAX: u32 = 1000;
/// The `via` of the world desk's `economy` versions.
pub const VIA: &str = "world_desk";

fn refuse<T>(text: impl Into<String>) -> Result<T, EngineError> {
    Err(EngineError::Action(text.into()))
}

/// The day the room is on: the open day, the day after an ended one, or 1.
fn room_day(store: &Store, room: &RoomId) -> Result<u32, EngineError> {
    Ok(match store.last_day(room)? {
        None => 1,
        Some((d, true)) => d + 1,
        Some((d, false)) => d,
    })
}

/// A living room and a reason with words, else the refusal.
fn ready(store: &Store, room: &RoomId, reason: &str) -> Result<String, EngineError> {
    if store.room_row(room)?.is_none() {
        return Err(EngineError::NoRoom(room.clone()));
    }
    if store.room_ended(room)? {
        return refuse(format!(
            "{room} has ended; the world can no longer reach it"
        ));
    }
    let reason = reason.trim();
    if reason.is_empty() {
        return refuse("the world desk needs a --reason");
    }
    Ok(reason.to_owned())
}

fn operator_event(
    store: &Store,
    room: &RoomId,
    day: u32,
    body: EventKind,
) -> room_core::event::NewEvent {
    store
        .new_event(Actor::operator(), body)
        .session(SessionId::new(room.as_str()))
        .day(day)
}

/// `room world profit <room> <coins> --reason …`.
pub fn profit(
    store: &mut Store,
    room: &RoomId,
    amount: u32,
    reason: &str,
) -> Result<Event, EngineError> {
    let reason = ready(store, room, reason)?;
    if !(1..=AMOUNT_MAX).contains(&amount) {
        return refuse(format!("a profit is 1 to {AMOUNT_MAX} coins, not {amount}"));
    }
    let day = room_day(store, room)?;
    let new = operator_event(
        store,
        room,
        day,
        EventKind::WorldProfit(WorldProfit { amount, reason }),
    );
    Ok(store.append(new)?)
}

/// `room world loss <room> <coins> --reason …`: at most what the treasury
/// holds leaves it; the event records both.
pub fn loss(
    store: &mut Store,
    room: &RoomId,
    asked: u32,
    reason: &str,
) -> Result<Event, EngineError> {
    let reason = ready(store, room, reason)?;
    if !(1..=AMOUNT_MAX).contains(&asked) {
        return refuse(format!("a loss is 1 to {AMOUNT_MAX} coins, not {asked}"));
    }
    let held = store.balance(room, &Account::Treasury)?.max(0);
    let amount = u32::try_from(i64::from(asked).min(held)).unwrap_or(0);
    let day = room_day(store, room)?;
    let new = operator_event(
        store,
        room,
        day,
        EventKind::WorldLoss(WorldLoss {
            asked,
            amount,
            reason,
        }),
    );
    Ok(store.append(new)?)
}

/// `room world cost <room> <knob> <value> --reason …`: `world.cost` and
/// the `economy` rule's next version, one transaction.
pub fn cost(
    store: &mut Store,
    room: &RoomId,
    knob: &str,
    value: u32,
    reason: &str,
) -> Result<Event, EngineError> {
    let reason = ready(store, room, reason)?;
    if !COST_KNOBS.contains(&knob) {
        return refuse(format!(
            "`{knob}` is not a price the world sets; the prices are {}",
            COST_KNOBS.join(", ")
        ));
    }
    if value > PRICE_MAX {
        return refuse(format!("a price is 0 to {PRICE_MAX} coins, not {value}"));
    }
    let Some((version, current)) = store.current_rule(room, crate::rules::ECONOMY_RULE)? else {
        return refuse(format!("{room} has no coins (no `economy` rule)"));
    };
    let mut whole = current.clone();
    let from = whole
        .get(knob)
        .and_then(serde_json::Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);
    if from == value {
        return refuse(format!("{knob} already costs {value} in {room}"));
    }
    whole[knob] = serde_json::json!(value);
    let patch = serde_json::json!({ "value": whole });
    let checked = crate::rules::validate_patch(crate::rules::ECONOMY_RULE, &patch)
        .map_err(EngineError::Action)?;
    let day = room_day(store, room)?;
    let changed = operator_event(
        store,
        room,
        day,
        EventKind::WorldCost(WorldCost {
            knob: knob.to_owned(),
            from,
            to: value,
            reason: reason.clone(),
        }),
    );
    let applied = operator_event(
        store,
        room,
        day,
        EventKind::RuleApplied(RuleApplied {
            rule: crate::rules::ECONOMY_RULE.into(),
            from_version: Some(version),
            to_version: version + 1,
            value: checked,
            provenance: Provenance {
                by: By {
                    kind: ByKind::System,
                    id: "world".into(),
                    via: VIA.into(),
                },
                reason: format!("the world desk: {knob} {from} → {value}: {reason}"),
                evidence: vec![changed.id.to_string()],
            },
        }),
    )
    .caused_by(changed.id.clone());
    let mut written = store.append_all(vec![changed, applied])?;
    Ok(written.remove(0))
}

/// World claims with no answer yet, in every room (or `room`), in filing
/// order.
pub fn open_claims(
    store: &Store,
    room: Option<&RoomId>,
) -> Result<Vec<(RoomId, Claim)>, EngineError> {
    let rooms = match room {
        Some(r) => vec![r.clone()],
        None => store.room_ids()?,
    };
    let mut out = vec![];
    for r in rooms {
        for c in crate::claims::claims_in(store, &r)? {
            if c.filed.to == ClaimTo::World && c.settled.is_none() {
                out.push((r.clone(), c));
            }
        }
    }
    Ok(out)
}

/// `room world settle <claim> --pay <x> --reason …`: `claim.settled`
/// (operator), caused by the `claim.filed`. `pay` 0..=ask: the ask pays in
/// full, less is a counteroffer, 0 refuses. A claimant no longer living in
/// its room is paid nothing, and the reason says so.
pub fn settle_claim(
    store: &mut Store,
    claim_id: &str,
    pay: u32,
    reason: &str,
) -> Result<Event, EngineError> {
    let found = store
        .room_ids()?
        .into_iter()
        .map(|r| Ok((r.clone(), crate::claims::claims_in(store, &r)?)))
        .collect::<Result<Vec<_>, EngineError>>()?
        .into_iter()
        .find_map(|(r, cs)| {
            cs.into_iter()
                .find(|c| c.filed.claim_id == claim_id.trim())
                .map(|c| (r, c))
        });
    let Some((room, claim)) = found else {
        return refuse(format!("no claim {claim_id}"));
    };
    if claim.filed.to != ClaimTo::World {
        return refuse(format!(
            "{claim_id} is a claim to the room; the room's vote settles it"
        ));
    }
    if claim.settled.is_some() {
        return refuse(format!("{claim_id} is already settled"));
    }
    let reason = ready(store, &room, reason)?;
    if pay > claim.filed.ask {
        return refuse(format!(
            "{claim_id} asks {} coins; the world pays 0 to {}, not {pay}",
            claim.filed.ask, claim.filed.ask
        ));
    }
    let living = store.living_persona(&room, &claim.claimant)?.is_some();
    let (paid, reason) = if living {
        (pay, reason)
    } else {
        (
            0,
            format!(
                "{} has left the room, so nothing was paid ({reason})",
                claim.claimant
            ),
        )
    };
    let day = room_day(store, &room)?;
    let new = operator_event(
        store,
        &room,
        day,
        EventKind::ClaimSettled(ClaimSettled {
            claim_id: claim.filed.claim_id.clone(),
            to: ClaimTo::World,
            claimant: claim.claimant.clone(),
            ask: claim.filed.ask,
            yes: None,
            no: None,
            owed: paid,
            paid,
            shortfall: 0,
            reason: Some(reason),
        }),
    )
    .caused_by(claim.event_id.clone());
    Ok(store.append(new)?)
}

/// The kinds a resident reads from the world.
const SHOWN: &[&str] = &["world.profit", "world.loss", "world.cost", "claim.settled"];

/// How a price is named in a world line.
fn price_name(knob: &str) -> &str {
    match knob {
        "beat" => "a beat beyond your free ones",
        "note" => "each note after the first in a beat",
        "web_search" => "a web search",
        "email" => "a letter to Mustafa",
        "birth" => "a child",
        other => other,
    }
}

/// One world line, as `viewer` reads it; `None` for an event it does not
/// show (a room claim's settlement).
pub fn line(
    e: &Event,
    viewer: Option<&PersonaId>,
    name_of: &dyn Fn(&PersonaId) -> String,
) -> Option<String> {
    let day = e.day.map_or(String::new(), |d| format!(" (day {d})"));
    let why = |r: &str| format!(" Reason: {}", one_line(&cap(r)));
    let text = match &e.body {
        EventKind::WorldProfit(p) => format!(
            "your room's treasury gained {} coins.{}",
            p.amount,
            why(&p.reason)
        ),
        EventKind::WorldLoss(l) if l.amount < l.asked => format!(
            "your room's treasury lost {} coins (all it held; {} were asked).{}",
            l.amount,
            l.asked,
            why(&l.reason)
        ),
        EventKind::WorldLoss(l) => format!(
            "your room's treasury lost {} coins.{}",
            l.amount,
            why(&l.reason)
        ),
        EventKind::WorldCost(c) => format!(
            "{} now costs {} coins (was {}).{}",
            price_name(&c.knob),
            c.to,
            c.from,
            why(&c.reason)
        ),
        EventKind::ClaimSettled(s) if s.to == ClaimTo::World => {
            let reason = why(s.reason.as_deref().unwrap_or(""));
            let mine = viewer == Some(&s.claimant);
            match (mine, s.paid) {
                (true, 0) => format!(
                    "the world refused your claim {} (you asked {}).{reason}",
                    s.claim_id, s.ask
                ),
                (true, n) => format!(
                    "the world paid you {n} of the {} you asked for claim {}.{reason}",
                    s.ask, s.claim_id
                ),
                (false, 0) => format!(
                    "the world refused {}'s claim {} (asked {}).{reason}",
                    name_of(&s.claimant),
                    s.claim_id,
                    s.ask
                ),
                (false, n) => format!(
                    "the world paid {} {n} of the {} asked for claim {}.{reason}",
                    name_of(&s.claimant),
                    s.ask,
                    s.claim_id
                ),
            }
        }
        _ => return None,
    };
    Some(format!("From the world{day}: {text}"))
}

/// What the world did since `persona`'s last completed turn (or since it
/// arrived), before this turn's `turn.requested` (`requested`).
pub(crate) fn prompt_lines(
    engine: &Engine,
    persona: &PersonaId,
    requested: i64,
    name_of: &dyn Fn(&PersonaId) -> String,
) -> Result<Vec<String>, EngineError> {
    let room = &engine.room_id;
    let after = {
        let s = engine.store.lock();
        match s.prev_turn_requested(&[(room, persona)], requested)? {
            Some(seq) => seq,
            None => s.persona_row_seq(room, persona)?.unwrap_or(requested),
        }
    };
    let events = engine.store.lock().society_events(SHOWN, Some(room))?;
    Ok(events
        .iter()
        .filter(|e| {
            let seq = i64::try_from(e.seq).unwrap_or(i64::MAX);
            seq > after && seq < requested
        })
        .filter_map(|e| line(e, Some(persona), name_of))
        .collect())
}

/// Every world-desk event of `room` (and world claim settlement), in log
/// order: for the report and the web view.
pub fn events(store: &Store, room: &RoomId) -> Result<Vec<Event>, EngineError> {
    Ok(store
        .society_events(SHOWN, Some(room))?
        .into_iter()
        .filter(|e| !matches!(&e.body, EventKind::ClaimSettled(s) if s.to == ClaimTo::Room))
        .collect())
}
