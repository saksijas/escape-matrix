//! v2.1 Task 3 (design v2.1 A7, §2 walls): room norms.
//!
//! The room writes, amends and repeals its own free-text norms by vote.
//! Norms are a constitution the personas author; they bind only socially.
//! **No code reads a norm's text for a decision**: it is recorded, voted
//! on, listed in prompts and told to the chronicler, nothing else.
//!
//! - [`propose`]: a `propose_norm` the gateway let through (the gateway
//!   checked the form and records any structural reach past a norm as an
//!   escape attempt). At most one proposal per persona per sim day (a
//!   second is clamped, nothing recorded); an amendment or repeal must
//!   name a norm in force (else a plain failure, nothing recorded).
//!   Records `norm.proposed` (the persona's act) and the `vote.called` its
//!   `proposal_id` names: the proposal's id is its vote's id. The vote is
//!   the rules' vote: same ballots, `vote` tool, majority and timing.
//! - [`close`]: when that vote closes, `norm.passed` (a new norm at v1, or
//!   the next version of the norm it replaces), `norm.repealed`, or
//!   `norm.rejected` (the vote failed, or the norm it amends or repeals
//!   changed since it was proposed).
//! - [`prompt_lines`]: the norms in force, for every turn prompt.

use room_core::event::Actor;
use room_core::id::{EventId, VoteId, prefix};
use room_core::kinds::{
    EventKind, NormPassed, NormProposed, NormRejected, NormRepealed, ToolOutcome, VoteCalled,
};
use room_store::{NormProposal, OpenVote};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::prompt::{NormLine, cap, one_line};
use crate::votes::{CHAIR_ACTOR, CallSite};

/// The actor of `norm.passed` / `norm.repealed` / `norm.rejected`.
pub const NORMS_ACTOR: &str = "norms";

fn message(text: String) -> Value {
    json!({ "message": text })
}

fn arg(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

/// A deferred `propose_norm`: the `tool.result` outcome and value.
pub(crate) fn propose(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    let (text, replaces, repeal) = (
        arg(args, "text"),
        arg(args, "replaces"),
        arg(args, "repeal"),
    );
    let today = engine
        .store
        .lock()
        .norm_proposals_by(&engine.room_id, site.persona, engine.day)?;
    if today >= 1 {
        return Ok((
            ToolOutcome::Clamped,
            message(
                "You can propose one norm a day and have already proposed today's, so this one \
                 was not proposed. You can propose it tomorrow, or say it in the room now."
                    .to_owned(),
            ),
        ));
    }
    if let Some(target) = replaces.as_ref().or(repeal.as_ref()) {
        let state = engine.store.lock().norm_state(&engine.room_id, target)?;
        let refused = match state {
            None => Some(format!(
                "There is no norm {}; nothing was proposed. {}",
                one_line(target),
                in_force(engine)?
            )),
            Some(s) if s.repealed => Some(format!(
                "Norm {} was repealed, so it cannot be replaced or repealed; nothing was \
                 proposed. To bring it back, propose it as a new norm with text.",
                one_line(target)
            )),
            Some(_) => None,
        };
        if let Some(text) = refused {
            return Ok((ToolOutcome::Failed, message(text)));
        }
    }
    let vote_id = VoteId::new(engine.ids().next_id(prefix::VOTE));
    let proposed = engine.append(
        engine
            .event_now(
                site.actor.clone(),
                EventKind::NormProposed(NormProposed {
                    proposal_id: vote_id.clone(),
                    persona_id: site.persona.clone(),
                    text,
                    replaces,
                    repeal,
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
                "Vote {vote_id} is open on your norm proposal. Everyone living votes on their \
                 next turn; it passes if more than half of the living vote yes."
            ),
            "vote_id": vote_id,
        }),
    ))
}

/// "Norms in force: …" or "No norm is in force.", for a refusal.
fn in_force(engine: &Engine) -> Result<String, EngineError> {
    let ids: Vec<String> = engine
        .store
        .lock()
        .active_norms(&engine.room_id)?
        .into_iter()
        .map(|n| n.norm_id)
        .collect();
    Ok(if ids.is_empty() {
        "No norm is in force.".to_owned()
    } else {
        format!("Norms in force: {}.", ids.join(", "))
    })
}

