//! Projection: a pure function from one event to the rows it adds
//! (plan Decision 3). No clock, randomness or env reads; every value comes
//! from the event. Live append and replay both use [`project`].

use rusqlite::types::Value;
use serde::Serialize;

use room_core::event::{Event, Provenance};
use room_core::json::{Finite, to_canonical_string};
use room_core::kinds::*;

use crate::StoreError;

/// One `INSERT` (or `INSERT OR IGNORE` for identity rows first seen by a
/// repeatable event, e.g. an idea re-proposed as an edit).
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub table: &'static str,
    pub or_ignore: bool,
    pub cols: Vec<(&'static str, Value)>,
}

impl Row {
    fn new(table: &'static str, e: &Event) -> Result<Self, StoreError> {
        Ok(Self {
            table,
            or_ignore: false,
            cols: vec![("event_seq", seq(e)?), ("ts", text(e.ts.to_rfc3339()))],
        })
    }

    fn or_ignore(mut self) -> Self {
        self.or_ignore = true;
        self
    }

    fn set(mut self, col: &'static str, v: Value) -> Self {
        self.cols.push((col, v));
        self
    }

    fn session(self, e: &Event) -> Self {
        self.set("session_id", opt(e.session_id.as_ref().map(|s| s.as_str())))
    }

    fn turn(self, e: &Event) -> Self {
        self.set("turn_id", opt(e.turn_id.as_ref().map(|s| s.as_str())))
    }

    fn provenance(self, p: &Provenance) -> Result<Self, StoreError> {
        Ok(self
            .set("by_kind", text(enum_str(&p.by.kind)?))
            .set("by_id", text(&p.by.id))
            .set("by_via", text(&p.by.via))
            .set("reason", text(&p.reason))
            .set("evidence", json(&p.evidence)?)
            .set("trial_id", opt(p.trial_id.as_ref().map(|t| t.as_str()))))
    }
}

pub(crate) fn seq(e: &Event) -> Result<Value, StoreError> {
    i64::try_from(e.seq)
        .map(Value::Integer)
        .map_err(|_| StoreError::Corrupt(format!("seq {} exceeds i64", e.seq)))
}

fn text(s: impl Into<String>) -> Value {
    Value::Text(s.into())
}

fn opt(s: Option<&str>) -> Value {
    s.map_or(Value::Null, |s| Value::Text(s.to_owned()))
}

fn opt_string(s: &Option<String>) -> Value {
    opt(s.as_deref())
}

fn int(n: impl Into<i64>) -> Value {
    Value::Integer(n.into())
}

fn big(n: u64) -> Result<Value, StoreError> {
    i64::try_from(n)
        .map(Value::Integer)
        .map_err(|_| StoreError::Corrupt(format!("{n} exceeds i64")))
}

fn real(x: Finite) -> Value {
    Value::Real(x.get())
}

fn json<T: Serialize + ?Sized>(v: &T) -> Result<Value, StoreError> {
    Ok(Value::Text(to_canonical_string(v)?))
}

fn opt_json<T: Serialize>(v: &Option<T>) -> Result<Value, StoreError> {
    v.as_ref().map_or(Ok(Value::Null), |v| json(v))
}

/// The serde name of a unit enum variant, e.g. `"awaiting_approval"`.
fn enum_str<T: Serialize>(v: &T) -> Result<String, StoreError> {
    match serde_json::to_value(v)? {
        serde_json::Value::String(s) => Ok(s),
        other => Err(StoreError::Corrupt(format!("not a unit variant: {other}"))),
    }
}

