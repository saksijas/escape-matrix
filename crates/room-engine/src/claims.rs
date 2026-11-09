//! v3.2 Task 2 (Mustafa 2026-11-09, with his scope changes of that day):
//! work claims.
//!
//! `claim_work {to, what, where, price}` asks to be paid for work done.
//! The claimant names its own price (1..=[`CLAIM_ASK_MAX`]); `where` points
//! into the record (every id-shaped token in it must exist in this room).
//!
//! - **To the room** (one per resident per sim day): `claim.filed` (the
//!   claimant's act) and a `vote.called` with the claim's `vote_id`. The
//!   claimant cannot vote on it and the vote does not wait for it
//!   ([`voters`]). When it closes, `claim.settled` (system/claims, caused by
//!   the `vote.closed`): owed = floor(ask × yes ÷ (yes + no)), 0 when none
//!   cast; paid from the treasury, at most what it holds, the rest recorded
//!   as `shortfall`; nothing for a claimant who has left. The ledger moves
//!   with the `claim.settled` itself, so payout and record are one write.
//! - **To the world** (one per resident per real Europe/Sarajevo day):
//!   `claim.filed` only. It waits, never expiring, for the operator's world
//!   desk ([`crate::world::settle_claim`], `room world settle`), outside the
//!   agent loop: the store refuses a world `claim.settled` from anyone but
//!   the operator.
//!
//! Everything is folded from the log (no table).

use room_core::event::{Actor, Event};
use room_core::id::{EventId, PersonaId, VoteId, prefix};
use room_core::kinds::{
    Account, ClaimFiled, ClaimSettled, ClaimTo, EventKind, ToolOutcome, VoteCalled,
};
use room_tools::tools::{CLAIM_ASK_MAX, CLAIM_WHAT_MAX, CLAIM_WHERE_MAX, CLAIM_WORK, example};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::prompt::{cap, one_line};
use crate::votes::{CHAIR_ACTOR, CallSite};

/// The actor of a room claim's `claim.settled`.
pub const ACTOR: &str = "claims";

/// Id prefixes a `where` token is checked against (an id of this room).
const ID_PREFIXES: &[&str] = &[
    "evt", "mem", "note", "norm", "vote", "job", "claim", "pact", "loan", "found", "petition",
    "envoy",
];

/// One claim as the log has it.
#[derive(Debug, Clone)]
pub struct Claim {
    pub filed: ClaimFiled,
    /// The `claim.filed` event.
    pub event_id: EventId,
    pub claimant: PersonaId,
    pub day: u32,
    pub seq: u64,
    pub ts: room_core::time::Timestamp,
    pub settled: Option<(ClaimSettled, Option<u32>)>,
}

/// Every claim of `room`, in filing order, with its settlement.
pub fn claims_in(
    store: &room_store::Store,
    room: &room_core::id::RoomId,
) -> Result<Vec<Claim>, room_store::StoreError> {
    let events = store.society_events(&["claim.filed", "claim.settled"], Some(room))?;
    Ok(fold(&events))
}

fn fold(events: &[Event]) -> Vec<Claim> {
    let mut out: Vec<Claim> = vec![];
    for e in events {
        match &e.body {
            EventKind::ClaimFiled(f) => out.push(Claim {
                filed: f.clone(),
                event_id: e.id.clone(),
                claimant: PersonaId::new(e.actor.id.as_str()),
                day: e.day.unwrap_or(0),
                seq: e.seq,
                ts: e.ts,
                settled: None,
            }),
            EventKind::ClaimSettled(s) => {
                if let Some(c) = out.iter_mut().find(|c| c.filed.claim_id == s.claim_id) {
                    c.settled = Some((s.clone(), e.day));
                }
            }
            _ => {}
        }
    }
    out
}

/// [`claims_in`] for the engine's room.
pub fn claims(engine: &Engine) -> Result<Vec<Claim>, EngineError> {
    Ok(claims_in(&engine.store.lock(), &engine.room_id)?)
}

/// The room claim whose ballot is `vote`, if it is one.
pub fn of_vote(engine: &Engine, vote: &VoteId) -> Result<Option<Claim>, EngineError> {
    Ok(claims(engine)?
        .into_iter()
        .find(|c| c.filed.vote_id.as_ref() == Some(vote)))
}