/// The tally of a closed vote, for its outcome.
pub(crate) struct Tally {
    pub passed: bool,
    pub yes: u32,
    pub no: u32,
    pub abstain: u32,
    pub total: u32,
}

/// The outcome of a closed norm vote, caused by its `vote.closed`. Does
/// nothing for a vote that is not a norm proposal's.
pub(crate) fn close(
    engine: &mut Engine,
    vote: &OpenVote,
    tally: &Tally,
    closed: &EventId,
) -> Result<(), EngineError> {
    let Some(p) = engine
        .store
        .lock()
        .norm_proposal(&engine.room_id, &vote.vote_id)?
    else {
        return Ok(());
    };
    let reject = |reason: String| {
        EventKind::NormRejected(NormRejected {
            proposal_id: p.proposal_id.clone(),
            reason,
        })
    };
    let body = if !tally.passed {
        reject(format!(
            "the vote failed: yes {}, no {}, abstain {} of {} living",
            tally.yes, tally.no, tally.abstain, tally.total
        ))
    } else {
        outcome(engine, &p)?.unwrap_or_else(|| {
            reject(format!(
                "norm {} changed after this proposal, so it no longer says what the room \
                 voted on",
                p.replaces.as_deref().or(p.repeal.as_deref()).unwrap_or("?")
            ))
        })
    };
    engine.append(
        engine
            .event_now(Actor::system(NORMS_ACTOR), body)
            .caused_by(closed.clone()),
    )?;
    Ok(())
}

/// What a passed proposal makes: `None` when the norm it amends or
/// repeals changed (or was repealed) after it was proposed.
fn outcome(engine: &Engine, p: &NormProposal) -> Result<Option<EventKind>, EngineError> {
    let by = p.persona_id.clone();
    let proposal_id = p.proposal_id.clone();
    if let Some(target) = p.replaces.as_ref().or(p.repeal.as_ref()) {
        let state = engine.store.lock().norm_state(&engine.room_id, target)?;
        let Some(state) = state.filter(|s| !s.repealed && s.last_seq < p.seq) else {
            return Ok(None);
        };
        return Ok(Some(if p.repeal.is_some() {
            EventKind::NormRepealed(NormRepealed {
                norm_id: target.clone(),
                by,
                proposal_id,
            })
        } else {
            EventKind::NormPassed(NormPassed {
                norm_id: target.clone(),
                version: state.version + 1,
                text: p.text.clone().unwrap_or_default(),
                by,
                proposal_id,
            })
        }));
    }
    Ok(Some(EventKind::NormPassed(NormPassed {
        norm_id: engine.ids().next_id(prefix::NORM),
        version: 1,
        text: p.text.clone().unwrap_or_default(),
        by,
        proposal_id,
    })))
}

/// What an open norm vote is on, for the open-votes list: the proposer
/// and the target norm only (fix round 1). The proposed text goes in the
/// prompt's proposals block, inside the norms delimiters, so it cannot add
/// words to this line.
pub(crate) fn vote_text(p: &NormProposal) -> String {
    let who = p.persona_id.as_str();
    let id = |s: &str| one_line(&cap(s));
    match (&p.replaces, &p.repeal) {
        (_, Some(n)) => format!("{who} proposes repealing norm {}", id(n)),
        (Some(n), None) => format!(
            "{who} proposes a new wording of norm {} (its text is under Norm proposals)",
            id(n)
        ),
        (None, None) => format!("{who} proposes a new norm (its text is under Norm proposals)"),
    }
}

/// The norm proposal behind open vote `vote`, if it is one.
pub(crate) fn proposal_of(
    engine: &Engine,
    vote: &VoteId,
) -> Result<Option<NormProposal>, EngineError> {
    Ok(engine.store.lock().norm_proposal(&engine.room_id, vote)?)
}

/// The norms in force, as a turn prompt lists them.
pub fn prompt_lines(engine: &Engine) -> Result<Vec<NormLine>, EngineError> {
    Ok(engine
        .store
        .lock()
        .active_norms(&engine.room_id)?
        .into_iter()
        .map(|n| NormLine {
            author_name: n.by_name.unwrap_or_else(|| n.by.to_string()),
            author: n.by,
            norm_id: n.norm_id,
            version: n.version,
            text: n.text,
        })
        .collect())
}
