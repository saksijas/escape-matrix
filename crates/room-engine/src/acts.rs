//! v3 Task 4 (plan R16): typed proposals are acts.
//!
//! `propose_act {act, terms, why}` puts a typed act to the room's vote:
//! `act.proposed` (the persona's act) and the `vote.called` its `vote_id`
//! names (the vote's id is the act's id, as a norm's is). The vote is the
//! rules' vote: same ballots, `vote` tool, majority and timing.
//! [`close`] runs when that vote closes: `act.rejected` (the vote failed,
//! or the act no longer holds), or `act.passed` and then the act's effect,
//! checked again against the room as it is now.
//!
//! Effects (wealth design): `tax` on wealth is levied once
//! (`wealth.taxed`, plan R5); `tax` on income only becomes the standing
//! income tax, which the wealth day start reads from `act.proposed` and
//! `act.passed`; `fine` is `wealth.fined` (R6); `spend_treasury` is
//! `wealth.paid` from the treasury. v3 Task 7: `admit` (neighbours on) is
//! `petition.admitted` ([`crate::moves`]). v3.1 Task 2: `invite_newcomer`
//! has no effect at the pass; its newcomer comes at the next day start
//! ([`crate::newcomer`]). `send_envoy` is Task 8's arm;
//! until then it refuses.
//!
//! Crash and resume: the outcome and its effect are separate appends, so
//! [`settle`] (run before every close pass) finishes what a stopped
//! process left: a closed act vote with no outcome, and a passed act of
//! today with no effect. Each step records only what is missing, so an
//! effect is applied exactly once.

use std::collections::BTreeSet;

use room_core::event::{Actor, Event};
use room_core::id::{EventId, PersonaId, VoteId, prefix};
use room_core::kinds::{
    Act, ActPassed, ActProposed, ActRejected, EventKind, TaxBase, TaxTo, ToolOutcome, VoteCalled,
};
use room_store::OpenVote;
use room_tools::tools::{ACTS, PROPOSE_ACT, TIE_ACTS, example}; // v4 Task 2
use serde_json::{Map, Value, json};

use crate::engine::{Engine, EngineError};
use crate::norms::Tally;
use crate::prompt::{cap, one_line};
use crate::votes::{CHAIR_ACTOR, CallSite};

/// The actor of `act.passed` / `act.rejected`.
pub const ACTS_ACTOR: &str = "acts";
/// The most characters of a fine's or payment's reason.
pub const REASON_MAX: usize = 300;
/// The most characters of a proposal's `why`.
pub const WHY_MAX: usize = 500;
/// The most a fine may ask.
pub const FINE_MAX: u32 = 1000;
/// Said when an act belongs to a room feature this room does not have.
const NOT_AVAILABLE: &str = "that act is not available in this room";

fn message(text: String) -> Value {
    json!({ "message": text })
}

fn failed(text: String) -> Result<(ToolOutcome, Value), EngineError> {
    Ok((ToolOutcome::Failed, message(text)))
}

/// What a call of each act looks like, for a plain-language refusal.
fn act_example(act: &str) -> &'static str {
    match act {
        "tax" => r#"{"act": "tax", "terms": {"rate": 0.25, "from": "wealth", "to": "treasury"}}"#,
        "fine" => {
            r#"{"act": "fine", "terms": {"persona": "<persona id>", "amount": 5, "reason": "…"}}"#
        }
        "spend_treasury" => {
            r#"{"act": "spend_treasury", "terms": {"to": "<persona id>", "amount": 5, "reason": "…"}}"#
        }
        "send_envoy" => {
            r#"{"act": "send_envoy", "terms": {"persona": "<persona id>", "to_room": "<room id>"}}"#
        }
        "admit" => r#"{"act": "admit", "terms": {"petition": "<petition id>"}}"#,
        "invite_newcomer" => r#"{"act": "invite_newcomer", "terms": {}}"#, // v3.1 Task 2
        // v3.2 Task 3
        "post_job" => r#"{"act": "post_job", "terms": {"title": "…", "price": 5}}"#,
        "award_job" => {
            r#"{"act": "award_job", "terms": {"job": "<job id>", "to": "<persona id>"}}"#
        }
        "cancel_job" => r#"{"act": "cancel_job", "terms": {"job": "<job id>"}}"#,
        // v4 Task 2
        "open_ties" => r#"{"act": "open_ties", "terms": {"room": "<room id>"}}"#,
        "close_ties" => r#"{"act": "close_ties", "terms": {"room": "<room id>"}}"#,
        // v4 Task 3
        "pay_room" => {
            r#"{"act": "pay_room", "terms": {"room": "<room id>", "amount": 5, "reason": "…"}}"#
        }
        // v4 Task 5
        "endow" => r#"{"act": "endow", "terms": {"founding": "<founding id>", "amount": 5}}"#,
        // v4 Task 4
        "merge" => r#"{"act": "merge", "terms": {"room": "<room id>"}}"#,
        _ => "",
    }
}