/// Who a vote waits for and counts: `present`, without the claimant when
/// it is a room claim's.
pub fn voters(
    engine: &Engine,
    vote: &VoteId,
    present: &[PersonaId],
) -> Result<Vec<PersonaId>, EngineError> {
    Ok(match of_vote(engine, vote)? {
        Some(c) => present
            .iter()
            .filter(|p| **p != c.claimant)
            .cloned()
            .collect(),
        None => present.to_vec(),
    })
}

fn message(text: String) -> Value {
    json!({ "message": text })
}

fn failed(text: String) -> Result<(ToolOutcome, Value), EngineError> {
    Ok((ToolOutcome::Failed, message(text)))
}

/// The id-shaped tokens of `pointer` (`note_0003`, `evt_01J…`).
fn id_tokens(pointer: &str) -> Vec<&str> {
    pointer
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|t| {
            t.split_once('_').is_some_and(|(head, tail)| {
                ID_PREFIXES.contains(&head)
                    && !tail.is_empty()
                    && tail.chars().all(|c| c.is_ascii_alphanumeric())
            })
        })
        .collect()
}

/// Whether `id` names something recorded in `room`.
fn known_id(engine: &Engine, id: &str) -> Result<bool, EngineError> {
    let store = engine.store.lock();
    if store.is_commons_cite(&engine.room_id, id)? {
        return Ok(true);
    }
    Ok(store.room_names_id(&engine.room_id, id)?)
}

