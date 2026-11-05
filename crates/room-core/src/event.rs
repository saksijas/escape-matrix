//! The event envelope (spec §15.2) and the `events.jsonl` line format.

use serde::{Deserialize, Serialize};

use crate::id::{EventId, GroupId, IdGen, SessionId, TurnId, prefix};
use crate::json::{CanonicalError, Finite, to_canonical_vec};
use crate::kinds::EventKind;
use crate::time::{Clock, Timestamp};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    Persona,
    Moderator,
    /// Mustafa, via the CLI.
    Operator,
    /// Non-agent code: gateway, router, budget, kill switch, seeding.
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Actor {
    pub kind: ActorKind,
    pub id: String,
    pub core_version: Option<u32>,
}

impl Actor {
    pub fn persona(id: impl Into<String>, core_version: u32) -> Self {
        Self {
            kind: ActorKind::Persona,
            id: id.into(),
            core_version: Some(core_version),
        }
    }

    pub fn moderator(id: impl Into<String>, core_version: u32) -> Self {
        Self {
            kind: ActorKind::Moderator,
            id: id.into(),
            core_version: Some(core_version),
        }
    }

    pub fn operator() -> Self {
        Self {
            kind: ActorKind::Operator,
            id: "operator".into(),
            core_version: None,
        }
    }

    pub fn system(id: impl Into<String>) -> Self {
        Self {
            kind: ActorKind::System,
            id: id.into(),
            core_version: None,
        }
    }
}

// retarget Task 1
/// Who made a change (design §5.1 `by.kind`): an actor kind, or the
/// evolution tick acting as `birth` or `mutation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ByKind {
    Persona,
    Moderator,
    Operator,
    System,
    Birth,
    Mutation,
}

/// Who made a change and through which path (design §5.1 `by`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct By {
    pub kind: ByKind,
    pub id: String,
    /// e.g. `seed`, `reflection`, `vote`, `evolution`, `cli`.
    pub via: String,
}

/// Provenance carried by every mutation (room-event-log checklist step 5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub by: By,
    pub reason: String,
    /// Memory or event ids.
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cost {
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub output_tokens: u64,
    pub usd: Finite,
    /// retarget Task 3: `true` when usage was unknown (HTTP error, transport
    /// error, malformed body) and this is the router's pre-call estimate,
    /// counted against the caps all the same. Absent reads as `false`.
    #[serde(default)]
    pub estimated: bool,
}

/// A recorded event. Keys serialise in spec §15.2 order; every optional
/// field is written as `null` rather than omitted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawEvent")]
pub struct Event {
    /// Assigned by the store on append; monotonic across the whole DB.
    pub seq: u64,
    pub id: EventId,
    pub ts: Timestamp,
    pub session_id: Option<SessionId>,
    pub group_id: Option<GroupId>,
    pub turn_id: Option<TurnId>,
    /// Sim-clock day (design §5.2); `null` outside a day.
    pub day: Option<u32>,
    /// Round within the day; `null` outside a round.
    pub round: Option<u32>,
    pub actor: Actor,
    /// Serialised as the `kind` and `payload` keys.
    #[serde(flatten)]
    pub body: EventKind,
    pub caused_by: Option<EventId>,
    pub cost: Option<Cost>,
}

/// Strict reading shape: unknown envelope keys are rejected (serde cannot
/// combine `flatten` with `deny_unknown_fields`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEvent {
    seq: u64,
    id: EventId,
    ts: Timestamp,
    session_id: Option<SessionId>,
    group_id: Option<GroupId>,
    turn_id: Option<TurnId>,
    day: Option<u32>,
    round: Option<u32>,
    actor: Actor,
    kind: String,
    payload: serde_json::Value,
    caused_by: Option<EventId>,
    cost: Option<Cost>,
}

impl TryFrom<RawEvent> for Event {
    type Error = serde_json::Error;