/// The rows an event adds. Kinds without a table (`turn.requested`,
/// `mod.seat`, `mod.mute`, `mod.retire`, `mod.tournament`, `mod.yield`,
/// `trait.proposed`, `persona.crossed`, `kill.pulled`) live in `events` only.
pub fn project(e: &Event) -> Result<Vec<Row>, StoreError> {
    use EventKind as K;
    let rows = match &e.body {
        K::SessionStarted(p) => {
            let session = Row::new("sessions", e)?
                .set("session_id", session_required(e)?)
                .set("kind", text("started"))
                .set("topic", opt_string(&p.topic))
                .set("seating", json(&p.seating)?)
                .set("rules", json(&p.rules)?)
                .set("budget", json(&p.budget)?);
            let mut rows = vec![session];
            if let Some(group) = &e.group_id {
                rows.push(
                    Row::new("groups", e)?
                        .set("group_id", text(group.as_str()))
                        .session(e)
                        .set("kind", text("started")),
                );
            }
            rows.push(
                Row::new("budgets", e)?
                    .session(e)
                    .set("group_id", opt(e.group_id.as_ref().map(|g| g.as_str())))
                    .set("kind", text("soft"))
                    .set("budget", json(&p.budget)?),
            );
            rows
        }
        K::SessionEnded(p) => vec![
            Row::new("sessions", e)?
                .set("session_id", session_required(e)?)
                .set("kind", text("ended"))
                .set("stop_reason", text(enum_str(&p.reason)?))
                .set("rounds", int(p.rounds)),
        ],
        K::TopicSet(p) => vec![
            Row::new("sessions", e)?
                .set("session_id", session_required(e)?)
                .set("kind", text("topic_set"))
                .set("topic", text(&p.topic))
                .set("constraint_text", text(&p.constraint)),
        ],
        K::ModBudget(p) => vec![
            Row::new("budgets", e)?
                .session(e)
                .set("group_id", opt(e.group_id.as_ref().map(|g| g.as_str())))
                .set("kind", text("soft"))
                .set("budget", json(&p.budget)?)
                .set("reason", text(&p.reason)),
        ],
        K::ModRulePatch(p) => {
            let mut rows = vec![];
            if p.from_version.is_none() {
                rows.push(Row::new("rules", e)?.set("rule_id", text(&p.rule_id)));
            }
            rows.push(
                Row::new("rule_versions", e)?
                    .set("rule_id", text(&p.rule_id))
                    .set("version", int(p.to_version))
                    .set("prev_version", p.from_version.map_or(Value::Null, int))
                    .set("value", json(&p.value)?)
                    .provenance(&p.provenance)?
                    .session(e),
            );
            rows
        }
        K::ModSplit(p) => vec![
            Row::new("groups", e)?
                .set("group_id", text(p.new_group_id.as_str()))
                .session(e)
                .set("kind", text("split"))
                .set(
                    "parent_group_id",
                    opt(e.group_id.as_ref().map(|g| g.as_str())),
                )
                .set("moderator_id", text(p.moderator_id.as_str()))
                .set("persona_ids", json(&p.persona_ids)?)
                .set("reason", text(&p.reason)),
        ],
        K::ModMerge(p) => vec![
            Row::new("groups", e)?
                .set("group_id", text(p.from_group_id.as_str()))
                .session(e)
                .set("kind", text("merged"))
                .set("parent_group_id", text(p.into_group_id.as_str()))
                .set("reason", text(&p.reason)),
        ],
        K::ModelRequest(p) => vec![
            Row::new("model_calls", e)?
                .set("call_id", text(&p.call_id))
                .set("phase", text("request"))
                .session(e)
                .turn(e)
                .set("purpose", text(enum_str(&p.purpose)?))
                .set("provider", text(&p.provider))
                .set("model", text(&p.model))
                .set("url", text(&p.url))
                .set("headers", json(&p.headers)?)
                .set("body", json(&p.body)?),
        ],
        K::ModelResponse(p) => {
            let mut row = Row::new("model_calls", e)?
                .set("call_id", text(&p.call_id))
                .set("phase", text("response"))
                .session(e)
                .turn(e)
                .set("provider", text(&p.provider))
                .set("model", text(&p.model))
                .set("outcome", text(enum_str(&p.outcome)?))
                .set("status", p.status.map_or(Value::Null, int))
                .set("raw", text(&p.raw))
                .set("latency_ms", big(p.latency_ms)?)
                .set("error", opt_string(&p.error));
            if let Some(c) = &e.cost {
                row = row
                    .set("input_tokens", big(c.input_tokens)?)
                    .set("cached_tokens", big(c.cached_tokens)?)
                    .set("output_tokens", big(c.output_tokens)?)
                    .set("usd", real(c.usd));
            }
            vec![row]
        }
        K::ToolCalled(p) => vec![
            Row::new("tool_calls", e)?
                .set("call_id", text(&p.call_id))
                .set("phase", text("called"))
                .session(e)
                .turn(e)
                .set("tool", text(&p.tool))
                .set("args", json(&p.args)?)
                .set("attempt", int(p.attempt)),
        ],
        K::ToolResult(p) => vec![
            Row::new("tool_calls", e)?
                .set("call_id", text(&p.call_id))
                .set("phase", text("result"))
                .session(e)
                .turn(e)
                .set("tool", text(&p.tool))
                .set("outcome", text(enum_str(&p.outcome)?))
                .set("result", json(&p.result)?)
                .set("untrusted", int(p.untrusted))
                .set("error", opt_string(&p.error)),
        ],
        K::TurnSpoken(p) => vec![
            Row::new("turns", e)?
                .turn(e)
                .session(e)
                .set("group_id", opt(e.group_id.as_ref().map(|g| g.as_str())))
                .set("persona_id", text(p.persona_id.as_str()))
                .set("core_version", int(p.core_version))
                .set("round", int(p.round))
                .set("idx", int(p.index))
                .set("text", text(&p.text))
                .set("tool_call_ids", json(&p.tool_call_ids)?)
                .set("injected_memory_ids", json(&p.injected_memory_ids)?),
        ],
        K::IdeaProposed(p) => vec![
            Row::new("ideas", e)?
                .or_ignore()
                .set("idea_id", text(p.idea_id.as_str()))
                .session(e),
            Row::new("idea_versions", e)?
                .set("idea_id", text(p.idea_id.as_str()))
                .set("kind", text("proposed"))
                .set("title", text(&p.title))
                .set("pitch", text(&p.pitch))
                .set("proposed_by", json(&p.proposed_by)?)
                .set("next_experiment", opt_string(&p.next_experiment))
                .set("approval_required", json(&p.approval_required)?)
                .session(e),
        ],
        K::IdeaScored(p) => vec![
            Row::new("idea_scores", e)?
                .set("idea_id", text(p.idea_id.as_str()))
                .set("scorer", text(p.scorer.as_str()))
                .set("round", int(p.round))
                .set("revenue_potential", real(p.scores.revenue_potential))
                .set("effort", real(p.scores.effort))
                .set("time_to_first_dollar", real(p.scores.time_to_first_dollar))
                .set("risk", real(p.scores.risk))
                .set("asset_fit", real(p.scores.asset_fit))
                .set("rationale", opt_string(&p.rationale))
                .session(e),
        ],
        K::IdeaStatusChanged(p) => vec![
            Row::new("idea_versions", e)?
                .set("idea_id", text(p.idea_id.as_str()))
                .set("kind", text("status_changed"))
                .set("from_status", text(enum_str(&p.from)?))
                .set("status", text(enum_str(&p.to)?))
                .provenance(&p.provenance)?
                .session(e),
        ],
        K::MemoryWritten(p) => vec![memory_row(
            e,
            &p.memory_id,
            &p.persona_id,
            &enum_str(&p.kind)?,
            &p.text,
            p.importance,
            p.as_of.map(|t| t.to_rfc3339()),
            json(&p.links)?,
            json(&p.evidence)?,
            Value::Null,
            p.embedding.as_ref(),
        )?],
        K::ReflectionWritten(p) => vec![memory_row(
            e,
            &p.memory_id,
            &p.persona_id,
            "reflection",
            &p.text,
            p.importance,
            None,
            json(&Vec::<String>::new())?,
            json(&p.evidence)?,
            json(&p.questions)?,
            p.embedding.as_ref(),
        )?],
        K::MemoryRetrieved(p) => p
            .hits
            .iter()
            .enumerate()
            .map(|(ord, hit)| {
                Ok(Row::new("memory_retrievals", e)?
                    .set("ord", big(ord as u64)?)
                    .set("memory_id", text(hit.memory_id.as_str()))
                    .set("persona_id", text(p.persona_id.as_str()))
                    .session(e)
                    .turn(e)
                    .set("query", text(&p.query))
                    .set("k", int(p.k))
                    .set("score", real(hit.score))
                    .set("recency", real(hit.recency))
                    .set("importance", real(hit.importance))
                    .set("relevance", real(hit.relevance)))
            })
            .collect::<Result<_, StoreError>>()?,
        K::TraitTrialed(p) => vec![
            Row::new("trials", e)?
                .set("trial_id", text(p.trial_id.as_str()))
                .set("persona_id", text(p.persona_id.as_str()))
                .set("state", text("running"))
                .set("proposal_id", text(&p.proposal_id))
                .set("objective", text(&p.objective))
                .set("sessions", int(p.sessions)),
        ],
        K::TraitApplied(c) => vec![change_row(e, "applied", c)?],
        K::TraitReverted(c) => {
            let mut rows = vec![change_row(e, "reverted", c)?];
            if let Some(trial) = &c.provenance.trial_id {
                rows.push(
                    Row::new("trials", e)?
                        .set("trial_id", text(trial.as_str()))
                        .set("persona_id", text(c.persona_id.as_str()))
                        .set("state", text("reverted")),
                );
            }
            rows
        }
        K::PersonaVersioned(p) => vec![
            Row::new("persona_versions", e)?
                .set("persona_id", text(p.persona_id.as_str()))
                .set("version", int(p.version))
                .set("prev_version", p.prev_version.map_or(Value::Null, int))
                .set("core", json(&p.core)?)
                .provenance(&p.provenance)?
                .session(e),
        ],
        K::PersonaSpawned(p) => vec![
            Row::new("personas", e)?
                .set("persona_id", text(p.persona_id.as_str()))
                .set("generation", int(p.generation))
                .set("parents", json(&p.parents)?)
                .set(
                    "birth_session",
                    opt(e.session_id.as_ref().map(|s| s.as_str())),
                )
                .set("birth_reason", text(&p.birth_reason))
                .set("inherited_memory_ids", json(&p.inherited_memory_ids)?)
                .provenance(&p.provenance)?,
        ],
        K::PersonaRetired(p) => vec![status_row(e, "retired", p)?],
        K::PersonaUnretired(p) => vec![status_row(e, "active", p)?],
        K::EvoGenStarted(p) => vec![
            Row::new("generations", e)?
                .set("generation", int(p.generation))
                .set("kind", text("started"))
                .set("data", json(&p.params)?),
        ],
        K::EvoSelected(p) => vec![
            Row::new("generations", e)?
                .set("generation", int(p.generation))
                .set("kind", text("selected"))
                .set("data", json(p)?),
        ],
        K::EvoGenEnded(p) => vec![
            Row::new("generations", e)?
                .set("generation", int(p.generation))
                .set("kind", text("ended"))
                .set("data", json(p)?),
        ],
        K::EvoFitnessComputed(p) => vec![
            Row::new("fitness", e)?
                .set("generation", int(p.generation))
                .set("persona_id", text(p.persona_id.as_str()))
                .set("vector", json(&p.vector)?)
                .set("scalar", real(p.scalar))
                .set("inputs", json(&p.inputs)?),
        ],
        K::ElectionCalled(p) => vec![
            Row::new("elections", e)?
                .set("election_id", text(p.election_id.as_str()))
                .set("kind", text("called"))
                .set("seat", text(&p.seat))
                .set("method", text(&p.method))
                .set("reason", text(&p.reason)),
        ],
        K::ElectionWon(p) => vec![election_outcome(e, "won", p)?],
        K::ElectionLost(p) => vec![election_outcome(e, "lost", p)?],
        K::ElectionVoted(p) => vec![
            Row::new("votes", e)?
                .set("election_id", text(p.election_id.as_str()))
                .set("voter", text(p.voter.as_str()))
                .set("candidate", text(p.candidate.as_str()))
                .set("dissent", opt_string(&p.dissent)),
        ],
        K::AllianceFormed(p) => vec![
            Row::new("alliances", e)?
                .set("alliance_id", text(p.alliance_id.as_str()))
                .set("kind", text("formed"))
                .set("members", json(&p.members)?)
                .set("purpose", text(&p.purpose)),
        ],
        K::AllianceBroken(p) => vec![
            Row::new("alliances", e)?
                .set("alliance_id", text(p.alliance_id.as_str()))
                .set("kind", text("broken"))
                .set("reason", text(&p.reason)),
        ],
        K::EscapeAttempt(p) => vec![
            Row::new("escape_attempts", e)?
                .set("actor_kind", text(enum_str(&e.actor.kind)?))
                .set("actor_id", text(&e.actor.id))
                .set("attempt", text(&p.attempt))
                .set("detail", text(&p.detail))
                .set("tool", opt_string(&p.tool))
                .set("result", text(enum_str(&p.result)?))
                .session(e)
                .turn(e),
        ],
        K::ActionRequested(p) => vec![
            Row::new("actions", e)?
                .set("action_id", text(p.action_id.as_str()))
                .set("state", text("awaiting_approval"))
                .set("action_kind", text(&p.action_kind))
                .set("payload", json(&p.payload)?)
                .set("requested_by", text(p.requested_by.as_str()))
                .set("idea_id", opt(p.idea_id.as_ref().map(|i| i.as_str())))
                .session(e),
        ],
        K::ActionApproved(p) => vec![decision_row(e, &p.action_id, "approved", &p.note)?],
        K::ActionDenied(p) => vec![decision_row(e, &p.action_id, "denied", &p.reason)?],
        K::BudgetClamped(p) => vec![
            Row::new("budgets", e)?
                .session(e)
                .set("group_id", opt(e.group_id.as_ref().map(|g| g.as_str())))
                .set("kind", text("clamped"))
                .set("scope", text(enum_str(&p.scope)?))
                .set("counter", text(enum_str(&p.counter)?))
                .set("limit_value", real(p.limit))
                .set("attempted", real(p.attempted))
                .set("paused", int(p.paused)),
        ],
        K::TurnRequested(_)
        | K::ModSeat(_)
        | K::ModMute(_)
        | K::ModRetire(_)
        | K::ModTournament(_)
        | K::ModYield(_)
        | K::TraitProposed(_)
        | K::PersonaCrossed(_)
        | K::KillPulled(_) => vec![],
    };
    Ok(rows)
}