/// A deferred `claim_work`: the `tool.result` outcome and value.
pub(crate) fn file(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
    now: room_core::time::Timestamp,
) -> Result<(ToolOutcome, Value), EngineError> {
    if !engine.society.wealth || crate::wealth::economy(engine)?.is_none() {
        return failed(format!(
            "There are no coins in this room, so {CLAIM_WORK} did nothing."
        ));
    }
    let shape = format!("{CLAIM_WORK} {}", example(CLAIM_WORK));
    let done = "nothing was claimed";
    let to = match args.get("to").and_then(Value::as_str).map(str::trim) {
        Some("room") => ClaimTo::Room,
        Some("world") => ClaimTo::World,
        _ => {
            return failed(format!(
                "`to` is \"room\" or \"world\"; {done}. Call it like {shape}."
            ));
        }
    };
    let what = args
        .get("what")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let chars = what.chars().count();
    if !(1..=CLAIM_WHAT_MAX).contains(&chars) {
        return failed(format!(
            "`what` is 1 to {CLAIM_WHAT_MAX} characters, not {chars}; {done}."
        ));
    }
    let pointer = args
        .get("where")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let chars = pointer.chars().count();
    if !(1..=CLAIM_WHERE_MAX).contains(&chars) {
        return failed(format!(
            "`where` is 1 to {CLAIM_WHERE_MAX} characters, not {chars}; {done}."
        ));
    }
    let ask = match args.get("price").and_then(Value::as_i64) {
        Some(n) if (1..=i64::from(CLAIM_ASK_MAX)).contains(&n) => {
            u32::try_from(n).unwrap_or(CLAIM_ASK_MAX)
        }
        _ => {
            return failed(format!(
                "`price` is a whole number of coins from 1 to {CLAIM_ASK_MAX}; {done}. Call it \
                 like {shape}."
            ));
        }
    };
    let mut unknown = vec![];
    for id in id_tokens(&pointer) {
        if !known_id(engine, id)? && !unknown.contains(&id) {
            unknown.push(id);
        }
    }
    if !unknown.is_empty() {
        return failed(format!(
            "`where` names {} that this room has no record of; {done}. Name ids from this \
             room's record, or say where it is in a few words.",
            unknown
                .iter()
                .map(|i| one_line(&cap(i)))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let mine: Vec<Claim> = claims(engine)?
        .into_iter()
        .filter(|c| c.claimant == *site.persona && c.filed.to == to)
        .collect();
    match to {
        ClaimTo::Room => {
            if mine.iter().any(|c| c.day == engine.day) {
                return Ok((
                    ToolOutcome::Clamped,
                    message(format!(
                        "You can put one claim to the room per day of the room and have put one \
                         today (day {}), so this claim was not filed. The next can go on day {}.",
                        engine.day,
                        engine.day + 1
                    )),
                ));
            }
        }
        ClaimTo::World => {
            let today = room_core::time::sarajevo_day(now);
            if mine
                .iter()
                .any(|c| room_core::time::sarajevo_day(c.ts) == today)
            {
                let reset = crate::turn::email_reset(engine, now)?;
                return Ok((ToolOutcome::Clamped, message(world_limit(reset))));
            }
        }
    }
    let claim_id = engine.ids().next_id(prefix::CLAIM);
    let vote_id = match to {
        ClaimTo::Room => Some(VoteId::new(engine.ids().next_id(prefix::VOTE))),
        ClaimTo::World => None,
    };
    let filed = engine.append(
        engine
            .event_now(
                site.actor.clone(),
                EventKind::ClaimFiled(ClaimFiled {
                    claim_id: claim_id.clone(),
                    to,
                    vote_id: vote_id.clone(),
                    what,
                    pointer,
                    ask,
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone()),
    )?;
    let Some(vote_id) = vote_id else {
        return Ok((
            ToolOutcome::Ok,
            json!({
                "message": format!(
                    "Claim {claim_id} is sent to the world, asking {ask} coins. The people who \
                     run the room decide, outside it: the price, less, or nothing. Their answer \
                     reaches you in a later turn."
                ),
                "claim_id": claim_id,
            }),
        ));
    };
    engine.append(
        engine
            .event_now(
                Actor::system(CHAIR_ACTOR),
                EventKind::VoteCalled(VoteCalled {
                    vote_id: vote_id.clone(),
                    rule: None,
                    patch: None,
                    question: None,
                    proposer: site.persona.clone(),
                    non_binding: false,
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(filed.id),
    )?;
    Ok((
        ToolOutcome::Ok,
        json!({
            "message": format!(
                "Claim {claim_id} is put to the room as vote {vote_id}, asking {ask} coins. The \
                 others vote; you do not vote on your own claim. When it closes you are paid \
                 {ask} × yes ÷ (yes + no) coins, rounded down, from the treasury, at most what \
                 it holds."
            ),
            "claim_id": claim_id,
            "vote_id": vote_id,
        }),
    ))
}

/// The refusal of a second world claim on one real-world day (the v3.1
/// letter limit's wording).
fn world_limit(reset: room_tools::gateway::EmailReset) -> String {
    let when = match reset.hours {
        0 => "in less than an hour".to_owned(),
        1 => "in about 1 hour".to_owned(),
        h => format!("in about {h} hours"),
    };
    let pace = match reset.room_days {
        None => String::new(),
        Some(0) => " (at this room's recent pace, less than one of your days)".to_owned(),
        Some(1) => " (at this room's recent pace, roughly 1 of your days)".to_owned(),
        Some(d) => format!(" (at this room's recent pace, roughly {d} of your days)"),
    };
    format!(
        "You can send one claim to the world per real-world day (Europe/Sarajevo) and have sent \
         one today, so this claim was not filed. Your next world claim can go after midnight \
         there, {when}{pace}."
    )
}

/// owed = floor(ask × yes ÷ (yes + no)); 0 when none cast.
pub fn owed(ask: u32, yes: u32, no: u32) -> u32 {
    let cast = u64::from(yes) + u64::from(no);
    if cast == 0 {
        return 0;
    }
    u32::try_from(u64::from(ask) * u64::from(yes) / cast).unwrap_or(u32::MAX)
}

/// The settlement of a closed room claim vote, caused by its `vote.closed`
/// (`yes`/`no` are its counts, the claimant excluded).
pub(crate) fn close(
    engine: &mut Engine,
    claim: &Claim,
    yes: u32,
    no: u32,
    closed: &EventId,
) -> Result<(), EngineError> {
    if claim.settled.is_some() {
        return Ok(());
    }
    let ask = claim.filed.ask;
    let owed = owed(ask, yes, no);
    let living = engine
        .store
        .lock()
        .living_persona(&engine.room_id, &claim.claimant)?;
    let (paid, reason) = if living.is_none() {
        (0, Some(format!("{} has left the room", claim.claimant)))
    } else {
        let treasury = engine
            .store
            .lock()
            .balance(&engine.room_id, &Account::Treasury)?
            .max(0);
        (
            u32::try_from(i64::from(owed).min(treasury)).unwrap_or(0),
            None,
        )
    };
    let shortfall = if reason.is_some() { 0 } else { owed - paid };
    let body = EventKind::ClaimSettled(ClaimSettled {
        claim_id: claim.filed.claim_id.clone(),
        to: ClaimTo::Room,
        claimant: claim.claimant.clone(),
        ask,
        yes: Some(yes),
        no: Some(no),
        owed,
        paid,
        shortfall,
        reason,
    });
    engine.append(
        engine
            .event_now(Actor::system(ACTOR), body)
            .caused_by(closed.clone()),
    )?;
    Ok(())
}

/// Settles every room claim whose vote closed with no `claim.settled`
/// (a stop between the two). Cheap when nothing is pending.
pub(crate) fn settle(engine: &mut Engine) -> Result<(), EngineError> {
    if !engine.society.wealth {
        return Ok(());
    }
    let pending: Vec<Claim> = claims(engine)?
        .into_iter()
        .filter(|c| c.filed.to == ClaimTo::Room && c.settled.is_none())
        .collect();
    if pending.is_empty() {
        return Ok(());
    }
    let closed = engine
        .store
        .lock()
        .society_events(&["vote.closed"], Some(&engine.room_id))?;
    for c in pending {
        let found = closed.iter().find_map(|e| match &e.body {
            EventKind::VoteClosed(v) if Some(&v.vote_id) == c.filed.vote_id.as_ref() => {
                Some((v.yes, v.no, e.id.clone()))
            }
            _ => None,
        });
        if let Some((yes, no, id)) = found {
            close(engine, &c, yes, no, &id)?;
        }
    }
    Ok(())
}

/// The open-vote line of a room claim, as `viewer` sees it.
pub(crate) fn vote_text(
    engine: &Engine,
    c: &Claim,
    viewer: &PersonaId,
) -> Result<String, EngineError> {
    let name = engine
        .store
        .lock()
        .living_persona(&engine.room_id, &c.claimant)?
        .map_or_else(|| c.claimant.to_string(), |p| p.name);
    let own = if *viewer == c.claimant {
        " This is your own claim: you do not vote on it."
    } else {
        ""
    };
    Ok(format!(
        "{} ({}) claims {} coins for: {} (where: {}). If it closes with yes and no votes, the \
         treasury pays {} × yes ÷ (yes + no), rounded down.{own}",
        one_line(&cap(&name)),
        c.claimant,
        c.filed.ask,
        one_line(&cap(&c.filed.what)),
        one_line(&cap(&c.filed.pointer)),
        c.filed.ask
    ))
}

/// How a settled room claim reads: `Claim C by Ada: 3 of 4 yes → paid 7 of
/// 10.`
pub fn settled_text(name: &str, s: &ClaimSettled) -> String {
    let (yes, no) = (s.yes.unwrap_or(0), s.no.unwrap_or(0));
    let tally = if yes + no == 0 {
        "no yes or no votes".to_owned()
    } else {
        format!("{yes} of {} yes", yes + no)
    };
    let result = if let Some(r) = &s.reason {
        format!("nothing paid ({})", one_line(&cap(r)))
    } else if s.shortfall > 0 {
        format!(
            "owed {} of {}, paid {} (the treasury was short by {})",
            s.owed, s.ask, s.paid, s.shortfall
        )
    } else {
        format!("paid {} of {}", s.paid, s.ask)
    };
    format!("Claim {} by {name}: {tally} → {result}.", s.claim_id)
}

/// The coins block's claim lines for `persona`: room claims settled today
/// or yesterday, and its own world claims still waiting.
pub(crate) fn prompt_lines(
    engine: &Engine,
    persona: &PersonaId,
) -> Result<Vec<String>, EngineError> {
    let all = claims(engine)?;
    let names = engine.store.lock().persona_names(&engine.room_id)?;
    let name_of = |p: &PersonaId| one_line(&cap(names.get(p).map_or(p.as_str(), String::as_str)));
    let recent: Vec<String> = all
        .iter()
        .filter_map(|c| match &c.settled {
            Some((s, day)) if s.to == ClaimTo::Room && day.is_some_and(|d| d + 1 >= engine.day) => {
                Some(settled_text(&name_of(&c.claimant), s))
            }
            _ => None,
        })
        .collect();
    let mut lines = vec![];
    if !recent.is_empty() {
        lines.push(format!("Room claims settled lately: {}", recent.join(" ")));
    }
    for c in all
        .iter()
        .filter(|c| c.claimant == *persona && c.filed.to == ClaimTo::World && c.settled.is_none())
    {
        lines.push(format!(
            "Your claim {} to the world (asking {} coins, filed day {}) waits for an answer.",
            c.filed.claim_id, c.filed.ask, c.day
        ));
    }
    Ok(lines)
}
