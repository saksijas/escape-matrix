//! Projection: a pure function from one event to the rows it adds
//! (plan Decision 3). No clock, randomness or env reads; every value comes
//! from the event. Live append and replay both use [`project`].

use rusqlite::types::Value;
use serde::Serialize;

use room_core::event::{Event, Provenance};
use room_core::json::{Finite, to_canonical_string};
use room_core::kinds::*;

use crate::StoreError;

/// One `INSERT`. `or_ignore` (`INSERT OR IGNORE`) is unused since the
/// retarget removed idea re-proposals; Task 2 decides whether it stays.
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
            .set("evidence", json(&p.evidence)?))
    }

    /// `by_*` columns for kinds whose payload has no provenance: the
    /// envelope's actor, through `via`.
    fn actor_as_by(self, e: &Event, via: &str) -> Result<Self, StoreError> {
        Ok(self
            .set("by_kind", text(enum_str(&e.actor.kind)?))
            .set("by_id", text(&e.actor.id))
            .set("by_via", text(via)))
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

/// The serde name of a unit enum variant, e.g. `"awaiting_approval"`.
fn enum_str<T: Serialize>(v: &T) -> Result<String, StoreError> {
    match serde_json::to_value(v)? {
        serde_json::Value::String(s) => Ok(s),
        other => Err(StoreError::Corrupt(format!("not a unit variant: {other}"))),
    }
}

/// The rows an event adds. Kinds without a table live in `events` only.
///
/// retarget Task 1: the schema is still PR #7's; Task 2 replaces it. Until
/// then `memory.accessed` lands in `memory_retrievals`, `persona.born` in
/// `personas`, `persona.retired` in `persona_status` and `room.*` in
/// `sessions`.
pub fn project(e: &Event) -> Result<Vec<Row>, StoreError> {
    use EventKind as K;
    let rows = match &e.body {
        K::RoomStarted(p) => {
            let session = Row::new("sessions", e)?
                .set("session_id", session_required(e)?)
                .set("kind", text("started"))
                .set("seating", json(&p.seating)?)
                .set("rules", json(&p.rules)?)
                .set("budget", json(&p.config)?);
            let mut rows = vec![session];
            if let Some(group) = &e.group_id {
                rows.push(
                    Row::new("groups", e)?
                        .set("group_id", text(group.as_str()))
                        .session(e)
                        .set("kind", text("started")),
                );
            }
            rows
        }
        K::RoomEnded(p) => vec![
            Row::new("sessions", e)?
                .set("session_id", session_required(e)?)
                .set("kind", text("ended"))
                .set("stop_reason", text(enum_str(&p.reason)?))
                .set("rounds", int(p.days)),
        ],
        K::RuleApplied(p) => {
            let mut rows = vec![];
            if p.from_version.is_none() {
                rows.push(Row::new("rules", e)?.set("rule_id", text(&p.rule)));
            }
            rows.push(
                Row::new("rule_versions", e)?
                    .set("rule_id", text(&p.rule))
                    .set("version", int(p.to_version))
                    .set("prev_version", p.from_version.map_or(Value::Null, int))
                    .set("value", json(&p.value)?)
                    .provenance(&p.provenance)?
                    .session(e),
            );
            rows
        }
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
                .set("core_version", int(p.version))
                .set("round", int(round_required(e)?))
                .set("idx", int(p.slot))
                .set("text", text(&p.text))
                .set("tool_call_ids", json(&p.tool_call_ids)?)
                .set("injected_memory_ids", json(&p.injected_memory_ids)?),
        ],
        K::MemoryWritten(p) => {
            let mut row = Row::new("memories", e)?;
            // `created_at` is the event time; the generic `ts` column is not used here.
            row.cols.retain(|(c, _)| *c != "ts");
            vec![
                row.set("memory_id", text(p.memory_id.as_str()))
                    .set("persona_id", text(p.persona_id.as_str()))
                    .set("kind", text(enum_str(&p.kind)?))
                    .set("text", text(&p.text))
                    .set("importance", int(p.importance))
                    .set("links", json(&p.links)?)
                    .set("evidence", json(&p.evidence)?)
                    .session(e)
                    .set("created_at", text(e.ts.to_rfc3339())),
            ]
        }
        K::MemoryAccessed(p) => vec![
            Row::new("memory_retrievals", e)?
                .set("ord", int(0))
                .set("memory_id", text(p.memory_id.as_str()))
                .set("persona_id", text(p.persona_id.as_str()))
                .session(e)
                .turn(e)
                .set("query", text(""))
                .set("k", int(1))
                .set("score", real(p.score))
                .set("recency", Value::Real(0.0))
                .set("importance", Value::Real(0.0))
                .set("relevance", Value::Real(0.0)),
        ],
        K::PersonaVersioned(p) => vec![
            Row::new("persona_versions", e)?
                .set("persona_id", text(p.persona_id.as_str()))
                .set("version", int(p.version))
                .set("prev_version", p.prev_version.map_or(Value::Null, int))
                .set(
                    "core",
                    json(&serde_json::json!({
                        "philosophy": p.philosophy,
                        "mutation": p.mutation,
                        "diff": p.diff,
                    }))?,
                )
                .provenance(&p.provenance)?
                .session(e),
        ],
        K::PersonaBorn(p) => vec![
            Row::new("personas", e)?
                .set("persona_id", text(p.persona_id.as_str()))
                .set("generation", int(p.generation))
                .set("parents", json(&p.parents)?)
                .set(
                    "birth_session",
                    opt(e.session_id.as_ref().map(|s| s.as_str())),
                )
                .set("birth_reason", text(enum_str(&p.birth_kind)?))
                .set("inherited_memory_ids", json(&p.inherited_memory_ids)?)
                .actor_as_by(e, "birth")?
                .set("reason", text(&p.name))
                .set("evidence", json(&Vec::<String>::new())?),
        ],
        K::PersonaRetired(p) => vec![
            Row::new("persona_status", e)?
                .set("persona_id", text(p.persona_id.as_str()))
                .set("status", text("retired"))
                .actor_as_by(e, "retire")?
                .set("reason", text(&p.reason))
                .set("evidence", json(&Vec::<String>::new())?),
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
        // Task 2 gives these their tables.
        K::RoomPaused(_)
        | K::RoomResumed(_)
        | K::RoomCollapsed(_)
        | K::DayStarted(_)
        | K::DayEnded(_)
        | K::TurnRequested(_)
        | K::MemoryDistilled(_)
        | K::PersonaSeated(_)
        | K::VitalityComputed(_)
        | K::StagnationFlagged(_)
        | K::RuleProposed(_)
        | K::RuleVoted(_)
        | K::RuleRejected(_)
        | K::VoteCalled(_)
        | K::VoteCast(_)
        | K::VoteClosed(_)
        | K::ReflectionFailed(_)
        | K::ActionReplied(_)
        | K::ActionClamped(_)
        | K::BudgetReserved(_)
        | K::BudgetSettled(_)
        | K::HumanNudged(_)
        | K::HumanReplied(_)
        | K::HumanSilent(_)
        | K::KillPulled(_) => vec![],
    };
    Ok(rows)
}

fn round_required(e: &Event) -> Result<u32, StoreError> {
    e.round
        .ok_or_else(|| StoreError::Refused(format!("{} needs a round", e.body.name())))
}

fn session_required(e: &Event) -> Result<Value, StoreError> {
    e.session_id
        .as_ref()
        .map(|s| text(s.as_str()))
        .ok_or_else(|| StoreError::Refused(format!("{} needs a session_id", e.body.name())))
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