    fn try_from(raw: RawEvent) -> Result<Self, Self::Error> {
        let body = serde_json::from_value(serde_json::json!({
            "kind": raw.kind,
            "payload": raw.payload,
        }))?;
        Ok(Self {
            seq: raw.seq,
            id: raw.id,
            ts: raw.ts,
            session_id: raw.session_id,
            group_id: raw.group_id,
            turn_id: raw.turn_id,
            day: raw.day,
            round: raw.round,
            actor: raw.actor,
            body,
            caused_by: raw.caused_by,
            cost: raw.cost,
        })
    }
}

/// An event before the store assigns its `seq`. The id and timestamp come
/// from the injected [`IdGen`] and [`Clock`].
#[derive(Debug, Clone, PartialEq)]
pub struct NewEvent {
    pub id: EventId,
    pub ts: Timestamp,
    pub session_id: Option<SessionId>,
    pub group_id: Option<GroupId>,
    pub turn_id: Option<TurnId>,
    pub day: Option<u32>,
    pub round: Option<u32>,
    pub actor: Actor,
    pub body: EventKind,
    pub caused_by: Option<EventId>,
    pub cost: Option<Cost>,
}

impl NewEvent {
    pub fn new<C: Clock + ?Sized, G: IdGen + ?Sized>(
        clock: &C,
        ids: &G,
        actor: Actor,
        body: EventKind,
    ) -> Self {
        Self {
            id: EventId::new(ids.next_id(prefix::EVENT)),
            ts: clock.now(),
            session_id: None,
            group_id: None,
            turn_id: None,
            day: None,
            round: None,
            actor,
            body,
            caused_by: None,
            cost: None,
        }
    }

    pub fn session(mut self, id: SessionId) -> Self {
        self.session_id = Some(id);
        self
    }

    pub fn group(mut self, id: GroupId) -> Self {
        self.group_id = Some(id);
        self
    }

    pub fn turn(mut self, id: TurnId) -> Self {
        self.turn_id = Some(id);
        self
    }

    pub fn day(mut self, day: u32) -> Self {
        self.day = Some(day);
        self
    }

    pub fn round(mut self, round: u32) -> Self {
        self.round = Some(round);
        self
    }

    pub fn caused_by(mut self, id: EventId) -> Self {
        self.caused_by = Some(id);
        self
    }

    pub fn cost(mut self, cost: Cost) -> Self {
        self.cost = Some(cost);
        self
    }

    pub fn with_seq(self, seq: u64) -> Event {
        Event {
            seq,
            id: self.id,
            ts: self.ts,
            session_id: self.session_id,
            group_id: self.group_id,
            turn_id: self.turn_id,
            day: self.day,
            round: self.round,
            actor: self.actor,
            body: self.body,
            caused_by: self.caused_by,
            cost: self.cost,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum JsonlError {
    #[error(transparent)]
    Write(#[from] CanonicalError),
    #[error("events.jsonl line {line}: {msg}")]
    Line { line: usize, msg: String },
}

/// One canonical JSON event per line, each ending in `\n`.
pub fn write_jsonl(events: &[Event]) -> Result<Vec<u8>, JsonlError> {
    let mut out = Vec::new();
    for event in events {
        out.extend(to_canonical_vec(event)?);
        out.push(b'\n');
    }
    Ok(out)
}

/// Strict reader: rejects blank lines, CRLF and a last line without `\n`
/// (a truncated write).
pub fn read_jsonl(bytes: &[u8]) -> Result<Vec<Event>, JsonlError> {
    let err = |line, msg: &str| JsonlError::Line {
        line,
        msg: msg.to_owned(),
    };
    let mut events = Vec::new();
    let mut rest = bytes;
    let mut line = 0;
    while !rest.is_empty() {
        line += 1;
        let Some(end) = rest.iter().position(|&b| b == b'\n') else {
            return Err(err(line, "no trailing newline (truncated write?)"));
        };
        let text = &rest[..end];
        rest = &rest[end + 1..];
        if text.is_empty() {
            return Err(err(line, "blank line"));
        }
        if text.ends_with(b"\r") {
            return Err(err(line, "CRLF line ending"));
        }
        let event = serde_json::from_slice(text).map_err(|e| err(line, &e.to_string()))?;
        events.push(event);
    }
    Ok(events)
}