/// Every `act.proposed` of this room, in log order.
fn proposals(engine: &Engine) -> Result<Vec<(ActProposed, PersonaId)>, EngineError> {
    let events = engine
        .store
        .lock()
        .society_events(&["act.proposed"], Some(&engine.room_id))?;
    Ok(events
        .into_iter()
        .filter_map(|e| match e.body {
            EventKind::ActProposed(p) => Some((p, PersonaId::new(e.actor.id))),
            _ => None,
        })
        .collect())
}

/// The act behind vote `vote`, and who proposed it, if the vote is one.
pub(crate) fn proposal_of(
    engine: &Engine,
    vote: &VoteId,
) -> Result<Option<(Act, PersonaId)>, EngineError> {
    Ok(proposals(engine)?
        .into_iter()
        .find(|(p, _)| p.vote_id == *vote)
        .map(|(p, who)| (p.act, who)))
}

/// A deferred `propose_act`: the `tool.result` outcome and value.
pub(crate) fn propose(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    if !engine.society.wealth {
        return failed(format!(
            "There are no coins in this room, so {PROPOSE_ACT} did nothing."
        ));
    }
    let shape = format!("{PROPOSE_ACT} {}", example(PROPOSE_ACT));
    let act_name = args
        .get("act")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    // v4 Task 2: the tie acts are named in the list only with neighbours on.
    let known = ACTS.contains(&act_name) || TIE_ACTS.contains(&act_name);
    if !known {
        let mut names: Vec<&str> = ACTS.to_vec();
        if engine.society.neighbours {
            names.extend(TIE_ACTS);
        }
        return failed(format!(
            "{PROPOSE_ACT} needs `act`, one of {}; nothing was proposed. Call it like {shape}.",
            names.join(", ")
        ));
    }
    let Some(terms) = args.get("terms").and_then(Value::as_object) else {
        return failed(format!(
            "{PROPOSE_ACT} needs `terms`, an object, for {act_name}; nothing was proposed. Call \
             it like {}.",
            act_example(act_name)
        ));
    };
    let why = args
        .get("why")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let chars = why.chars().count();
    if chars > WHY_MAX {
        return failed(format!(
            "`why` is {chars} characters and at most {WHY_MAX} fit; nothing was proposed."
        ));
    }
    let mut whole: Map<String, Value> = terms.clone();
    whole.insert("act".to_owned(), json!(act_name));
    let act: Act = match serde_json::from_value(Value::Object(whole)) {
        Ok(a) => a,
        Err(e) => {
            return failed(format!(
                "Those terms do not fit {act_name} ({e}); nothing was proposed. Call it like {}.",
                act_example(act_name)
            ));
        }
    };
    if let Err(reason) = check(engine, &act, site.persona)? {
        return failed(format!("{reason}; nothing was proposed."));
    }
    if has_open_act(engine, site.persona)? {
        return Ok((
            ToolOutcome::Clamped,
            message(
                "You already have an act open for a vote, so this one was not proposed. You \
                 can propose another once that vote closes."
                    .to_owned(),
            ),
        ));
    }
    let vote_id = VoteId::new(engine.ids().next_id(prefix::VOTE));
    let proposed = engine.append(
        engine
            .event_now(
                site.actor.clone(),
                EventKind::ActProposed(ActProposed {
                    vote_id: vote_id.clone(),
                    act,
                    why,
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone()),
    )?;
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
            .caused_by(proposed.id),
    )?;
    Ok((
        ToolOutcome::Ok,
        json!({
            "message": format!(
                "Vote {vote_id} is open on your act. Everyone living votes in the next beat; \
                 it passes if more than half of the living vote yes, and is then carried out."
            ),
            "vote_id": vote_id,
        }),
    ))
}

/// Whether `persona` has an act vote open.
fn has_open_act(engine: &Engine, persona: &PersonaId) -> Result<bool, EngineError> {
    let open = engine.store.lock().open_votes(&engine.room_id)?;
    let mine: Vec<&OpenVote> = open
        .iter()
        .filter(|v| {
            v.proposer == *persona && v.rule.is_none() && v.question.is_none() && !v.non_binding
        })
        .collect();
    if mine.is_empty() {
        return Ok(false);
    }
    let acts: BTreeSet<VoteId> = proposals(engine)?
        .into_iter()
        .map(|(p, _)| p.vote_id)
        .collect();
    Ok(mine.iter().any(|v| acts.contains(&v.vote_id)))
}

/// A living resident of the room named `id`: its display name.
fn resident(engine: &Engine, id: &PersonaId) -> Result<Option<String>, EngineError> {
    Ok(engine
        .store
        .lock()
        .living_persona(&engine.room_id, id)?
        .map(|p| p.name))
}

/// The refusal for a persona the room does not hold, naming who it does.
fn no_such_resident(engine: &Engine, id: &PersonaId) -> Result<String, EngineError> {
    let ids: Vec<String> = engine
        .store
        .lock()
        .living_personas(&engine.room_id)?
        .into_iter()
        .map(|p| p.persona_id.to_string())
        .collect();
    Ok(format!(
        "There is no one in the room with the id {}. You can use: {}",
        one_line(&cap(id.as_str())),
        ids.join(", ")
    ))
}

fn reason_ok(reason: &str) -> Result<(), String> {
    let chars = reason.trim().chars().count();
    if (1..=REASON_MAX).contains(&chars) {
        Ok(())
    } else {
        Err(format!(
            "The reason must be 1 to {REASON_MAX} characters, not {chars}"
        ))
    }
}

/// Whether `act` holds in the room as it is now (at proposal and again at
/// close): `Ok(Err(reason))` is a plain refusal.
pub(crate) fn check(
    engine: &Engine,
    act: &Act,
    _proposer: &PersonaId,
) -> Result<Result<(), String>, EngineError> {
    Ok(match act {
        Act::Tax { rate, .. } => {
            let r = rate.get();
            let cents = r * 100.0;
            if (0.0..=1.0).contains(&r) && (cents - cents.round()).abs() < 1e-6 {
                Ok(())
            } else {
                Err(format!(
                    "A tax rate is from 0 to 1 with at most two decimals, like 0.25; {r} is not"
                ))
            }
        }
        Act::Fine {
            persona,
            amount,
            reason,
        } => {
            if resident(engine, persona)?.is_none() {
                Err(no_such_resident(engine, persona)?)
            } else if !(1..=FINE_MAX).contains(amount) {
                Err(format!(
                    "A fine is from 1 to {FINE_MAX} coins, not {amount}"
                ))
            } else {
                reason_ok(reason)
            }
        }
        Act::SpendTreasury { to, amount, reason } => {
            let treasury = engine
                .store
                .lock()
                .balance(&engine.room_id, &room_core::kinds::Account::Treasury)?;
            if resident(engine, to)?.is_none() {
                Err(no_such_resident(engine, to)?)
            } else if *amount < 1 {
                Err("A payment from the treasury is at least 1 coin".to_owned())
            } else if i64::from(*amount) > treasury {
                Err(format!(
                    "the treasury holds {treasury} coins and {amount} is more than that"
                ))
            } else {
                reason_ok(reason)
            }
        }
        // v3 Task 7: an open petition to this room, with neighbours on.
        Act::Admit { petition } => {
            if engine.society.neighbours {
                crate::moves::admit_check(engine, petition)?
            } else {
                Err(NOT_AVAILABLE.to_owned())
            }
        }
        // v3 Task 8: a present resident, to another living room, one envoy
        // (and one envoy vote) at a time.
        Act::SendEnvoy { persona, to_room } => {
            if !engine.society.neighbours {
                Err(NOT_AVAILABLE.to_owned())
            } else if resident(engine, persona)?.is_none() {
                Err(no_such_resident(engine, persona)?)
            } else if let Some(open) = crate::envoys::open_vote(engine)? {
                Err(format!(
                    "another envoy vote is open ({open}); one at a time"
                ))
            } else {
                crate::envoys::send_check(engine, persona, to_room)?
            }
        }
        // v3.1 Task 2: room and treasury are checked when the newcomer is
        // due (the next day start), not now.
        Act::InviteNewcomer {} => Ok(()),
        // v3.2 Task 3: the jobs board.
        Act::PostJob { title, price } => crate::jobs::check_post(title, *price),
        Act::AwardJob { job, to } => crate::jobs::check_award(engine, job, to)?,
        Act::CancelJob { job } => crate::jobs::check_cancel(engine, job)?,
        // v4 Task 2: ties.
        Act::OpenTies { room } => crate::ties::check_open(engine, room)?,
        Act::CloseTies { room } => crate::ties::check_close(engine, room)?,
        // v4 Task 3: tied, living, 1..=treasury now and at the close.
        Act::PayRoom {
            room,
            amount,
            reason,
        } => match crate::between::check_pay_room(engine, room, *amount)? {
            Ok(()) => reason_ok(reason),
            Err(e) => Err(e),
        },
        // v4 Task 5: an open founding of this room.
        Act::Endow { founding, amount } => crate::founding::check_endow(engine, founding, *amount)?,
        // v4 Task 4: tied, no agreed merge pending on either side, at most
        // 32 living together; now and at the close.
        Act::Merge { room } => crate::merge::check(engine, room)?,
    })
}

/// Carries `act` out. Called once per passed act (see [`settle`]), caused
/// by its `act.passed`.
fn apply(
    engine: &mut Engine,
    vote_id: &VoteId,
    act: &Act,
    proposer: &PersonaId, // v3 Task 8
    cause: &EventId,
) -> Result<(), EngineError> {
    match act {
        // The standing income tax is read from the log at each day start.
        Act::Tax {
            from: TaxBase::Income,
            ..
        } => Ok(()),
        Act::Tax {
            rate,
            from: TaxBase::Wealth,
            to,
        } => crate::wealth::levy_wealth(engine, vote_id, rate.get(), *to, cause),
        Act::Fine {
            persona,
            amount,
            reason,
        } => crate::wealth::fine(engine, vote_id, persona, *amount, reason.trim(), cause),
        Act::SpendTreasury { to, amount, reason } => {
            crate::wealth::from_treasury(engine, to, *amount, reason.trim(), cause)
        }
        Act::Admit { petition } => crate::moves::admit(engine, vote_id, petition, cause), // v3 Task 7
        // v3 Task 8: sent now with consent, else it waits for it.
        Act::SendEnvoy { persona, to_room } => {
            crate::envoys::on_passed(engine, vote_id, proposer, persona, to_room, cause)
        }
        // v3.1 Task 2: the newcomer comes at the next day start
        // ([`crate::newcomer::arrive`]).
        Act::InviteNewcomer {} => Ok(()),
        // v3.2 Task 3
        Act::PostJob { title, price } => crate::jobs::post(engine, vote_id, title, *price, cause),
        Act::AwardJob { job, to } => crate::jobs::award(engine, vote_id, job, to, cause),
        Act::CancelJob { job } => crate::jobs::cancel(engine, vote_id, job, cause),
        // v4 Task 2
        Act::OpenTies { room } => crate::ties::open(engine, vote_id, room, cause),
        Act::CloseTies { room } => crate::ties::close(engine, vote_id, room, cause),
        // v4 Task 3
        Act::PayRoom {
            room,
            amount,
            reason,
        } => crate::between::pay_room(engine, room, *amount, reason.trim(), cause),
        // v4 Task 5: a promise, paid at the founding.
        Act::Endow { founding, amount } => {
            crate::founding::endow(engine, vote_id, founding, *amount, cause)
        }
        // v4 Task 4: the agreement, or this room's offer.
        Act::Merge { room } => crate::merge::agree_or_offer(engine, vote_id, room, cause),
    }
}

/// Whether the log already holds `act`'s effect, caused by `passed`.
fn effected(act: &Act, today: &[Event], passed: &EventId, awaiting: bool) -> bool {
    let by_passed = |e: &&Event| e.caused_by.as_ref() == Some(passed);
    match act {
        Act::Tax {
            from: TaxBase::Income,
            ..
        } => true,
        Act::InviteNewcomer {} => true, // v3.1 Task 2: due at the next day start
        // v3 Task 8: sent (by the pass or a later consent), whatever caused
        // it; fix round 1: or passed and waiting for consent (nothing to
        // carry out until `accept_envoy`).
        Act::SendEnvoy { .. } => awaiting || today.iter().any(|e| {
            matches!(&e.body, EventKind::EnvoySent(s) if Some(&s.vote_id) == vote_of(today, passed).as_ref())
        }),
        // v3 Task 7
        Act::Admit { .. } => today
            .iter()
            .filter(by_passed)
            .any(|e| matches!(e.body, EventKind::PetitionAdmitted(_))),
        Act::Tax { .. } => today
            .iter()
            .filter(by_passed)
            .any(|e| matches!(e.body, EventKind::WealthTaxed(_))),
        Act::Fine { .. } => today
            .iter()
            .filter(by_passed)
            .any(|e| matches!(e.body, EventKind::WealthFined(_))),
        Act::SpendTreasury { .. } => today
            .iter()
            .filter(by_passed)
            .any(|e| matches!(e.body, EventKind::WealthPaid(_))),
        // v3.2 Task 3
        Act::PostJob { .. } | Act::AwardJob { .. } | Act::CancelJob { .. } => {
            today.iter().filter(by_passed).any(|e| {
                matches!(
                    e.body,
                    EventKind::JobPosted(_) | EventKind::JobAwarded(_) | EventKind::JobCancelled(_)
                )
            })
        }
        // v4 Task 2: an offer, an opening, or a closing caused by the pass.
        Act::OpenTies { .. } | Act::CloseTies { .. } => today.iter().filter(by_passed).any(|e| {
            matches!(
                e.body,
                EventKind::TiesOffered(_) | EventKind::TiesOpened(_) | EventKind::TiesClosed(_)
            )
        }),
        // v4 Task 3: the treasury halves caused by the pass.
        Act::PayRoom { .. } => today
            .iter()
            .filter(by_passed)
            .any(|e| matches!(e.body, EventKind::WealthPaid(_))),
        // v4 Task 5: the promise caused by the pass.
        Act::Endow { .. } => today
            .iter()
            .filter(by_passed)
            .any(|e| matches!(e.body, EventKind::FoundingEndowed(_))),
        // v4 Task 4: an offer or an agreement caused by the pass.
        Act::Merge { .. } => today.iter().filter(by_passed).any(|e| {
            matches!(
                e.body,
                EventKind::MergeOffered(_) | EventKind::MergeAgreed(_)
            )
        }),
    }
}

// v3 Task 8
/// The vote whose `act.passed` is `passed`, from `today`'s rows.
fn vote_of(today: &[Event], passed: &EventId) -> Option<VoteId> {
    today.iter().find_map(|e| match &e.body {
        EventKind::ActPassed(p) if e.id == *passed => Some(p.vote_id.clone()),
        _ => None,
    })
}

fn reject(
    engine: &mut Engine,
    vote_id: &VoteId,
    reason: String,
    cause: &EventId,
) -> Result<(), EngineError> {
    engine.append(
        engine
            .event_now(
                Actor::system(ACTS_ACTOR),
                EventKind::ActRejected(ActRejected {
                    vote_id: vote_id.clone(),
                    reason,
                }),
            )
            .caused_by(cause.clone()),
    )?;
    Ok(())
}

/// The outcome of a closed act vote, caused by its `vote.closed`. Does
/// nothing for a vote that is not an act's.
pub(crate) fn close(
    engine: &mut Engine,
    vote: &OpenVote,
    tally: &Tally,
    closed: &EventId,
) -> Result<(), EngineError> {
    let Some((act, proposer)) = proposal_of(engine, &vote.vote_id)? else {
        return Ok(());
    };
    conclude(engine, &vote.vote_id, &act, &proposer, tally, closed, None)
}

fn tally_reason(t: &Tally) -> String {
    format!(
        "the vote failed: yes {}, no {}, abstain {} of {} living",
        t.yes, t.no, t.abstain, t.total
    )
}

/// The idempotent end of an act vote: records the outcome and effect that
/// the log lacks. `passed` is the vote's own `act.passed`, when present.
fn conclude(
    engine: &mut Engine,
    vote_id: &VoteId,
    act: &Act,
    proposer: &PersonaId,
    tally: &Tally,
    closed: &EventId,
    passed: Option<&EventId>,
) -> Result<(), EngineError> {
    if !tally.passed {
        return reject(engine, vote_id, tally_reason(tally), closed);
    }
    let passed_id = match passed {
        Some(id) => id.clone(),
        None => {
            engine
                .append(
                    engine
                        .event_now(
                            Actor::system(ACTS_ACTOR),
                            EventKind::ActPassed(ActPassed {
                                vote_id: vote_id.clone(),
                            }),
                        )
                        .caused_by(closed.clone()),
                )?
                .id
        }
    };
    // Checked again against the room as it is now.
    if let Err(reason) = check(engine, act, proposer)? {
        return reject(engine, vote_id, reason, &passed_id);
    }
    apply(engine, vote_id, act, proposer, &passed_id)
}

/// Finishes what a stopped process left (crash or kill between a vote's
/// close, its `act.passed` and its effect). Cheap when nothing is pending.
pub(crate) fn settle(engine: &mut Engine) -> Result<(), EngineError> {
    if !engine.society.wealth {
        return Ok(());
    }
    let room = engine.room_id.clone();
    let events = engine
        .store
        .lock()
        .society_events(&["act.proposed", "act.passed", "act.rejected"], Some(&room))?;
    let mut proposed: Vec<(ActProposed, PersonaId)> = vec![];
    let mut passed: Vec<(VoteId, EventId, Option<u32>)> = vec![];
    let mut rejected: BTreeSet<VoteId> = BTreeSet::new();
    for e in events {
        match e.body {
            EventKind::ActProposed(p) => proposed.push((p, PersonaId::new(e.actor.id))),
            EventKind::ActPassed(p) => passed.push((p.vote_id, e.id, e.day)),
            EventKind::ActRejected(r) => {
                rejected.insert(r.vote_id);
            }
            _ => {}
        }
    }
    let open: BTreeSet<VoteId> = engine
        .store
        .lock()
        .open_votes(&room)?
        .into_iter()
        .map(|v| v.vote_id)
        .collect();
    let mut closed_events: Option<Vec<Event>> = None;
    let mut today: Option<Vec<Event>> = None;
    for (p, who) in proposed {
        if rejected.contains(&p.vote_id) || open.contains(&p.vote_id) {
            continue;
        }
        let pass = passed.iter().find(|(v, _, _)| *v == p.vote_id);
        match pass {
            // Closed with no outcome: finish it from its `vote.closed`.
            None => {
                let all = match &closed_events {
                    Some(c) => c,
                    None => closed_events.insert(
                        engine
                            .store
                            .lock()
                            .society_events(&["vote.closed"], Some(&room))?,
                    ),
                };
                let found = all.iter().find_map(|e| match &e.body {
                    EventKind::VoteClosed(c) if c.vote_id == p.vote_id => Some((c, e.id.clone())),
                    _ => None,
                });
                let Some((c, closed)) = found else { continue };
                let tally = Tally {
                    passed: c.passed,
                    yes: c.yes,
                    no: c.no,
                    abstain: c.abstain,
                    total: c.yes + c.no + c.abstain,
                };
                conclude(engine, &p.vote_id, &p.act, &who, &tally, &closed, None)?;
            }
            // Passed today with no effect yet: carry it out.
            Some((_, passed_id, day)) if *day == Some(engine.day) => {
                let rows = match &today {
                    Some(t) => t,
                    None => today.insert(engine.store.lock().events_on_day(
                        &room,
                        &[
                            "wealth.taxed",
                            "wealth.fined",
                            "wealth.paid",
                            "petition.admitted", // v3 Task 7
                            "envoy.sent",        // v3 Task 8
                            "act.passed",        // v3 Task 8
                            "job.posted",        // v3.2 Task 3
                            "job.awarded",
                            "job.cancelled",
                            "ties.offered", // v4 Task 2
                            "ties.opened",
                            "ties.closed",
                            "founding.endowed", // v4 Task 5
                            "merge.offered",    // v4 Task 4
                            "merge.agreed",
                        ],
                        engine.day,
                    )?),
                };
                // v3 Task 8 fix round 1
                let awaiting = match &p.act {
                    Act::SendEnvoy { persona, .. } => {
                        crate::envoys::awaiting_consent(engine, &p.vote_id, &who, persona)?
                    }
                    _ => false,
                };
                if effected(&p.act, rows, passed_id, awaiting) {
                    continue;
                }
                let tally = Tally {
                    passed: true,
                    yes: 0,
                    no: 0,
                    abstain: 0,
                    total: 0,
                };
                conclude(
                    engine,
                    &p.vote_id,
                    &p.act,
                    &who,
                    &tally,
                    passed_id,
                    Some(passed_id),
                )?;
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// The vote line of an open act vote.
pub(crate) fn vote_text(
    engine: &Engine,
    act: &Act,
    proposer: &PersonaId,
) -> Result<String, EngineError> {
    let name = |id: &PersonaId| -> Result<String, EngineError> {
        Ok(one_line(&cap(
            &resident(engine, id)?.unwrap_or_else(|| id.to_string())
        )))
    };
    let what = match act {
        Act::Tax { rate, from, to } => format!(
            "a tax of {}% on {}, {}",
            (rate.get() * 100.0).round(),
            match from {
                TaxBase::Income => "income",
                TaxBase::Wealth => "wealth",
            },
            match to {
                TaxTo::Treasury => "to the treasury",
                TaxTo::EqualShares => "shared equally",
            }
        ),
        Act::Fine {
            persona,
            amount,
            reason,
        } => format!(
            "fining {} {amount} coins: {}",
            name(persona)?,
            one_line(&cap(reason))
        ),
        Act::SpendTreasury { to, amount, reason } => format!(
            "paying {} {amount} coins from the treasury: {}",
            name(to)?,
            one_line(&cap(reason))
        ),
        // v3 Task 8: the brief's fixed copy.
        Act::SendEnvoy { persona, to_room } => {
            format!("sending {} as an envoy to {}", name(persona)?, to_room)
        }
        Act::Admit { petition } => format!("admitting petition {}", one_line(&cap(petition))),
        Act::InviteNewcomer {} => "inviting one newcomer to live in the room".to_owned(), // v3.1 Task 2
        // v3.2 Task 3
        Act::PostJob { title, price } => format!(
            "posting a job paying {price} coins from the treasury: {}",
            one_line(&cap(title))
        ),
        Act::AwardJob { job, to } => format!(
            "awarding job {} to {} (paid from the treasury)",
            one_line(&cap(job)),
            name(to)?
        ),
        Act::CancelJob { job } => format!("cancelling job {}", one_line(&cap(job))),
        // v4 Task 1: worded by Tasks 2-5.
        Act::OpenTies { room } => format!("offering ties to {room}"),
        Act::CloseTies { room } => format!("closing ties with {room}"),
        // v4 Task 3
        Act::PayRoom {
            room,
            amount,
            reason,
        } => format!(
            "paying {room}'s treasury {amount} coins from this treasury: {}",
            one_line(&cap(reason))
        ),
        Act::Merge { room } => format!("merging with {room}"),
        // v4 Task 7 (design §12): when and how much the promise pays.
        Act::Endow { founding, amount } => format!(
            "endowing founding {} with {amount} coins from the treasury, paid if it is founded \
             (at most what the treasury holds then)",
            one_line(&cap(founding))
        ),
    };
    Ok(format!("{proposer} proposes {what}"))
}
