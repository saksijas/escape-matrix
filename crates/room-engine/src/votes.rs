//! Votes (design §5.2 "Votes", §5.11; v0 Task 6).
//!
//! A `propose_rule` whose patch fits its rule's schema opens a vote
//! (`rule.proposed` → `vote.called`); one that doesn't is `rule.rejected`
//! and opens nothing. The Moderator's `call_vote` opens a non-binding vote
//! on a question. Every living persona sees open votes in its prompt and
//! may cast one `vote` each. A vote closes once every living persona has
//! cast or had a turn since the call (the turn it was called in does not
//! count); it stays open across the day boundary until then (ruling D10).
//! Missing ballots are abstentions, and it passes with `yes > living / 2`. A passed rule vote applies its patch as the
//! next `rule_versions` row, which the chair reads from the next round.
//! The tally is code.

use room_core::event::{Actor, By, ByKind, Provenance};
use room_core::id::{EventId, PersonaId, TurnId, VoteId, prefix};
use room_core::kinds::{
    Ballot, EventKind, RuleApplied, RuleProposed, RuleRejected, RuleVoted, ToolOutcome, VoteCalled,
    VoteCast, VoteClosed,
};
use room_store::OpenVote;
use room_tools::tools::{CALL_VOTE, PROPOSE_RULE, VOTE, example};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::prompt::{OpenVoteLine, cap};
use crate::rules::validate_room_patch; // v2 Task 2

/// The actor of `vote.called` / `vote.closed`: the chair runs the votes.
pub const CHAIR_ACTOR: &str = "chair";
/// The actor of `rule.rejected` / `rule.applied`.
pub const RULES_ACTOR: &str = "rules";

/// Where a deferred call came from.
pub(crate) struct CallSite<'a> {
    pub persona: &'a PersonaId,
    pub actor: &'a Actor,
    pub turn_id: &'a TurnId,
    /// The `tool.called` event.
    pub called: &'a EventId,
}

fn message(text: String) -> Value {
    json!({ "message": text })
}

/// Runs an in-sandbox tool the gateway deferred (`propose_rule`, `vote`,
/// `call_vote`) and returns its `tool.result` outcome and result; `None`
/// for tools this task does not handle (they stay `deferred`).
pub(crate) fn handle_deferred(
    engine: &mut Engine,
    site: &CallSite<'_>,
    tool: &str,
    args: &Value,
) -> Result<Option<(ToolOutcome, Value)>, EngineError> {
    Ok(Some(match tool {
        PROPOSE_RULE => propose(engine, site, args)?,
        VOTE => cast(engine, site, args)?,
        CALL_VOTE => call_vote(engine, site, args)?,
        _ => return Ok(None),
    }))
}

fn propose(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    // The gateway already checked `rule` is a string and not a wall.
    let rule = args["rule"].as_str().unwrap_or_default().to_owned();
    let why = args["why"].as_str().unwrap_or_default().to_owned();
    let patch = args.get("patch").cloned();
    let checked = match &patch {
        None => Err(format!(
            "propose_rule needs a patch, like {}.",
            example(PROPOSE_RULE)
        )),
        // v2 Task 2: a pool-only rule needs the room to have it.
        Some(p) => validate_room_patch(&engine.store.lock(), &engine.room_id, &rule, p),
    };
    let value = match checked {
        Ok(v) => v,
        Err(reason) => {
            engine.append(
                engine
                    .event_now(
                        Actor::system(RULES_ACTOR),
                        EventKind::RuleRejected(RuleRejected {
                            rule,
                            patch: patch.unwrap_or(Value::Null),
                            reason: reason.clone(),
                        }),
                    )
                    .turn(site.turn_id.clone())
                    .caused_by(site.called.clone()),
            )?;
            return Ok((ToolOutcome::Failed, message(reason)));
        }
    };
    let patch = patch.unwrap_or(Value::Null);
    let vote_id = VoteId::new(engine.ids().next_id(prefix::VOTE));
    let proposed = engine.append(
        engine
            .event_now(
                site.actor.clone(),
                EventKind::RuleProposed(RuleProposed {
                    rule: rule.clone(),
                    patch: patch.clone(),
                    why,
                    vote_id: vote_id.clone(),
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
                    rule: Some(rule.clone()),
                    patch: Some(patch),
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
                "Vote {vote_id} is open on your proposal to set {rule} to {value}. Everyone \
                 living votes in the next beat; it passes if more than half of the living \
                 vote yes, and applies from the beat after it closes."
            ),
            "vote_id": vote_id,
        }),
    ))
}