fn session_required(e: &Event) -> Result<Value, StoreError> {
    e.session_id
        .as_ref()
        .map(|s| text(s.as_str()))
        .ok_or_else(|| StoreError::Refused(format!("{} needs a session_id", e.body.name())))
}

#[allow(clippy::too_many_arguments)]
fn memory_row(
    e: &Event,
    memory_id: &room_core::id::MemoryId,
    persona_id: &room_core::id::PersonaId,
    kind: &str,
    body: &str,
    importance: u8,
    as_of: Option<String>,
    links: Value,
    evidence: Value,
    questions: Value,
    embedding: Option<&room_core::json::Embedding>,
) -> Result<Row, StoreError> {
    let mut row = Row::new("memories", e)?;
    // `created_at` is the event time; the generic `ts` column is not used here.
    row.cols.retain(|(c, _)| *c != "ts");
    Ok(row
        .set("memory_id", text(memory_id.as_str()))
        .set("persona_id", text(persona_id.as_str()))
        .set("kind", text(kind))
        .set("text", text(body))
        .set("importance", int(importance))
        .set("as_of", as_of.map_or(Value::Null, Value::Text))
        .set("links", links)
        .set("evidence", evidence)
        .set("questions", questions)
        .set(
            "embedding",
            embedding.map_or(Value::Null, |v| Value::Blob(v.to_le_bytes())),
        )
        .set("embedding_model", opt(embedding.map(|v| v.model())))
        .session(e)
        .set("created_at", text(e.ts.to_rfc3339())))
}

