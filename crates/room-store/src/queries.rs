//! Read helpers over the projections (v0 Task 6).
//!
//! The engine reads the room's state through these instead of writing SQL
//! itself. Every helper is scoped to one room (`session_id`) and returns
//! rows in a fixed order, so callers stay deterministic.

use room_core::id::{PersonaId, RoomId, VoteId};
use rusqlite::OptionalExtension;
use serde_json::Value;

use crate::{Store, StoreError};

/// A living persona with its current version (`living_personas` ⋈
/// `current_persona_versions` ⋈ `personas`).
#[derive(Debug, Clone, PartialEq)]
pub struct LivingPersona {
    pub persona_id: PersonaId,
    pub name: String,
    pub version: u32,
    pub philosophy: String,
    /// From `persona.born` (ruling D5).
    pub tools_allowed: Vec<String>,
}

/// One current rule: `(rule, version, value)`.
#[derive(Debug, Clone, PartialEq)]
pub struct CurrentRule {
    pub rule: String,
    pub version: u32,
    pub value: Value,
}

/// A called vote with no `closed` row yet.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenVote {
    pub vote_id: VoteId,
    pub rule: Option<String>,
    pub patch: Option<Value>,
    pub question: Option<String>,
    pub proposer: PersonaId,
    pub non_binding: bool,
    /// `seq` of the `vote.called` event.
    pub called_seq: i64,
    /// The turn the vote was called in (envelope `turn_id`).
    pub called_turn: Option<String>,
}

/// One ballot: `(voter, "yes" | "no")`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BallotRow {
    pub voter: PersonaId,
    pub ballot: String,
    pub note: Option<String>,
}

/// One spoken turn for the transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpokenTurn {
    pub persona_id: PersonaId,
    pub text: String,
}

/// One `tool.result` row.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolResultRow {
    pub tool: String,
    pub outcome: Option<String>,
    pub result: Value,
    pub untrusted: bool,
}

const LIVING: &str = "SELECT p.persona_id, p.name, v.version, v.philosophy, p.tools_allowed \
     FROM living_personas p \
     JOIN current_persona_versions v ON v.persona_id = p.persona_id \
     WHERE p.session_id = ?1";

fn living_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String, u32, String, String)> {
    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
}

fn living_from(
    (id, name, version, philosophy, tools): (String, String, u32, String, String),
) -> Result<LivingPersona, StoreError> {
    Ok(LivingPersona {
        persona_id: PersonaId::new(id),
        name,
        version,
        philosophy,
        tools_allowed: serde_json::from_str(&tools)?,
    })
}

fn json_col(s: Option<String>) -> Result<Option<Value>, StoreError> {
    s.map(|j| serde_json::from_str(&j).map_err(StoreError::from))
        .transpose()
}

impl Store {
    /// The room's living personas in seating (birth) order.
    pub fn living_personas(&self, room: &RoomId) -> Result<Vec<LivingPersona>, StoreError> {
        let mut stmt = self
            .conn()
            .prepare(&format!("{LIVING} ORDER BY p.event_seq"))?;
        let rows = stmt.query_map([room.as_str()], living_row)?;
        rows.map(|r| living_from(r?)).collect()
    }