fn cast(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    let failed = |text: String| Ok((ToolOutcome::Failed, message(text)));
    let (Some(vote_id), Some(choice)) = (args["vote_id"].as_str(), args["choice"].as_str()) else {
        return failed(format!(
            "vote needs a vote_id and a choice, like {}.",
            example(VOTE)
        ));
    };
    let ballot = match choice {
        "yes" => Ballot::Yes,
        "no" => Ballot::No,
        other => return failed(format!("A vote is yes or no, not {other:?}.")),
    };
    let open = engine.store.lock().open_votes(&engine.room_id)?;
    let Some(vote) = open.iter().find(|v| v.vote_id.as_str() == vote_id) else {
        let ids: Vec<&str> = open.iter().map(|v| v.vote_id.as_str()).collect();
        return failed(if ids.is_empty() {
            format!("There is no open vote {vote_id:?}; no vote is open now.")
        } else {
            format!(
                "There is no open vote {vote_id:?}. Open votes: {}.",
                ids.join(", ")
            )
        });
    };
    // v3.2 Task 2: nobody votes on their own work claim.
    if let Some(c) = crate::claims::of_vote(engine, &vote.vote_id)?
        && c.claimant == *site.persona
    {
        return failed(format!(
            "{vote_id} is your own claim; you cannot vote on it, and the vote does not wait for \
             you."
        ));
    }
    let ballots = engine.store.lock().ballots_for(&vote.vote_id)?;
    if ballots.iter().any(|b| &b.voter == site.persona) {
        return failed(format!(
            "You already voted in {vote_id}; a ballot cannot be changed."
        ));
    }
    let vote_id = vote.vote_id.clone();
    engine.append(
        engine
            .event_now(
                site.actor.clone(),
                EventKind::VoteCast(VoteCast {
                    vote_id: vote_id.clone(),
                    voter: site.persona.clone(),
                    ballot,
                    note: args["note"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone()),
    )?;
    Ok((
        ToolOutcome::Ok,
        json!({
            "message": format!("Your {choice} in {vote_id} is counted."),
            "vote_id": vote_id,
        }),
    ))
}

fn call_vote(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    let Some(question) = args["question"].as_str().filter(|q| !q.trim().is_empty()) else {
        return Ok((
            ToolOutcome::Failed,
            message(format!(
                "call_vote needs a question, like {}.",
                example(CALL_VOTE)
            )),
        ));
    };
    let vote_id = VoteId::new(engine.ids().next_id(prefix::VOTE));
    engine.append(
        engine
            .event_now(
                Actor::system(CHAIR_ACTOR),
                EventKind::VoteCalled(VoteCalled {
                    vote_id: vote_id.clone(),
                    rule: None,
                    patch: None,
                    question: Some(question.to_owned()),
                    proposer: site.persona.clone(),
                    non_binding: true,
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone()),
    )?;
    Ok((
        ToolOutcome::Ok,
        json!({
            "message": format!(
                "Vote {vote_id} is open on your question. It is non-binding: the result is \
                 recorded and changes nothing by itself."
            ),
            "vote_id": vote_id,
        }),
    ))
}

/// The room's living persona ids, in seating order.
fn living_ids(engine: &Engine) -> Result<Vec<PersonaId>, EngineError> {
    Ok(engine
        .store
        .lock()
        .living_personas(&engine.room_id)?
        .into_iter()
        .map(|p| p.persona_id)
        .collect())
}

// v3 Task 8 (R10)
/// The room's present residents, in seating order: the living minus those
/// away as envoys. The voters a vote waits for, and its majority's
/// denominator.
pub fn present_ids(engine: &Engine) -> Result<Vec<PersonaId>, EngineError> {
    let mut out = vec![];
    for p in living_ids(engine)? {
        if !crate::envoys::is_away(engine, &p)? {
            out.push(p);
        }
    }
    Ok(out)
}

/// Closes every open vote that every present persona has cast in or had a
/// turn since (called after each turn). Votes span day boundaries (D10).
pub fn close_ready(engine: &mut Engine) -> Result<(), EngineError> {
    crate::acts::settle(engine)?; // v3 Task 4
    crate::claims::settle(engine)?; // v3.2 Task 2
    let present = present_ids(engine)?; // v3 Task 8 (R10)
    let fetched = engine.store.lock().open_votes(&engine.room_id)?;
    for vote in fetched {
        // v3.2 Task 2: a room claim's vote neither waits for nor counts
        // its claimant.
        let living = crate::claims::voters(engine, &vote.vote_id, &present)?;
        // v2.1 Task 7 (A15): asked in a later beat than the call's (the
        // call's own beat did not see it).
        let spoke = engine
            .store
            .lock()
            .spoke_after_beat_of(&engine.room_id, vote.called_seq)?;
        let ballots = engine.store.lock().ballots_for(&vote.vote_id)?;
        let done = living
            .iter()
            .all(|p| spoke.contains(p) || ballots.iter().any(|b| &b.voter == p));
        if done {
            close(engine, &vote, &living)?;
        }
    }
    Ok(())
}

fn close(engine: &mut Engine, vote: &OpenVote, living: &[PersonaId]) -> Result<(), EngineError> {
    let ballots = engine.store.lock().ballots_for(&vote.vote_id)?;
    let counted = |b: &str| {
        ballots
            .iter()
            .filter(|x| x.ballot == b && living.contains(&x.voter))
            .count()
    };
    let n = |c: usize| u32::try_from(c).unwrap_or(u32::MAX);
    let (yes, no) = (n(counted("yes")), n(counted("no")));
    let total = n(living.len());
    let abstain = total.saturating_sub(yes + no);
    let passed = u64::from(yes) * 2 > u64::from(total);
    let closed = engine.append(engine.event_now(
        Actor::system(CHAIR_ACTOR),
        EventKind::VoteClosed(VoteClosed {
            vote_id: vote.vote_id.clone(),
            yes,
            no,
            abstain,
            passed,
        }),
    ))?;
    // v3.2 Task 2: a room work claim's vote.
    if vote.rule.is_none()
        && vote.question.is_none()
        && let Some(c) = crate::claims::of_vote(engine, &vote.vote_id)?
    {
        return crate::claims::close(engine, &c, yes, no, abstain, &closed.id);
    }
    // v2.1 Task 3 (A7): a norm proposal's vote (no rule, no question).
    if vote.rule.is_none() && vote.question.is_none() && !vote.non_binding {
        let tally = crate::norms::Tally {
            passed,
            yes,
            no,
            abstain,
            total,
        };
        // v3 Task 4 (R16): a typed act's vote.
        if engine.society.wealth && crate::acts::proposal_of(engine, &vote.vote_id)?.is_some() {
            return crate::acts::close(engine, vote, &tally, &closed.id);
        }
        return crate::norms::close(engine, vote, &tally, &closed.id);
    }
    let (Some(rule), Some(patch), false) = (&vote.rule, &vote.patch, vote.non_binding) else {
        return Ok(());
    };
    let voted = engine.append(
        engine
            .event_now(
                Actor::system(CHAIR_ACTOR),
                EventKind::RuleVoted(RuleVoted {
                    rule: rule.clone(),
                    vote_id: vote.vote_id.clone(),
                    passed,
                }),
            )
            .caused_by(closed.id),
    )?;
    if !passed {
        return Ok(());
    }
    // Checked again against the room as it is now (D11).
    let checked = validate_room_patch(&engine.store.lock(), &engine.room_id, rule, patch);
    let value = match checked {
        Ok(v) => v,
        Err(reason) => {
            engine.append(
                engine
                    .event_now(
                        Actor::system(RULES_ACTOR),
                        EventKind::RuleRejected(RuleRejected {
                            rule: rule.clone(),
                            patch: patch.clone(),
                            reason,
                        }),
                    )
                    .caused_by(voted.id),
            )?;
            return Ok(());
        }
    };
    let from = engine
        .store
        .lock()
        .current_rule(&engine.room_id, rule)?
        .map(|(v, _)| v);
    let applied = engine.append(
        engine
            .event_now(
                Actor::system(RULES_ACTOR),
                EventKind::RuleApplied(RuleApplied {
                    rule: rule.clone(),
                    from_version: from,
                    to_version: from.map_or(1, |v| v + 1),
                    value,
                    provenance: Provenance {
                        by: By {
                            kind: ByKind::Persona,
                            id: vote.proposer.to_string(),
                            via: "vote".into(),
                        },
                        reason: format!(
                            "passed by vote {}: {yes} yes, {no} no, {abstain} abstain of {total} living",
                            vote.vote_id
                        ),
                        evidence: vec![vote.vote_id.to_string()],
                    },
                }),
            )
            .caused_by(voted.id),
    )?;
    // v0 Task 10 fix round 1: one stagnation window.
    crate::rules::mirror_window(engine, rule, &applied_value(&applied), &applied.id)?;
    Ok(())
}

// v0 Task 10 fix round 1
fn applied_value(e: &room_core::event::Event) -> Value {
    match &e.body {
        EventKind::RuleApplied(r) => r.value.clone(),
        _ => Value::Null,
    }
}

/// The open votes as `persona` sees them in its prompt.
pub fn prompt_lines(
    engine: &Engine,
    persona: &PersonaId,
    before: i64, // v2.1 Task 7: votes called before the beat began
) -> Result<Vec<OpenVoteLine>, EngineError> {
    let mut lines = vec![];
    let fetched = engine.store.lock().open_votes(&engine.room_id)?;
    for vote in fetched.into_iter().filter(|v| v.called_seq < before) {
        // v3.2 Task 2: a room work claim shows the claim.
        if vote.rule.is_none()
            && vote.question.is_none()
            && let Some(c) = crate::claims::of_vote(engine, &vote.vote_id)?
        {
            let mine = engine
                .store
                .lock()
                .ballots_for(&vote.vote_id)?
                .into_iter()
                .find(|b| &b.voter == persona);
            lines.push(OpenVoteLine {
                vote_id: vote.vote_id.to_string(),
                text: crate::claims::vote_text(engine, &c, persona)?,
                norm_text: None,
                your_ballot: mine.map(|b| b.ballot),
            });
            continue;
        }
        // v2.1 Task 3 (A7): a norm vote shows the proposal, uncapped.
        let norm = match (&vote.rule, &vote.question) {
            (None, None) => crate::norms::proposal_of(engine, &vote.vote_id)?,
            _ => None,
        };
        // v3 Task 4 (R16): a typed act shows what it would do.
        let act = match (&vote.rule, &vote.question) {
            (None, None) if norm.is_none() && engine.society.wealth => {
                crate::acts::proposal_of(engine, &vote.vote_id)?
            }
            _ => None,
        };
        let what = match (&vote.rule, &vote.patch, &vote.question) {
            _ if norm.is_some() => String::new(),
            _ if act.is_some() => String::new(), // v3 Task 4
            (Some(rule), Some(patch), _) => {
                let value = patch.get("value").unwrap_or(patch);
                format!("{} proposes setting {rule} to {value}", vote.proposer)
            }
            (_, _, Some(q)) => format!("{} asks (non-binding): {q}", vote.proposer),
            _ => format!("{} called a vote", vote.proposer),
        };
        let mine = engine
            .store
            .lock()
            .ballots_for(&vote.vote_id)?
            .into_iter()
            .find(|b| &b.voter == persona);
        lines.push(OpenVoteLine {
            vote_id: vote.vote_id.to_string(),
            text: if let Some((a, who)) = &act {
                crate::acts::vote_text(engine, a, who)? // v3 Task 4
            } else {
                norm.as_ref()
                    .map_or_else(|| cap(&what), crate::norms::vote_text) // v2.1 Task 3
            },
            norm_text: norm.and_then(|p| p.text), // v2.1 Task 3 fix round 1
            your_ballot: mine.map(|b| b.ballot),
        });
    }
    Ok(lines)
}