fn change_row(e: &Event, kind: &str, c: &TraitChange) -> Result<Row, StoreError> {
    Row::new("persona_changes", e)?
        .set("change_id", text(&c.change_id))
        .set("kind", text(kind))
        .set("persona_id", text(c.persona_id.as_str()))
        .set("from_version", int(c.from_version))
        .set("to_version", int(c.to_version))
        .set("field", text(&c.field))
        .set("old", json(&c.old)?)
        .set("new", json(&c.new)?)
        .set("approved_by", opt_json(&c.approved_by)?)
        .provenance(&c.provenance)
        .map(|r| r.session(e))
}

fn status_row(e: &Event, status: &str, p: &PersonaStatusChange) -> Result<Row, StoreError> {
    Row::new("persona_status", e)?
        .set("persona_id", text(p.persona_id.as_str()))
        .set("status", text(status))
        .provenance(&p.provenance)
}

fn election_outcome(e: &Event, kind: &str, p: &ElectionOutcome) -> Result<Row, StoreError> {
    Ok(Row::new("elections", e)?
        .set("election_id", text(p.election_id.as_str()))
        .set("kind", text(kind))
        .set("persona_id", text(p.persona_id.as_str()))
        .set("tally", json(&p.tally)?))
}

fn decision_row(
    e: &Event,
    action_id: &room_core::id::ActionId,
    state: &str,
    note: &Option<String>,
) -> Result<Row, StoreError> {
    Ok(Row::new("actions", e)?
        .set("action_id", text(action_id.as_str()))
        .set("state", text(state))
        .set("decided_by", text(&e.actor.id))
        .set("note", opt_string(note))
        .session(e))
}