    /// One living persona of the room, or `None`.
    pub fn living_persona(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Option<LivingPersona>, StoreError> {
        self.conn()
            .query_row(
                &format!("{LIVING} AND p.persona_id = ?2"),
                [room.as_str(), persona.as_str()],
                living_row,
            )
            .optional()?
            .map(living_from)
            .transpose()
    }

    /// The current version and value of `rule` in this room.
    pub fn current_rule(
        &self,
        room: &RoomId,
        rule: &str,
    ) -> Result<Option<(u32, Value)>, StoreError> {
        let row: Option<(u32, String)> = self
            .conn()
            .query_row(
                "SELECT version, value FROM current_rules WHERE session_id = ?1 AND rule_id = ?2",
                [room.as_str(), rule],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        row.map(|(v, value)| Ok((v, serde_json::from_str(&value)?)))
            .transpose()
    }

    /// Every current rule of the room, in the order the rules were first
    /// applied (seed order).
    pub fn current_rules(&self, room: &RoomId) -> Result<Vec<CurrentRule>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT c.rule_id, c.version, c.value FROM current_rules c \
             JOIN rules r ON r.rule_id = c.rule_id \
             WHERE c.session_id = ?1 ORDER BY r.event_seq",
        )?;
        let rows = stmt.query_map([room.as_str()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, u32>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        rows.map(|row| {
            let (rule, version, value) = row?;
            Ok(CurrentRule {
                rule,
                version,
                value: serde_json::from_str(&value)?,
            })
        })
        .collect()
    }

    /// Votes called in this room and not yet closed, oldest first.
    pub fn open_votes(&self, room: &RoomId) -> Result<Vec<OpenVote>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT v.vote_id, v.rule, v.patch, v.question, v.proposer, v.non_binding, \
                    v.event_seq, e.turn_id \
             FROM votes v JOIN events e ON e.seq = v.event_seq \
             WHERE v.session_id = ?1 AND v.phase = 'called' \
               AND NOT EXISTS (SELECT 1 FROM votes c WHERE c.vote_id = v.vote_id \
                               AND c.phase = 'closed') \
             ORDER BY v.event_seq",
        )?;
        let rows = stmt.query_map([room.as_str()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, bool>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, Option<String>>(7)?,
            ))
        })?;
        rows.map(|row| {
            let (vote_id, rule, patch, question, proposer, non_binding, seq, turn) = row?;
            Ok(OpenVote {
                vote_id: VoteId::new(vote_id),
                rule,
                patch: json_col(patch)?,
                question,
                proposer: PersonaId::new(proposer),
                non_binding,
                called_seq: seq,
                called_turn: turn,
            })
        })
        .collect()
    }

    /// The ballots cast in `vote`, in casting order.
    pub fn ballots_for(&self, vote: &VoteId) -> Result<Vec<BallotRow>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT voter, ballot, note FROM ballots WHERE vote_id = ?1 ORDER BY event_seq",
        )?;
        let rows = stmt.query_map([vote.as_str()], |r| {
            Ok(BallotRow {
                voter: PersonaId::new(r.get::<_, String>(0)?),
                ballot: r.get(1)?,
                note: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Personas who finished a turn in this room after event `seq`, other
    /// than the turn `except_turn` (the turn a vote was called in).
    pub fn spoke_since(
        &self,
        room: &RoomId,
        seq: i64,
        except_turn: Option<&str>,
    ) -> Result<Vec<PersonaId>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT DISTINCT persona_id FROM turns WHERE session_id = ?1 AND phase = 'spoken' \
             AND event_seq > ?2 AND turn_id IS NOT ?3 ORDER BY persona_id",
        )?;
        let rows = stmt.query_map((room.as_str(), seq, except_turn), |r| {
            Ok(PersonaId::new(r.get::<_, String>(0)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The room's last `n` spoken turns, oldest first.
    pub fn recent_turns(&self, room: &RoomId, n: u32) -> Result<Vec<SpokenTurn>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT persona_id, text FROM turns WHERE session_id = ?1 AND phase = 'spoken' \
             ORDER BY event_seq DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map((room.as_str(), i64::from(n)), |r| {
            Ok(SpokenTurn {
                persona_id: PersonaId::new(r.get::<_, String>(0)?),
                text: r.get(1)?,
            })
        })?;
        let mut turns = rows.collect::<Result<Vec<_>, _>>()?;
        turns.reverse();
        Ok(turns)
    }

    /// The tool call ids of `persona`'s last spoken turn in this room.
    pub fn last_turn_tool_call_ids(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Vec<String>, StoreError> {
        let ids: Option<String> = self
            .conn()
            .query_row(
                "SELECT tool_call_ids FROM turns WHERE session_id = ?1 AND persona_id = ?2 \
                 AND phase = 'spoken' ORDER BY event_seq DESC LIMIT 1",
                [room.as_str(), persona.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(match ids {
            Some(json) => serde_json::from_str(&json)?,
            None => vec![],
        })
    }

    /// The `tool.result` row of `call_id` in this room.
    pub fn tool_result(
        &self,
        room: &RoomId,
        call_id: &str,
    ) -> Result<Option<ToolResultRow>, StoreError> {
        let row = self
            .conn()
            .query_row(
                "SELECT tool, outcome, result, untrusted FROM tool_calls \
                 WHERE call_id = ?1 AND phase = 'result' AND session_id = ?2",
                [call_id, room.as_str()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<bool>>(3)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(tool, outcome, result, untrusted)| {
            Ok(ToolResultRow {
                tool,
                outcome,
                result: json_col(result)?.unwrap_or(Value::Null),
                untrusted: untrusted.unwrap_or(false),
            })
        })
        .transpose()
    }

    /// `action.requested` events of `action_kind` by `persona` in this
    /// room with envelope `day`.
    pub fn actions_requested_on(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        action_kind: &str,
        day: u32,
    ) -> Result<u32, StoreError> {
        Ok(self.conn().query_row(
            "SELECT COUNT(*) FROM events WHERE kind = 'action.requested' AND session_id = ?1 \
             AND json_extract(json, '$.day') = ?2 \
             AND json_extract(json, '$.payload.requested_by') = ?3 \
             AND json_extract(json, '$.payload.action_kind') = ?4",
            (room.as_str(), day, persona.as_str(), action_kind),
            |r| r.get(0),
        )?)
    }
}
