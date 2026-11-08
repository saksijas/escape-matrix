//! Read helpers over the projections (v0 Task 6).
//!
//! The engine reads the room's state through these instead of writing SQL
//! itself. Every helper is scoped to one room (`session_id`) and returns
//! rows in a fixed order, so callers stay deterministic.

use room_core::id::{ActionId, MemoryId, PersonaId, RoomId, VoteId};
use room_core::kinds::MemoryKind;
// v0 Task 8
use room_core::event::{By, ByKind, Provenance};
use room_core::kinds::Mutation;
use rusqlite::OptionalExtension;
use serde_json::Value;
use std::collections::BTreeSet;
// v0 Task 10
use room_core::id::EventId;
use room_core::kinds::BirthKind;
use room_core::seed::Seed;

use crate::{Store, StoreError};

// v2 Task 5 (design v2 §5.7, D54)
/// One `child.wished`: `persona_id` wants a child with `with`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildWish {
    pub event_id: EventId,
    pub persona_id: PersonaId,
    pub with: PersonaId,
    // v3 Task 3 (R7): the wisher's offer toward the birth price, if any.
    pub coins: Option<u32>,
}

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

// v0 Task 7
/// One `memories` row (design §5.3). `day` is the sim day it was written
/// (0 = seed); `ts` is its created_at.
#[derive(Debug, Clone, PartialEq)]
pub struct Memory {
    pub memory_id: MemoryId,
    pub persona_id: PersonaId,
    pub kind: MemoryKind,
    pub text: String,
    pub importance: u8,
    pub day: u32,
    pub links: Vec<String>,
    pub source_ids: Vec<MemoryId>,
    pub evidence: Vec<String>,
    pub about_persona_id: Option<PersonaId>,
    // v1 Task 6 (design v1 §5.7, D32)
    /// A relationship memory's respect and warmth (−1..1), when written.
    pub respect: Option<f64>,
    pub warmth: Option<f64>,
}

// v0 Task 7
/// One spoken turn of a day, with the id of its `turn.spoken` event (what
/// a reflection may cite as evidence).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayTurn {
    pub event_id: String,
    pub persona_id: PersonaId,
    pub round: u32,
    pub text: String,
}

// v0 Task 7
const MEMORY_COLS: &str = "memory_id, persona_id, kind, text, importance, day, links, \
     source_ids, evidence, about_persona_id, respect, warmth"; // v1 Task 6: respect, warmth

// v0 Task 7
type MemoryCols = (
    String,
    String,
    String,
    String,
    u8,
    u32,
    String,
    String,
    String,
    Option<String>,
    // v1 Task 6
    Option<f64>,
    Option<f64>,
);

// v0 Task 7
fn memory_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryCols> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
        r.get(10)?, // v1 Task 6
        r.get(11)?,
    ))
}

// v0 Task 7
fn memory_from(
    (id, persona, kind, text, importance, day, links, sources, evidence, about, respect, warmth): MemoryCols,
) -> Result<Memory, StoreError> {
    Ok(Memory {
        memory_id: MemoryId::new(id),
        persona_id: PersonaId::new(persona),
        kind: serde_json::from_value(Value::String(kind))?,
        text,
        importance,
        day,
        links: serde_json::from_str(&links)?,
        source_ids: serde_json::from_str(&sources)?,
        evidence: serde_json::from_str(&evidence)?,
        about_persona_id: about.map(PersonaId::new),
        respect, // v1 Task 6
        warmth,
    })
}

const LIVING: &str = "SELECT p.persona_id, p.name, v.version, v.philosophy, p.tools_allowed \
     FROM living_personas p \
     JOIN current_persona_versions v ON v.session_id = p.session_id \
     AND v.persona_id = p.persona_id \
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
        let living: Vec<LivingPersona> = rows.map(|r| living_from(r?)).collect::<Result<_, _>>()?;
        self.with_grants(room, living) // v2.1 Task 2 (O-R4)
    }

    // v2.1 Task 2 (ruling O-R4)
    /// Every `persona.tools_granted` of the room, oldest first:
    /// `(persona, tools)`. Events only (no projection), like
    /// `persona.gene_recorded`.
    pub fn tools_granted(
        &self,
        room: &RoomId,
    ) -> Result<Vec<(PersonaId, Vec<String>)>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT json_extract(json, '$.payload.persona_id'), \
                    json_extract(json, '$.payload.tools') FROM events \
             WHERE session_id = ?1 AND kind = 'persona.tools_granted' ORDER BY seq",
        )?;
        let rows = stmt.query_map([room.as_str()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.map(|r| {
            let (p, tools) = r?;
            Ok((PersonaId::new(p), serde_json::from_str(&tools)?))
        })
        .collect()
    }

    // v2.1 Task 2 (O-R4)
    /// `living` with each persona's granted tools appended to its birth
    /// `tools_allowed`, in grant order, each name once: the tools it holds.
    fn with_grants(
        &self,
        room: &RoomId,
        mut living: Vec<LivingPersona>,
    ) -> Result<Vec<LivingPersona>, StoreError> {
        let grants = self.tools_granted(room)?;
        for p in &mut living {
            for (who, tools) in &grants {
                if *who != p.persona_id {
                    continue;
                }
                for tool in tools {
                    if !p.tools_allowed.contains(tool) {
                        p.tools_allowed.push(tool.clone());
                    }
                }
            }
        }
        Ok(living)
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
            .transpose()?
            // v2.1 Task 2 (O-R4): with its granted tools.
            .map(|p| self.with_grants(room, vec![p]).map(|mut v| v.remove(0)))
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
             JOIN rules r ON r.session_id = c.session_id AND r.rule_id = c.rule_id \
             WHERE c.session_id = ?1 AND NOT EXISTS (SELECT 1 FROM events x \
             WHERE x.session_id = ?1 AND x.kind = 'rule.retired' \
             AND json_extract(x.json, '$.payload.rule') = c.rule_id) ORDER BY r.event_seq",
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

    // v2.1 Task 7 (design v2.1 A12)
    /// Whether `rule` was retired in this room (`rule.retired`).
    pub fn rule_retired(&self, room: &RoomId, rule: &str) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE session_id = ?1 AND kind = 'rule.retired' \
             AND json_extract(json, '$.payload.rule') = ?2)",
            [room.as_str(), rule],
            |r| r.get(0),
        )?)
    }

    // v3.1 Task 1
    /// The current version, value and who made it (`by_kind`, `by_id`,
    /// `by_via`, as stored) of `rule` in this room.
    pub fn current_rule_by(
        &self,
        room: &RoomId,
        rule: &str,
    ) -> Result<Option<(u32, Value, [String; 3])>, StoreError> {
        let row: Option<(u32, String, String, String, String)> = self
            .conn()
            .query_row(
                "SELECT version, value, by_kind, by_id, by_via FROM current_rules \
                 WHERE session_id = ?1 AND rule_id = ?2",
                [room.as_str(), rule],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        row.map(|(v, value, k, i, via)| Ok((v, serde_json::from_str(&value)?, [k, i, via])))
            .transpose()
    }

    // Stagnation 5 days (Mustafa 2026-11-07)
    /// Whether any `rule.applied` of `rule` in this room was made
    /// `{.., via}` (a one-time system switch looks for its own mark).
    pub fn rule_applied_via(
        &self,
        room: &RoomId,
        rule: &str,
        via: &str,
    ) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM rule_versions WHERE session_id = ?1 \
             AND rule_id = ?2 AND by_via = ?3)",
            [room.as_str(), rule, via],
            |r| r.get(0),
        )?)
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

    // v1 Task 8: `actions_requested_on` (per sim day) became
    // `actions_requested_between` (per real day, D35) in `outbox.rs`.

    // v0 Task 7
    /// Every memory of `persona` in `room`, oldest first (v1 Task 1:
    /// persona ids are per room).
    pub fn memories_for(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Vec<Memory>, StoreError> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {MEMORY_COLS} FROM memories WHERE session_id = ?1 AND persona_id = ?2 \
             ORDER BY event_seq"
        ))?;
        let rows = stmt.query_map([room.as_str(), persona.as_str()], memory_row)?;
        rows.map(|r| memory_from(r?)).collect()
    }

    // v0 Task 7
    /// The envelope `day` of the latest `memory.accessed` of `memory`, or
    /// `None` if it was never injected. Recency comes from access rows;
    /// the memory row is never updated (design §5.3).
    pub fn last_access_day(&self, memory: &MemoryId) -> Result<Option<u32>, StoreError> {
        Ok(self.conn().query_row(
            "SELECT MAX(json_extract(e.json, '$.day')) FROM memory_access a \
             JOIN events e ON e.seq = a.event_seq WHERE a.memory_id = ?1",
            [memory.as_str()],
            |r| r.get(0),
        )?)
    }

    // v0 Task 7
    /// `owner`'s `relationship` memories about `about` in `room`, newest
    /// first.
    pub fn relationships_about(
        &self,
        room: &RoomId,
        owner: &PersonaId,
        about: &PersonaId,
    ) -> Result<Vec<Memory>, StoreError> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {MEMORY_COLS} FROM memories WHERE session_id = ?1 AND persona_id = ?2 \
             AND kind = 'relationship' AND about_persona_id = ?3 ORDER BY event_seq DESC"
        ))?;
        let rows = stmt.query_map([room.as_str(), owner.as_str(), about.as_str()], memory_row)?;
        rows.map(|r| memory_from(r?)).collect()
    }

    // v0 Task 7
    /// The last sim day `persona` finished a turn in `room`, or `None`.
    pub fn last_spoke_day(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Option<u32>, StoreError> {
        Ok(self.conn().query_row(
            "SELECT MAX(day) FROM turns WHERE session_id = ?1 AND persona_id = ?2 \
             AND phase = 'spoken'",
            [room.as_str(), persona.as_str()],
            |r| r.get(0),
        )?)
    }

    // v0 Task 7
    /// The room's spoken turns on `day`, in order.
    pub fn turns_on(&self, room: &RoomId, day: u32) -> Result<Vec<DayTurn>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT e.id, t.persona_id, t.round, t.text FROM turns t \
             JOIN events e ON e.seq = t.event_seq \
             WHERE t.session_id = ?1 AND t.day = ?2 AND t.phase = 'spoken' ORDER BY t.event_seq",
        )?;
        let rows = stmt.query_map((room.as_str(), day), |r| {
            Ok(DayTurn {
                event_id: r.get(0)?,
                persona_id: PersonaId::new(r.get::<_, String>(1)?),
                round: r.get(2)?,
                text: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // fix/judge-sees-turns
    /// `persona`'s spoken turns with non-blank text from day `from` to day
    /// `to` (inclusive), in the order spoken: `(day, round, text)`. v2.1
    /// final fix I4: a passed turn (`turn.passed`, text "(passed)") is not
    /// speech and is left out.
    pub fn persona_turns_between(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        from: u32,
        to: u32,
    ) -> Result<Vec<(u32, u32, String)>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT day, round, text FROM turns t WHERE session_id = ?1 AND persona_id = ?2 \
             AND phase = 'spoken' AND day BETWEEN ?3 AND ?4 \
             AND text IS NOT NULL \
             AND NOT EXISTS (SELECT 1 FROM events e WHERE e.session_id = ?1 \
               AND e.kind = 'turn.passed' AND e.turn_id = t.turn_id) \
             ORDER BY event_seq",
        )?;
        let rows = stmt.query_map((room.as_str(), persona.as_str(), from, to), |r| {
            Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?))
        })?;
        let mut turns = rows.collect::<Result<Vec<_>, _>>()?;
        turns.retain(|(_, _, text)| !text.trim().is_empty());
        Ok(turns)
    }

    // v0 Task 7
    /// Whether `id` names a memory or an event of this room (what a
    /// reflection's `evidence` may cite).
    pub fn is_evidence(&self, room: &RoomId, id: &str) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM memories WHERE memory_id = ?1 AND session_id = ?2) \
             OR EXISTS (SELECT 1 FROM events WHERE id = ?1 AND session_id = ?2)",
            [id, room.as_str()],
            |r| r.get(0),
        )?)
    }

    // v0 Task 7
    /// Whether `persona` was ever born in this room (living or retired).
    pub fn persona_in_room(&self, room: &RoomId, persona: &str) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM personas WHERE persona_id = ?1 AND session_id = ?2)",
            [persona, room.as_str()],
            |r| r.get(0),
        )?)
    }

    // v0 Task 8
    /// `persona`'s current `persona_versions` row in `room` (its self,
    /// design §5.1).
    pub fn current_version(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Option<PersonaVersion>, StoreError> {
        let row: Option<VersionCols> = self
            .conn()
            .query_row(
                "SELECT persona_id, version, prev_version, philosophy, mutation, by_kind, by_id, \
                 by_via, reason, evidence FROM current_persona_versions \
                 WHERE session_id = ?1 AND persona_id = ?2",
                [room.as_str(), persona.as_str()],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                    ))
                },
            )
            .optional()?;
        row.map(version_from).transpose()
    }

    // v0 Task 8
    /// The room's `rooms` row (from `room.started`), or `None`.
    pub fn room_row(&self, room: &RoomId) -> Result<Option<RoomRow>, StoreError> {
        let row: Option<(String, String, String)> = self
            .conn()
            .query_row(
                "SELECT rng_seed, seating, config FROM rooms WHERE session_id = ?1",
                [room.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        row.map(|(seed, seating, config)| {
            let rng_seed = seed
                .parse::<u64>()
                .map_err(|e| StoreError::Corrupt(format!("rooms.rng_seed `{seed}`: {e}")))?;
            let seating: Vec<Value> = serde_json::from_str(&seating)?;
            let seating = seating
                .iter()
                .map(|s| {
                    s["persona_id"].as_str().map(PersonaId::new).ok_or_else(|| {
                        StoreError::Corrupt("rooms.seating without persona_id".into())
                    })
                })
                .collect::<Result<_, _>>()?;
            Ok(RoomRow {
                rng_seed,
                seating,
                config: serde_json::from_str(&config)?,
            })
        })
        .transpose()
    }

    // v0 Task 8
    /// Whether the room recorded `room.ended`.
    pub fn room_ended(&self, room: &RoomId) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE kind = 'room.ended' AND session_id = ?1)",
            [room.as_str()],
            |r| r.get(0),
        )?)
    }

    // v0 Task 8
    /// The latest day the room started, and whether it also ended.
    pub fn last_day(&self, room: &RoomId) -> Result<Option<(u32, bool)>, StoreError> {
        let day: Option<u32> = self.conn().query_row(
            "SELECT MAX(day) FROM days WHERE session_id = ?1 AND phase = 'started'",
            [room.as_str()],
            |r| r.get(0),
        )?;
        day.map(|d| {
            let ended: bool = self.conn().query_row(
                "SELECT EXISTS (SELECT 1 FROM days WHERE session_id = ?1 AND day = ?2 \
                 AND phase = 'ended')",
                (room.as_str(), d),
                |r| r.get(0),
            )?;
            Ok((d, ended))
        })
        .transpose()
    }

    // Chronicle backfill
    /// Whether `day` of `room` has its `day.ended`.
    pub fn day_ended(&self, room: &RoomId, day: u32) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM days WHERE session_id = ?1 AND day = ?2 \
             AND phase = 'ended')",
            (room.as_str(), day),
            |r| r.get(0),
        )?)
    }

    // v3.1 Task 4
    /// The room's latest `n` ended days, oldest first: each day's
    /// `(day.started, day.ended)` times.
    pub fn recent_day_spans(
        &self,
        room: &RoomId,
        n: usize,
    ) -> Result<Vec<(room_core::time::Timestamp, room_core::time::Timestamp)>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT s.ts, e.ts FROM days e JOIN days s ON s.session_id = e.session_id \
             AND s.day = e.day AND s.phase = 'started' \
             WHERE e.session_id = ?1 AND e.phase = 'ended' ORDER BY e.day DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map((room.as_str(), i64::try_from(n).unwrap_or(i64::MAX)), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = vec![];
        for row in rows {
            let (a, b) = row?;
            let parse = |t: &str| {
                room_core::time::Timestamp::parse_rfc3339(t)
                    .map_err(|e| StoreError::Corrupt(format!("day time {t:?}: {e}")))
            };
            out.push((parse(&a)?, parse(&b)?));
        }
        out.reverse();
        Ok(out)
    }

    // v0 Task 8
    /// `day` if it was started and has not ended: what a resumed day loop
    /// continues instead of starting it again.
    pub fn open_day(&self, room: &RoomId, day: u32) -> Result<Option<OpenDay>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT s.event_seq, s.ts FROM days s WHERE s.session_id = ?1 AND s.day = ?2 \
                 AND s.phase = 'started' AND NOT EXISTS (SELECT 1 FROM days x \
                 WHERE x.session_id = ?1 AND x.day = ?2 AND x.phase = 'ended')",
                (room.as_str(), day),
                |r| {
                    Ok(OpenDay {
                        started_seq: r.get(0)?,
                        started_ts: r.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    // v2.2 Task 5b (design v2.2 G18)
    /// The `seq` of `day`'s `day.started`, ended or not.
    pub fn day_started_seq(&self, room: &RoomId, day: u32) -> Result<Option<i64>, StoreError> {
        Ok(self.conn().query_row(
            "SELECT MIN(event_seq) FROM days WHERE session_id = ?1 AND day = ?2 \
             AND phase = 'started'",
            (room.as_str(), day),
            |r| r.get(0),
        )?)
    }

    // v0 Task 8
    /// `(round, slot)` of every turn spoken on `day`.
    pub fn spoken_slots(
        &self,
        room: &RoomId,
        day: u32,
    ) -> Result<BTreeSet<(u32, u32)>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT round, slot FROM turns WHERE session_id = ?1 AND day = ?2 AND phase = 'spoken'",
        )?;
        let rows = stmt.query_map((room.as_str(), day), |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // v0 Task 8
    /// The highest round with a requested turn on `day`.
    pub fn last_round_on(&self, room: &RoomId, day: u32) -> Result<Option<u32>, StoreError> {
        Ok(self.conn().query_row(
            "SELECT MAX(round) FROM turns WHERE session_id = ?1 AND day = ?2",
            (room.as_str(), day),
            |r| r.get(0),
        )?)
    }

    // v0 Task 8
    /// The `seq` of the first `turn.requested` of `round` on `day`.
    pub fn round_first_seq(
        &self,
        room: &RoomId,
        day: u32,
        round: u32,
    ) -> Result<Option<i64>, StoreError> {
        Ok(self.conn().query_row(
            "SELECT MIN(event_seq) FROM turns WHERE session_id = ?1 AND day = ?2 AND round = ?3 \
             AND phase = 'requested'",
            (room.as_str(), day, round),
            |r| r.get(0),
        )?)
    }

    // v0 Task 8
    /// The version and value `rule` had just before event `seq`.
    pub fn rule_before(
        &self,
        room: &RoomId,
        rule: &str,
        seq: i64,
    ) -> Result<Option<(u32, Value)>, StoreError> {
        let row: Option<(u32, String)> = self
            .conn()
            .query_row(
                "SELECT version, value FROM rule_versions WHERE session_id = ?1 AND rule_id = ?2 \
                 AND event_seq < ?3 ORDER BY version DESC LIMIT 1",
                (room.as_str(), rule, seq),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        row.map(|(v, value)| Ok((v, serde_json::from_str(&value)?)))
            .transpose()
    }

    // v0 Task 8
    /// The personas whose reflection on `day` is finished: an accepted
    /// `reflect` (its `tool.result` is `ok`) or a `reflection.failed`.
    /// v0 Task 9: also any `memory.written` that day caused by a `reflect`
    /// `tool.called` (a crash between a reflection's writes: the partial set
    /// stays and the reflection is not taken again); a distillation's
    /// `reflection.failed { reason: "distill" }` does not count.
    pub fn reflected_on(&self, room: &RoomId, day: u32) -> Result<BTreeSet<PersonaId>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT c.actor_id FROM events r JOIN events c ON c.id = r.caused_by \
             WHERE r.session_id = ?1 AND r.kind = 'tool.result' AND r.turn_id IS NULL \
             AND json_extract(r.json, '$.day') = ?2 \
             AND json_extract(r.json, '$.payload.tool') = 'reflect' \
             AND json_extract(r.json, '$.payload.outcome') = 'ok' \
             UNION SELECT json_extract(json, '$.payload.persona_id') FROM events \
             WHERE session_id = ?1 AND kind = 'reflection.failed' \
             AND json_extract(json, '$.day') = ?2 \
             AND json_extract(json, '$.payload.reason') NOT IN ('distill', 'blend', 'mutate') \
             UNION SELECT c.actor_id FROM events m JOIN events c ON c.id = m.caused_by \
             WHERE m.session_id = ?1 AND m.kind = 'memory.written' \
             AND json_extract(m.json, '$.day') = ?2 AND c.kind = 'tool.called' \
             AND json_extract(c.json, '$.payload.tool') = 'reflect'",
        )?;
        let rows = stmt.query_map((room.as_str(), day), |r| {
            Ok(PersonaId::new(r.get::<_, String>(0)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // v0 Task 9
    /// `persona`'s `episodic` memories written before `day_cutoff`
    /// (`day < day_cutoff`) whose id is in no `distilled` memory's
    /// `source_ids`, oldest first. Seed episodes (day 0) count.
    pub fn undistilled_episodes_older_than(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        day_cutoff: u32,
    ) -> Result<Vec<Memory>, StoreError> {
        let cols = MEMORY_COLS
            .split(", ")
            .map(|c| format!("m.{}", c.trim()))
            .collect::<Vec<_>>()
            .join(", ");
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {cols} FROM memories m WHERE m.session_id = ?1 AND m.persona_id = ?2 \
             AND m.kind = 'episodic' AND m.day < ?3 \
             AND NOT EXISTS (SELECT 1 FROM memories d, json_each(d.source_ids) s \
             WHERE d.session_id = m.session_id AND d.kind = 'distilled' \
             AND s.value = m.memory_id) ORDER BY m.event_seq"
        ))?;
        let rows = stmt.query_map((room.as_str(), persona.as_str(), day_cutoff), memory_row)?;
        rows.map(|r| memory_from(r?)).collect()
    }

    // v0 Task 9
    /// The personas whose distillation on `day` is finished: a `distilled`
    /// memory written that day, or a `reflection.failed { reason: "distill" }`.
    pub fn distilled_on(&self, room: &RoomId, day: u32) -> Result<BTreeSet<PersonaId>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT persona_id FROM memories WHERE session_id = ?1 AND day = ?2 \
             AND kind = 'distilled' \
             UNION SELECT json_extract(json, '$.payload.persona_id') FROM events \
             WHERE session_id = ?1 AND kind = 'reflection.failed' \
             AND json_extract(json, '$.day') = ?2 \
             AND json_extract(json, '$.payload.reason') = 'distill'",
        )?;
        let rows = stmt.query_map((room.as_str(), day), |r| {
            Ok(PersonaId::new(r.get::<_, String>(0)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // v0 Task 8
    /// A persona as born in this room: name, v1 philosophy, birth tools and
    /// the reason it was seated, from the event log's projections only.
    pub fn born_persona(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Option<BornPersona>, StoreError> {
        let row: Option<(String, String, String, Option<String>)> = self
            .conn()
            .query_row(
                "SELECT p.name, v.philosophy, p.tools_allowed, \
                 (SELECT json_extract(e.json, '$.payload.reason') FROM events e \
                  WHERE e.kind = 'persona.seated' AND e.session_id = ?1 \
                  AND json_extract(e.json, '$.payload.persona_id') = ?2 ORDER BY e.seq LIMIT 1) \
                 FROM personas p JOIN persona_versions v \
                 ON v.session_id = p.session_id AND v.persona_id = p.persona_id \
                 AND v.version = 1 \
                 WHERE p.session_id = ?1 AND p.persona_id = ?2",
                [room.as_str(), persona.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        row.map(|(name, philosophy, tools, seated_reason)| {
            Ok(BornPersona {
                persona_id: persona.clone(),
                name,
                philosophy,
                tools_allowed: serde_json::from_str(&tools)?,
                seated_reason,
            })
        })
        .transpose()
    }
}

// v0 Task 8
/// One `persona_versions` row (design §5.1: the persona's self).
#[derive(Debug, Clone, PartialEq)]
pub struct PersonaVersion {
    pub persona_id: PersonaId,
    pub version: u32,
    pub prev_version: Option<u32>,
    pub philosophy: String,
    pub mutation: Mutation,
    pub provenance: Provenance,
}

// v0 Task 8
type VersionCols = (
    String,
    u32,
    Option<u32>,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
);

// v0 Task 8
fn version_from(
    (id, version, prev, philosophy, mutation, by_kind, by_id, by_via, reason, evidence): VersionCols,
) -> Result<PersonaVersion, StoreError> {
    Ok(PersonaVersion {
        persona_id: PersonaId::new(id),
        version,
        prev_version: prev,
        philosophy,
        mutation: serde_json::from_value(Value::String(mutation))?,
        provenance: Provenance {
            by: By {
                kind: serde_json::from_value::<ByKind>(Value::String(by_kind))?,
                id: by_id,
                via: by_via,
            },
            reason,
            evidence: serde_json::from_str(&evidence)?,
        },
    })
}

// v0 Task 8
/// The room as `room.started` recorded it.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomRow {
    pub rng_seed: u64,
    /// The day-1 cast, in seating order.
    pub seating: Vec<PersonaId>,
    /// `room.started.config` (room.toml's shape; env var names only).
    pub config: Value,
}

// v0 Task 8
/// A started day without `day.ended`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenDay {
    pub started_seq: i64,
    /// RFC 3339 time of `day.started`.
    pub started_ts: String,
}

// v0 Task 8
/// A persona as born: what `Engine::resume` rebuilds the cast from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BornPersona {
    pub persona_id: PersonaId,
    pub name: String,
    /// Version 1's text.
    pub philosophy: String,
    pub tools_allowed: Vec<String>,
    pub seated_reason: Option<String>,
}

// v0 Task 10
/// One `vitality` row (design §5.4), with the id of its event.
#[derive(Debug, Clone, PartialEq)]
pub struct VitalityRow {
    pub event_id: EventId,
    pub persona_id: PersonaId,
    pub day: u32,
    pub rewrite_delta: f64,
    pub memory_novelty: f64,
    pub relational_shift: f64,
}

// v0 Task 10
/// One version of a persona with the envelope day it was written on
/// (`None` for a first-boot seed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionDay {
    pub version: u32,
    pub day: Option<u32>,
    pub philosophy: String,
}

// v0 Task 10
/// A `personas` row (lineage, design §5.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaRow {
    pub persona_id: PersonaId,
    pub name: String,
    pub birth_kind: BirthKind,
    pub parents: Vec<PersonaId>,
    pub generation: u32,
    /// Envelope day of `persona.born`; `None` for the day-1 cast.
    pub birth_day: Option<u32>,
    pub tools_allowed: Vec<String>,
    // v2 Task 1 (D44)
    /// The gene recorded at birth (`None`: no pool, or born before v2).
    /// v2 Task 3: or, for a persona born before v2, its
    /// `persona.gene_recorded` (then `model_origin` is `None`).
    pub model: Option<room_core::config::ModelRef>,
    pub model_origin: Option<room_core::kinds::ModelOrigin>,
}

// v2 Task 3 (D51)
/// Where a persona's gene stands, from its last switch event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelSwitch {
    /// `persona.model_fallback`: its calls run on `using`.
    Fallback {
        using: room_core::config::ModelRef,
        reason: String,
    },
    /// `persona.model_restored`: its calls run on its gene.
    Restored,
}

// v2 Task 1
impl PersonaRow {
    /// The persona's model gene, as recorded on its `persona.born` (v2
    /// Task 3: or by `persona.gene_recorded`).
    pub fn gene(&self) -> Option<room_core::config::ModelRef> {
        self.model.clone()
    }
}

// v2.1 Task 1 (design v2.1 A2)
/// A birth (`joined`) or a retirement in the room, by the persona's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanyChange {
    pub joined: bool,
    pub name: String,
    /// v2.1 Task 2 (O-R5): who, so same-named personas are told apart.
    pub persona_id: PersonaId,
    // v3 Task 7
    /// The other room of a move: where an arrival came from (`joined`), or
    /// where a departure went (not `joined`); `None` for a birth or a
    /// retirement.
    pub room: Option<RoomId>,
}

// v0 Task 10
/// A retired persona and its `persona.retired` event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetiredPersona {
    pub persona_id: PersonaId,
    pub day: u32,
    pub reason: String,
    pub event_id: EventId,
}

// v0 Task 10
const VITALITY_COLS: &str = "e.id, v.persona_id, v.day, v.rewrite_delta, v.memory_novelty, \
     v.relational_shift FROM vitality v JOIN events e ON e.seq = v.event_seq";

// v0 Task 10
fn vitality_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<VitalityRow> {
    Ok(VitalityRow {
        event_id: EventId::new(r.get::<_, String>(0)?),
        persona_id: PersonaId::new(r.get::<_, String>(1)?),
        day: r.get(2)?,
        rewrite_delta: r.get(3)?,
        memory_novelty: r.get(4)?,
        relational_shift: r.get(5)?,
    })
}

// v0 Task 10
impl Store {
    /// Every version of `persona` in `room`, oldest first, with its
    /// envelope day.
    pub fn versions_by_day(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Vec<VersionDay>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT v.version, json_extract(e.json, '$.day'), v.philosophy \
             FROM persona_versions v JOIN events e ON e.seq = v.event_seq \
             WHERE v.session_id = ?1 AND v.persona_id = ?2 ORDER BY v.version",
        )?;
        let rows = stmt.query_map([room.as_str(), persona.as_str()], |r| {
            Ok(VersionDay {
                version: r.get(0)?,
                day: r.get(1)?,
                philosophy: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// `persona`'s vitality row for `day`, if computed.
    pub fn vitality_on(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        day: u32,
    ) -> Result<Option<VitalityRow>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                &format!(
                    "SELECT {VITALITY_COLS} WHERE v.session_id = ?1 AND v.persona_id = ?2 \
                     AND v.day = ?3"
                ),
                (room.as_str(), persona.as_str(), day),
                vitality_row,
            )
            .optional()?)
    }

    /// `persona`'s vitality rows with `from <= day <= to`, by day.
    pub fn vitality_window(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        from: u32,
        to: u32,
    ) -> Result<Vec<VitalityRow>, StoreError> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {VITALITY_COLS} WHERE v.session_id = ?1 AND v.persona_id = ?2 \
             AND v.day BETWEEN ?3 AND ?4 ORDER BY v.day, v.event_seq"
        ))?;
        let rows = stmt.query_map((room.as_str(), persona.as_str(), from, to), vitality_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// `persona`'s `personas` row in this room.
    pub fn persona_row(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Option<PersonaRow>, StoreError> {
        type Raw = (String, String, String, u32, Option<u32>, String);
        let row: Option<(Raw, GeneCols)> = self
            .conn()
            .query_row(
                "SELECT name, birth_kind, parents, generation, birth_day, tools_allowed, \
                 model_provider, model_name, model_reasoning, model_origin \
                 FROM personas WHERE session_id = ?1 AND persona_id = ?2",
                [room.as_str(), persona.as_str()],
                |r| {
                    Ok((
                        (
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ),
                        (r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?),
                    ))
                },
            )
            .optional()?;
        let row: Option<PersonaRow> = row
            .map(
                |((name, kind, parents, generation, birth_day, tools), gene)| {
                    let (model, model_origin) = gene_from(gene)?;
                    Ok::<_, StoreError>(PersonaRow {
                        persona_id: persona.clone(),
                        name,
                        birth_kind: serde_json::from_value(Value::String(kind))?,
                        parents: serde_json::from_str(&parents)?,
                        generation,
                        birth_day,
                        tools_allowed: serde_json::from_str(&tools)?,
                        model,
                        model_origin,
                    })
                },
            )
            .transpose()?;
        // v2 Task 3 (D52): a pre-v2 persona's recorded gene is its gene
        // (its `model_origin` stays `None`: it was not born with one).
        match row {
            Some(mut r) if r.model.is_none() => {
                r.model = self.recorded_gene(room, persona)?;
                Ok(Some(r))
            }
            other => Ok(other),
        }
    }

    // v2 Task 1 (D48)
    /// `persona`'s gene in `room`, if it has one: what its persona-owned
    /// calls are routed to.
    pub fn persona_gene(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Option<room_core::config::ModelRef>, StoreError> {
        let gene: Option<GeneCols> = self
            .conn()
            .query_row(
                "SELECT model_provider, model_name, model_reasoning, model_origin \
                 FROM personas WHERE session_id = ?1 AND persona_id = ?2",
                [room.as_str(), persona.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let born = match gene {
            Some(g) => gene_from(g)?.0,
            None => None,
        };
        // v2 Task 3 (D52; Task 2 minor m3): a persona born before v2 has
        // its gene in `persona.gene_recorded`, never in its birth columns.
        match born {
            Some(g) => Ok(Some(g)),
            None => self.recorded_gene(room, persona),
        }
    }

    // v2 Task 3 (D52)
    /// The gene `persona.gene_recorded` gave `persona` (a persona born
    /// before v2), if any. There is at most one per persona.
    pub fn recorded_gene(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Option<room_core::config::ModelRef>, StoreError> {
        let json: Option<String> = self
            .conn()
            .query_row(
                "SELECT json_extract(json, '$.payload.model') FROM events \
                 WHERE session_id = ?1 AND kind = 'persona.gene_recorded' \
                 AND json_extract(json, '$.payload.persona_id') = ?2 ORDER BY seq LIMIT 1",
                [room.as_str(), persona.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(json.map(|j| serde_json::from_str(&j)).transpose()?)
    }

    // v2 Task 3 (D51)
    /// The last `persona.model_fallback` / `persona.model_restored` of
    /// `persona`: whether its calls run on the fallback now.
    pub fn model_switch(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Option<ModelSwitch>, StoreError> {
        let json: Option<String> = self
            .conn()
            .query_row(
                "SELECT json FROM events WHERE session_id = ?1 \
                 AND kind IN ('persona.model_fallback', 'persona.model_restored') \
                 AND json_extract(json, '$.payload.persona_id') = ?2 ORDER BY seq DESC LIMIT 1",
                [room.as_str(), persona.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        let Some(json) = json else { return Ok(None) };
        let e: room_core::event::Event = serde_json::from_str(&json)?;
        Ok(match e.body {
            room_core::kinds::EventKind::PersonaModelFallback(f) => Some(ModelSwitch::Fallback {
                using: f.using,
                reason: f.reason,
            }),
            room_core::kinds::EventKind::PersonaModelRestored(_) => Some(ModelSwitch::Restored),
            other => {
                return Err(StoreError::Corrupt(format!(
                    "model switch query read {}",
                    other.name()
                )));
            }
        })
    }

    // v2.1 Task 1 (design v2.1 A2)
    /// The births and retirements of the room that `persona` has not yet
    /// been shown, oldest first: those after its last spoken turn here (or,
    /// before it has spoken, after its own birth), never about itself, and
    /// only after the room's first turn (the founding cast is not news).
    /// Read from projections of the log alone, so each change reaches each
    /// persona on exactly its first turn after it.
    pub fn company_changes(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Vec<CompanyChange>, StoreError> {
        let mut stmt = self.conn().prepare(
            "WITH w AS (SELECT MAX( \
                 COALESCE((SELECT MAX(event_seq) FROM turns WHERE session_id = ?1 \
                     AND persona_id = ?2 AND phase = 'spoken'), 0), \
                 COALESCE((SELECT event_seq FROM personas WHERE session_id = ?1 \
                     AND persona_id = ?2), 0), \
                 COALESCE((SELECT MIN(event_seq) FROM turns WHERE session_id = ?1), \
                     9223372036854775807)) AS after) \
             SELECT p.event_seq, 1, p.name, p.persona_id, \
                 (SELECT a.from_room FROM persona_arrivals a WHERE a.event_seq = p.event_seq) \
                 FROM personas p, w \
                 WHERE p.session_id = ?1 AND p.persona_id != ?2 AND p.event_seq > w.after \
             UNION ALL \
             SELECT s.event_seq, 0, p.name, p.persona_id, NULL FROM persona_status s, w \
                 JOIN personas p ON p.session_id = s.session_id AND p.persona_id = s.persona_id \
                 WHERE s.session_id = ?1 AND s.persona_id != ?2 AND s.event_seq > w.after \
             UNION ALL \
             SELECT d.event_seq, 0, p.name, p.persona_id, d.to_room FROM persona_departures d, w \
                 JOIN personas p ON p.session_id = d.session_id AND p.persona_id = d.persona_id \
                 WHERE d.session_id = ?1 AND d.persona_id != ?2 AND d.event_seq > w.after \
             ORDER BY 1",
        )?;
        let rows = stmt.query_map([room.as_str(), persona.as_str()], |r| {
            Ok(CompanyChange {
                joined: r.get::<_, i64>(1)? == 1,
                name: r.get(2)?,
                persona_id: PersonaId::new(r.get::<_, String>(3)?), // v2.1 Task 2
                room: r.get::<_, Option<String>>(4)?.map(RoomId::new), // v3 Task 7
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The room's retired personas, in retirement order.
    pub fn retired_personas(&self, room: &RoomId) -> Result<Vec<RetiredPersona>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT s.persona_id, s.day, s.reason, e.id FROM persona_status s \
             JOIN events e ON e.seq = s.event_seq WHERE s.session_id = ?1 ORDER BY s.event_seq",
        )?;
        let rows = stmt.query_map([room.as_str()], |r| {
            Ok(RetiredPersona {
                persona_id: PersonaId::new(r.get::<_, String>(0)?),
                day: r.get(1)?,
                reason: r.get(2)?,
                event_id: EventId::new(r.get::<_, String>(3)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every persona a clone of this room was made from.
    pub fn cloned_from(&self, room: &RoomId) -> Result<BTreeSet<PersonaId>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT p.value FROM personas c, json_each(c.parents) p \
             WHERE c.session_id = ?1 AND c.birth_kind = 'clone'",
        )?;
        let rows = stmt.query_map([room.as_str()], |r| {
            Ok(PersonaId::new(r.get::<_, String>(0)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The `persona.retired` events of the room that no `persona.born` is
    /// caused by (the retirements a birth has yet to replace), oldest first.
    pub fn unreplaced_retirements(&self, room: &RoomId) -> Result<Vec<EventId>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT r.id FROM events r WHERE r.session_id = ?1 AND r.kind = 'persona.retired' \
             AND NOT EXISTS (SELECT 1 FROM events b WHERE b.kind = 'persona.born' \
             AND b.caused_by = r.id) ORDER BY r.seq",
        )?;
        let rows = stmt.query_map([room.as_str()], |r| {
            Ok(EventId::new(r.get::<_, String>(0)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// How many personas were born in the room on `day` (not seeds).
    pub fn births_on(&self, room: &RoomId, day: u32) -> Result<u32, StoreError> {
        Ok(self.conn().query_row(
            "SELECT COUNT(*) FROM personas WHERE session_id = ?1 AND birth_day = ?2 \
             AND birth_kind != 'seed'",
            (room.as_str(), day),
            |r| r.get(0),
        )?)
    }

    // v2 Task 4 (design v2 §5.4, D45)
    /// The `stagnation.nominated` event for `persona` on `day`, with its
    /// signal, if the numeric rule nominated it that day.
    pub fn stagnation_nomination(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        day: u32,
    ) -> Result<Option<(EventId, room_core::kinds::StagnationSignal)>, StoreError> {
        let row: Option<(String, String)> = self
            .conn()
            .query_row(
                "SELECT id, json_extract(json, '$.payload.signal') FROM events \
                 WHERE session_id = ?1 AND kind = 'stagnation.nominated' \
                 AND json_extract(json, '$.day') = ?2 \
                 AND json_extract(json, '$.payload.persona_id') = ?3 ORDER BY seq LIMIT 1",
                (room.as_str(), day, persona.as_str()),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        row.map(|(id, signal)| Ok((EventId::new(id), serde_json::from_str(&signal)?)))
            .transpose()
    }

    // v2 Task 4 (D45, D50)
    /// The supervisor's outcome for `persona` on `day` (its
    /// `supervisor_verdicts` row): the event id and `stagnant`, `evolving`
    /// or `failed`.
    pub fn supervisor_outcome(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        day: u32,
    ) -> Result<Option<(EventId, String)>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT e.id, v.verdict FROM supervisor_verdicts v \
                 JOIN events e ON e.seq = v.event_seq \
                 WHERE v.session_id = ?1 AND v.persona_id = ?2 AND v.day = ?3",
                (room.as_str(), persona.as_str(), day),
                |r| Ok((EventId::new(r.get::<_, String>(0)?), r.get(1)?)),
            )
            .optional()?)
    }

    // v2 final fix wave (C1, V-R14)
    /// Whether the room already retired a persona for stagnation on `day`
    /// (a `persona.retired { reason: "stagnation" }` of that day): the
    /// one-a-day cap, read from the log so a resumed tick keeps it.
    pub fn stagnation_retired_on(&self, room: &RoomId, day: u32) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE session_id = ?1 \
             AND kind = 'persona.retired' AND json_extract(json, '$.day') = ?2 \
             AND json_extract(json, '$.payload.reason') = 'stagnation')",
            (room.as_str(), day),
            |r| r.get(0),
        )?)
    }

    // v2 final fix wave (C1, V-R14)
    /// Whether `persona`'s nomination of `day` was already deferred
    /// (`stagnation.deferred`).
    pub fn stagnation_deferred_on(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        day: u32,
    ) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE session_id = ?1 \
             AND kind = 'stagnation.deferred' AND json_extract(json, '$.day') = ?2 \
             AND json_extract(json, '$.payload.persona_id') = ?3)",
            (room.as_str(), day, persona.as_str()),
            |r| r.get(0),
        )?)
    }

    // v2 final fix wave (I2, V-R14)
    /// The last day in `from..=to` on which the supervisor judged
    /// `persona` `evolving` (its `supervisor_verdicts` rows), if any.
    pub fn evolving_judged_between(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        from: u32,
        to: u32,
    ) -> Result<Option<u32>, StoreError> {
        Ok(self.conn().query_row(
            "SELECT MAX(day) FROM supervisor_verdicts WHERE session_id = ?1 \
             AND persona_id = ?2 AND verdict = 'evolving' AND day BETWEEN ?3 AND ?4",
            (room.as_str(), persona.as_str(), from, to),
            |r| r.get(0),
        )?)
    }

    /// Whether `persona` already had its random mutation on `day`: a
    /// `random:*` version, or a `reflection.failed { reason: "mutate" }`.
    pub fn mutated_on(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        day: u32,
    ) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM persona_versions v JOIN events e ON e.seq = v.event_seq \
             WHERE v.session_id = ?1 AND v.persona_id = ?3 AND v.mutation LIKE 'random:%' \
             AND json_extract(e.json, '$.day') = ?2) \
             OR EXISTS (SELECT 1 FROM events WHERE session_id = ?1 AND kind = 'reflection.failed' \
             AND json_extract(json, '$.day') = ?2 \
             AND json_extract(json, '$.payload.persona_id') = ?3 \
             AND json_extract(json, '$.payload.reason') = 'mutate')",
            (room.as_str(), day, persona.as_str()),
            |r| r.get(0),
        )?)
    }

    /// Whether the evolution tick of `day` has begun: a vitality row,
    /// flag, retirement or birth recorded on that day (v2 Task 4: or a
    /// nomination or supervisor outcome).
    pub fn tick_started(&self, room: &RoomId, day: u32) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE session_id = ?1 \
             AND kind IN ('vitality.computed', 'stagnation.flagged', 'persona.retired', \
             'persona.born', 'stagnation.nominated', 'supervisor.judged', \
             'supervisor.failed', 'child.wish_lapsed', 'stagnation.deferred') \
             AND json_extract(json, '$.day') = ?2)", // v2 Task 4; v2 Task 5: wish_lapsed; C1: deferred
            (room.as_str(), day),
            |r| r.get(0),
        )?)
    }

    /// The seeds of `library` never born in this room (living or retired),
    /// in library order. v2 Task 2 (D53): nor used by an immigrant's
    /// `persona.born.seeds` (a mixed newcomer seats both of its seeds).
    pub fn unseated_seeds(&self, room: &RoomId, library: &[Seed]) -> Result<Vec<Seed>, StoreError> {
        let used = self.seeds_used(room)?; // v2 Task 2
        let mut out = vec![];
        for seed in library {
            if !self.persona_in_room(room, seed.id.as_str())? && !used.contains(&seed.id) {
                out.push(seed.clone());
            }
        }
        Ok(out)
    }

    // v2 Task 2 (design v2 §5.2, D53)
    /// Every library seed an immigrant of `room` was made from
    /// (`persona.born.seeds`), read from the log.
    pub fn seeds_used(&self, room: &RoomId) -> Result<BTreeSet<PersonaId>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT s.value FROM events e, json_each(e.json, '$.payload.seeds') s \
             WHERE e.session_id = ?1 AND e.kind = 'persona.born'",
        )?;
        let rows = stmt.query_map([room.as_str()], |r| {
            Ok(PersonaId::new(r.get::<_, String>(0)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // v2 Task 5 (design v2 §5.7, D54)
    /// Every `child.wished` of `room` on `day`, in log order.
    pub fn child_wishes_on(&self, room: &RoomId, day: u32) -> Result<Vec<ChildWish>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT id, json_extract(json, '$.payload.persona_id'), \
             json_extract(json, '$.payload.with'), \
             json_extract(json, '$.payload.coins') FROM events \
             WHERE session_id = ?1 AND kind = 'child.wished' \
             AND json_extract(json, '$.day') = ?2 ORDER BY seq",
        )?;
        let rows = stmt.query_map((room.as_str(), day), |r| {
            Ok(ChildWish {
                event_id: EventId::new(r.get::<_, String>(0)?),
                persona_id: PersonaId::new(r.get::<_, String>(1)?),
                with: PersonaId::new(r.get::<_, String>(2)?),
                coins: r.get::<_, Option<u32>>(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // v2 Task 5 (D54)
    /// The pairs `(a, b)` of `room` whose mutual wish of `day` is already
    /// settled: a chosen birth (`persona.born.origin = chosen`, its
    /// parents) or a `child.wish_lapsed`.
    pub fn child_wishes_settled(
        &self,
        room: &RoomId,
        day: u32,
    ) -> Result<Vec<(PersonaId, PersonaId, bool)>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT json_extract(json, '$.payload.parents[0]'), \
             json_extract(json, '$.payload.parents[1]'), 1 FROM events \
             WHERE session_id = ?1 AND kind = 'persona.born' \
             AND json_extract(json, '$.payload.origin') = 'chosen' \
             AND json_extract(json, '$.day') = ?2 \
             UNION ALL SELECT json_extract(json, '$.payload.a'), \
             json_extract(json, '$.payload.b'), 0 FROM events \
             WHERE session_id = ?1 AND kind = 'child.wish_lapsed' \
             AND json_extract(json, '$.day') = ?2",
        )?;
        let rows = stmt.query_map((room.as_str(), day), |r| {
            Ok((
                PersonaId::new(r.get::<_, String>(0)?),
                PersonaId::new(r.get::<_, String>(1)?),
                r.get::<_, i64>(2)? == 1,
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // Bond rule (2026-11-06)
    /// The latest sim day on which `persona` of `room` was listed in the
    /// `parents` of a `persona.born` (any birth kind), or `None`.
    pub fn last_parent_day(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Option<u32>, StoreError> {
        Ok(self.conn().query_row(
            "SELECT MAX(json_extract(e.json, '$.day')) FROM events e, \
             json_each(e.json, '$.payload.parents') p \
             WHERE e.session_id = ?1 AND e.kind = 'persona.born' AND p.value = ?2",
            [room.as_str(), persona.as_str()],
            |r| r.get(0),
        )?)
    }

    // v2 Task 2
    /// The library seeds `persona` of `room` was made from (its
    /// `persona.born.seeds`; empty for any birth but an immigrant).
    pub fn born_seeds(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Vec<PersonaId>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT s.value FROM events e, json_each(e.json, '$.payload.seeds') s \
             WHERE e.session_id = ?1 AND e.kind = 'persona.born' \
             AND json_extract(e.json, '$.payload.persona_id') = ?2 ORDER BY s.key",
        )?;
        let rows = stmt.query_map([room.as_str(), persona.as_str()], |r| {
            Ok(PersonaId::new(r.get::<_, String>(0)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // v2.2 Task 2 (design v2.2 G3, G10, G14)
    /// `persona`'s genotype and expressed set in `room` (its
    /// `persona_genes` row), if it has one.
    pub fn persona_genotype(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Option<PersonaGenes>, StoreError> {
        let row: Option<(String, String, Option<String>)> = self
            .conn()
            .query_row(
                "SELECT genotype, expressed, basis FROM persona_genes \
                 WHERE session_id = ?1 AND persona_id = ?2",
                [room.as_str(), persona.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        row.map(|(genotype, expressed, basis)| {
            Ok(PersonaGenes {
                genotype: serde_json::from_str(&genotype)?,
                expressed: serde_json::from_str(&expressed)?,
                basis,
            })
        })
        .transpose()
    }
}

// v2.2 Task 2
/// A `persona_genes` row: a persona's genotype, fixed for life.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaGenes {
    pub genotype: room_core::traits::Genotype,
    pub expressed: room_core::traits::Expressed,
    /// `None`: given at birth; else `persona.genotype_recorded.basis`.
    pub basis: Option<String>,
}

// v0 Task 10 fix round 1 (ruling D14)
impl Store {
    /// Whether the tick of `day` already recorded a population shortfall
    /// (`rule.rejected { rule: "population" }` from `system/evolution`).
    pub fn population_short_on(&self, room: &RoomId, day: u32) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE session_id = ?1 AND kind = 'rule.rejected' \
             AND actor_kind = 'system' AND actor_id = 'evolution' \
             AND json_extract(json, '$.day') = ?2 \
             AND json_extract(json, '$.payload.rule') = 'population')",
            (room.as_str(), day),
            |r| r.get(0),
        )?)
    }

    // v0 Task 11
    /// Web searches sent since `since` (RFC 3339, exclusive), in any room:
    /// `tool.result` events of `web_search` (and, news from outside, the
    /// daily `news_search`) that carry a cost (a search is
    /// priced once it is sent, ok or failed; a clamp has none). Also the
    /// oldest one's `ts`. The per-hour cap reads this, so it survives a
    /// restart.
    pub fn searches_since(&self, since: &str) -> Result<(u32, Option<String>), StoreError> {
        Ok(self.conn().query_row(
            "SELECT COUNT(*), MIN(ts) FROM events WHERE kind = 'tool.result' \
             AND usd IS NOT NULL \
             AND json_extract(json, '$.payload.tool') IN ('web_search', 'news_search') \
             AND ts > ?1",
            [since],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    // v0 Task 11
    /// USD recorded (any room) after `since` (RFC 3339, exclusive) and up
    /// to `until_seq`: the sum the gate's caps check, cut at a seq (v1 Task
    /// 2: settled costs plus reservations still open at the cut).
    pub fn spent_between(&self, since: &str, until_seq: u64) -> Result<f64, StoreError> {
        let until = i64::try_from(until_seq).unwrap_or(i64::MAX);
        Ok(self.conn().query_row(
            "SELECT COALESCE(SUM(usd), 0.0) FROM events WHERE ts > ?1 AND seq <= ?2",
            (since, until),
            |r| r.get::<_, f64>(0),
        )? + self.conn().query_row(
            // v1 Task 2 fix round 1: a reservation still open at the cut
            // counts at its estimate, as the gate counts it.
            "SELECT COALESCE(SUM(r.usd), 0.0) FROM budget_reservations r \
             WHERE r.ts > ?1 AND r.event_seq <= ?2 AND NOT EXISTS \
             (SELECT 1 FROM budget_settlements s \
              WHERE s.reservation_id = r.reservation_id AND s.event_seq <= ?2)",
            (since, until),
            |r| r.get::<_, f64>(0),
        )?)
    }

    // v0 Task 11
    /// The `action.requested` row of `action_id` and its current state.
    pub fn action_request(&self, action_id: &str) -> Result<Option<ActionRequest>, StoreError> {
        let row = self
            .conn()
            .query_row(
                "SELECT e.id, a.session_id, a.requested_by, a.state, a.action_kind, \
                 json_extract(e.json, '$.day') FROM current_actions a \
                 JOIN actions r ON r.action_id = a.action_id AND r.state = 'awaiting_approval' \
                 JOIN events e ON e.seq = r.event_seq WHERE a.action_id = ?1",
                [action_id],
                |r| {
                    Ok(ActionRequest {
                        event_id: EventId::new(r.get::<_, String>(0)?),
                        session_id: r.get(1)?,
                        requested_by: PersonaId::new(r.get::<_, String>(2)?),
                        state: r.get(3)?,
                        action_kind: r.get(4)?,
                        day: r.get(5)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    // v0 Task 11
    /// The room's latest `room.paused` with `reason`, and whether a
    /// `room.resumed` follows it.
    pub fn last_pause(&self, room: &RoomId, reason: &str) -> Result<Option<PauseRow>, StoreError> {
        let row = self
            .conn()
            .query_row(
                "SELECT p.seq, p.id, p.ts, json_extract(p.json, '$.day'), \
                 EXISTS (SELECT 1 FROM events x WHERE x.session_id = ?1 \
                         AND x.kind = 'room.resumed' AND x.seq > p.seq) \
                 FROM events p WHERE p.session_id = ?1 AND p.kind = 'room.paused' \
                 AND json_extract(p.json, '$.payload.reason') = ?2 \
                 ORDER BY p.seq DESC LIMIT 1",
                (room.as_str(), reason),
                |r| {
                    Ok(PauseRow {
                        seq: r.get(0)?,
                        event_id: EventId::new(r.get::<_, String>(1)?),
                        ts: r.get(2)?,
                        day: r.get(3)?,
                        resumed: r.get(4)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }
}

// v0 Task 11
/// An action's request and where it stands now (`current_actions`).
#[derive(Debug, Clone, PartialEq)]
pub struct ActionRequest {
    /// The `action.requested` event.
    pub event_id: EventId,
    pub session_id: Option<String>,
    pub requested_by: PersonaId,
    /// `awaiting_approval`, `approved` or `denied`.
    pub state: String,
    pub action_kind: Option<String>,
    /// The request's envelope day.
    pub day: Option<u32>,
}

// v0 Task 11
/// A `room.paused` event.
#[derive(Debug, Clone, PartialEq)]
pub struct PauseRow {
    pub seq: i64,
    pub event_id: EventId,
    pub ts: String,
    /// The envelope day (for an intervention pause: the day that ended).
    pub day: Option<u32>,
    /// A `room.resumed` of the room follows it.
    pub resumed: bool,
}

// v0 Task 12: the read commands and the export bundle.
impl Store {
    /// Every room in this DB (`rooms`), in start order (at most
    /// `world.room_cap`, D4).
    pub fn room_ids(&self) -> Result<Vec<RoomId>, StoreError> {
        let mut stmt = self
            .conn()
            .prepare("SELECT session_id FROM rooms ORDER BY event_seq")?;
        let ids = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .map(|r| r.map(RoomId::new))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ids)
    }

    /// Rows of a read-only `sql` as JSON objects keyed by column name.
    /// Columns named in `json_cols` hold JSON text and are parsed (an
    /// unreadable one is `Corrupt`); integers stay integers, reals stay
    /// reals, NULL is `null`. Blobs are refused (no projection the export
    /// reads holds one). The caller's `ORDER BY` fixes the order.
    pub fn query_json(
        &self,
        sql: &str,
        params: &[&dyn rusqlite::ToSql],
        json_cols: &[&str],
    ) -> Result<Vec<serde_json::Map<String, Value>>, StoreError> {
        use rusqlite::types::ValueRef;
        let mut stmt = self.conn().prepare(sql)?;
        let names: Vec<String> = stmt.column_names().map(str::to_owned).collect();
        let mut rows = stmt.query(params)?;
        let mut out = vec![];
        while let Some(row) = rows.next()? {
            let mut obj = serde_json::Map::new();
            for (i, name) in names.iter().enumerate() {
                let v = match row.get_ref(i)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(n) => Value::from(n),
                    ValueRef::Real(x) => serde_json::Number::from_f64(x)
                        .map(Value::Number)
                        .ok_or_else(|| StoreError::Corrupt(format!("{name} is not finite")))?,
                    ValueRef::Text(t) => {
                        let s = std::str::from_utf8(t)
                            .map_err(|e| StoreError::Corrupt(format!("{name}: {e}")))?;
                        if json_cols.contains(&name.as_str()) {
                            serde_json::from_str(s)
                                .map_err(|e| StoreError::Corrupt(format!("{name}: {e}")))?
                        } else {
                            Value::String(s.to_owned())
                        }
                    }
                    ValueRef::Blob(_) => {
                        return Err(StoreError::Corrupt(format!("{name} is a blob")));
                    }
                };
                obj.insert(name.clone(), v);
            }
            out.push(obj);
        }
        Ok(out)
    }
}

// v0 Task 12 fix round 1
/// Whether `room` recorded a `room.resumed` after `seq` (on `conn`, so it
/// can run inside [`Store::append_all_if`]'s transaction).
pub fn resumed_after(
    conn: &rusqlite::Connection,
    room: &RoomId,
    seq: i64,
) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM events WHERE session_id = ?1 \
         AND kind = 'room.resumed' AND seq > ?2)",
        (room.as_str(), seq),
        |r| r.get(0),
    )?)
}

impl Store {
    /// The latest `room.resumed.caps_in_force` of `room` at or before
    /// `until_seq` (all when `None`), with its seq.
    pub fn caps_in_force_at(
        &self,
        room: &RoomId,
        until_seq: Option<u64>,
    ) -> Result<Option<(u64, Value)>, StoreError> {
        let until = i64::try_from(until_seq.unwrap_or(i64::MAX as u64)).unwrap_or(i64::MAX);
        let row: Option<(i64, String)> = self
            .conn()
            .query_row(
                "SELECT seq, json_extract(json, '$.payload.caps_in_force') FROM events \
                 WHERE session_id = ?1 AND kind = 'room.resumed' AND seq <= ?2 \
                 AND json_extract(json, '$.payload.caps_in_force') IS NOT NULL \
                 ORDER BY seq DESC LIMIT 1",
                (room.as_str(), until),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        row.map(|(seq, json)| {
            let seq = u64::try_from(seq).map_err(|_| StoreError::Corrupt(format!("seq {seq}")))?;
            Ok((seq, serde_json::from_str(&json)?))
        })
        .transpose()
    }
}

// v1 Task 2 (design v1 §5.1, D25)
/// A `budget.reserved` with no `budget.settled` yet: a call in flight, or
/// one a dead process left (counted as spent until settled).
#[derive(Debug, Clone, PartialEq)]
pub struct OpenReservation {
    pub reservation_id: String,
    pub usd: f64,
    /// The `budget.reserved` event itself.
    pub event: room_core::event::Event,
}

// v1 Task 2
/// USD spent after `since` (RFC 3339, exclusive): every envelope cost plus
/// every open reservation, over all rooms or, with `room`, over that room
/// only. Never under-counts: a call in flight counts at its estimate. Takes
/// a connection so the budget gate can read inside its write transaction.
pub fn spent_since(
    conn: &rusqlite::Connection,
    since: &str,
    room: Option<&RoomId>,
) -> Result<f64, StoreError> {
    let (costs, open): (f64, f64) = match room {
        None => (
            conn.query_row(
                "SELECT COALESCE(SUM(usd), 0.0) FROM events WHERE ts > ?1",
                [since],
                |r| r.get(0),
            )?,
            conn.query_row(
                "SELECT COALESCE(SUM(usd), 0.0) FROM open_reservations WHERE ts > ?1",
                [since],
                |r| r.get(0),
            )?,
        ),
        Some(room) => (
            conn.query_row(
                "SELECT COALESCE(SUM(usd), 0.0) FROM events WHERE session_id = ?2 AND ts > ?1",
                (since, room.as_str()),
                |r| r.get(0),
            )?,
            conn.query_row(
                "SELECT COALESCE(SUM(usd), 0.0) FROM open_reservations \
                 WHERE room = ?2 AND ts > ?1",
                (since, room.as_str()),
                |r| r.get(0),
            )?,
        ),
    };
    Ok(costs + open)
}

impl Store {
    // v1 Task 2
    /// `room`'s open reservations, oldest first.
    pub fn open_reservations(&self, room: &RoomId) -> Result<Vec<OpenReservation>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT o.reservation_id, o.usd, e.json FROM open_reservations o \
             JOIN events e ON e.seq = o.event_seq WHERE o.room = ?1 ORDER BY o.event_seq",
        )?;
        let rows = stmt.query_map([room.as_str()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, f64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        rows.map(|row| {
            let (reservation_id, usd, json) = row?;
            Ok(OpenReservation {
                reservation_id,
                usd,
                event: serde_json::from_str(&json)?,
            })
        })
        .collect()
    }
}

// v1 Task 4
/// One commons note as the prompt shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct CommonsNote {
    pub note_id: String,
    pub room: RoomId,
    pub persona_id: PersonaId,
    pub text: String,
    pub cites: Vec<String>,
    pub day: u32,
    pub round: u32,
}

// v1 Task 4
impl Store {
    /// The latest `n` commons notes of `room`, oldest first.
    pub fn commons_latest(&self, room: &RoomId, n: u32) -> Result<Vec<CommonsNote>, StoreError> {
        self.commons_latest_upto(room, n, i64::MAX)
    }

    // v2.1 Task 7: the latest `n` notes recorded before event `before`.
    fn commons_latest_upto(
        &self,
        room: &RoomId,
        n: u32,
        before: i64,
    ) -> Result<Vec<CommonsNote>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT note_id, session_id, persona_id, text, cites, day, round FROM \
             (SELECT * FROM commons WHERE session_id = ?1 AND event_seq < ?3 \
              ORDER BY event_seq DESC LIMIT ?2) ORDER BY event_seq",
        )?;
        let rows = stmt.query_map((room.as_str(), n, before), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, u32>(5)?,
                r.get::<_, u32>(6)?,
            ))
        })?;
        let mut out = vec![];
        for row in rows {
            let (note_id, room, persona, text, cites, day, round) = row?;
            out.push(CommonsNote {
                note_id,
                room: RoomId::new(room),
                persona_id: PersonaId::new(persona),
                text,
                cites: serde_json::from_str(&cites)?,
                day,
                round,
            });
        }
        Ok(out)
    }

    /// How many commons notes `persona` wrote in `room` on `day`, `round`.
    pub fn commons_notes_by(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        day: u32,
        round: u32,
    ) -> Result<u32, StoreError> {
        Ok(self.conn().query_row(
            "SELECT COUNT(*) FROM commons WHERE session_id = ?1 AND persona_id = ?2 \
             AND day = ?3 AND round = ?4",
            (room.as_str(), persona.as_str(), day, round),
            |r| r.get(0),
        )?)
    }

    /// Whether `id` names a memory, an event or a commons note of `room`
    /// (what a note may cite).
    pub fn is_commons_cite(&self, room: &RoomId, id: &str) -> Result<bool, StoreError> {
        Ok(self.is_evidence(room, id)?
            || self.conn().query_row(
                "SELECT EXISTS (SELECT 1 FROM commons WHERE note_id = ?1 AND session_id = ?2)",
                [id, room.as_str()],
                |r| r.get(0),
            )?)
    }
}

// v1 Task 5 (design v1 §5.3, D28; §5.2, R13)
impl Store {
    /// The `model` vectors of `persona`'s memories in `room`, by memory id.
    pub fn memory_vectors(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        model: &str,
    ) -> Result<std::collections::BTreeMap<MemoryId, room_core::json::Embedding>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT e.memory_id, e.vector FROM memory_embeddings e \
             JOIN memories m ON m.memory_id = e.memory_id \
             WHERE e.session_id = ?1 AND m.persona_id = ?2 AND e.model = ?3",
        )?;
        let rows = stmt.query_map((room.as_str(), persona.as_str(), model), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        let mut out = std::collections::BTreeMap::new();
        for row in rows {
            let (id, blob) = row?;
            out.insert(MemoryId::new(id), vector(model, &blob)?);
        }
        Ok(out)
    }

    /// The `model` vectors of `room`'s commons notes, by note id.
    pub fn note_vectors(
        &self,
        room: &RoomId,
        model: &str,
    ) -> Result<std::collections::BTreeMap<String, room_core::json::Embedding>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT note_id, vector FROM commons_embeddings WHERE session_id = ?1 AND model = ?2",
        )?;
        let rows = stmt.query_map((room.as_str(), model), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        let mut out = std::collections::BTreeMap::new();
        for row in rows {
            let (id, blob) = row?;
            out.insert(id, vector(model, &blob)?);
        }
        Ok(out)
    }

    /// Memories of `room`'s living personas with no `model` vector, in log
    /// order (v1 Task 7: none quarantined).
    pub fn unembedded_memories(
        &self,
        room: &RoomId,
        model: &str,
    ) -> Result<Vec<Memory>, StoreError> {
        let cols: Vec<String> = MEMORY_COLS
            .split(',')
            .map(|c| format!("m.{}", c.trim()))
            .collect();
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {} FROM memories m \
             JOIN living_personas p ON p.session_id = m.session_id AND p.persona_id = m.persona_id \
             WHERE m.session_id = ?1 AND NOT EXISTS (SELECT 1 FROM memory_embeddings e \
                 WHERE e.memory_id = m.memory_id AND e.model = ?2) \
             AND NOT EXISTS (SELECT 1 FROM memory_quarantine q \
                 WHERE q.memory_id = m.memory_id) \
             ORDER BY m.event_seq", // v1 Task 7: never a quarantined note
            cols.join(", ")
        ))?;
        let rows = stmt.query_map((room.as_str(), model), memory_row)?;
        rows.map(|r| memory_from(r?)).collect()
    }

    /// `room`'s commons notes with no `model` vector, oldest first.
    pub fn unembedded_notes(
        &self,
        room: &RoomId,
        model: &str,
    ) -> Result<Vec<CommonsNote>, StoreError> {
        self.notes_where(
            "SELECT note_id, session_id, persona_id, text, cites, day, round FROM commons c \
             WHERE session_id = ?1 AND NOT EXISTS (SELECT 1 FROM commons_embeddings e \
                 WHERE e.note_id = c.note_id AND e.model = ?2) ORDER BY event_seq",
            (room.as_str(), model),
        )
    }

    // v1 Task 5 fix round 1 (R16)
    /// Whether `room` latched embedding off for sim `day`
    /// (`embed.disabled_for_day`).
    pub fn embed_disabled_on(&self, room: &RoomId, day: u32) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE session_id = ?1 \
             AND kind = 'embed.disabled_for_day' AND json_extract(json, '$.payload.day') = ?2)",
            (room.as_str(), day),
            |r| r.get(0),
        )?)
    }

    // v2.1 Task 7 fix round 1
    /// [`Store::commons_all`] as the room stood before event `before` (a
    /// beat's snapshot: notes written during the beat are not recalled).
    pub fn commons_before(
        &self,
        room: &RoomId,
        before: i64,
    ) -> Result<Vec<CommonsNote>, StoreError> {
        self.notes_where(
            "SELECT note_id, session_id, persona_id, text, cites, day, round FROM commons \
             WHERE session_id = ?1 AND event_seq < ?2 ORDER BY event_seq",
            (room.as_str(), before),
        )
    }

    fn notes_where(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<CommonsNote>, StoreError> {
        let mut stmt = self.conn().prepare(sql)?;
        let rows = stmt.query_map(params, |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, u32>(5)?,
                r.get::<_, u32>(6)?,
            ))
        })?;
        let mut out = vec![];
        for row in rows {
            let (note_id, room, persona, text, cites, day, round) = row?;
            out.push(CommonsNote {
                note_id,
                room: RoomId::new(room),
                persona_id: PersonaId::new(persona),
                text,
                cites: serde_json::from_str(&cites)?,
                day,
                round,
            });
        }
        Ok(out)
    }
}

// v1 Task 5
fn vector(model: &str, blob: &[u8]) -> Result<room_core::json::Embedding, StoreError> {
    room_core::json::Embedding::from_le_bytes(model, blob)
        .map_err(|e| StoreError::Corrupt(format!("stored vector: {e}")))
}

// v1 Task 7 (design v1 §5.4 D29, §9 D35 D37)
/// A quarantine one persona is told of in a reflection prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuarantineNotice {
    pub memory_id: MemoryId,
    pub reason: String,
    /// The original a copy was quarantined through.
    pub via: Option<MemoryId>,
}

// v1 Task 7
/// [`MEMORY_COLS`] qualified with `m.`.
fn memory_cols_m() -> String {
    MEMORY_COLS
        .split(',')
        .map(|c| format!("m.{}", c.trim()))
        .collect::<Vec<_>>()
        .join(", ")
}

// v1 Task 7 (design v1 §5.4 D29, §9 D35 D37)
impl Store {
    /// Every quarantined memory of `room` (`memory.quarantined`).
    pub fn quarantined(&self, room: &RoomId) -> Result<BTreeSet<MemoryId>, StoreError> {
        let mut stmt = self
            .conn()
            .prepare("SELECT memory_id FROM memory_quarantine WHERE session_id = ?1")?;
        let rows = stmt.query_map([room.as_str()], |r| {
            Ok(MemoryId::new(r.get::<_, String>(0)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// `room`'s original distilled notes (no `links`: not a copy; with
    /// `source_ids`) that have no verdict and are not quarantined, of any
    /// persona living or retired, in log order.
    pub fn unaudited_notes(&self, room: &RoomId) -> Result<Vec<Memory>, StoreError> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {} FROM memories m WHERE m.session_id = ?1 AND m.kind = 'distilled' \
             AND json_array_length(m.links) = 0 AND json_array_length(m.source_ids) > 0 \
             AND NOT EXISTS (SELECT 1 FROM memory_audits a WHERE a.memory_id = m.memory_id) \
             AND NOT EXISTS (SELECT 1 FROM memory_quarantine q WHERE q.memory_id = m.memory_id) \
             ORDER BY m.event_seq",
            memory_cols_m()
        ))?;
        let rows = stmt.query_map([room.as_str()], memory_row)?;
        rows.map(|r| memory_from(r?)).collect()
    }

    /// The memory `id` of `room`, or `None`.
    pub fn memory_in(&self, room: &RoomId, id: &MemoryId) -> Result<Option<Memory>, StoreError> {
        let row = self
            .conn()
            .query_row(
                &format!(
                    "SELECT {MEMORY_COLS} FROM memories WHERE session_id = ?1 AND memory_id = ?2"
                ),
                (room.as_str(), id.as_str()),
                memory_row,
            )
            .optional()?;
        row.map(memory_from).transpose()
    }

    /// Every distilled copy of `original` in `room`: notes whose `links`
    /// name it, and copies of those in turn, in log order.
    pub fn copies_of(&self, room: &RoomId, original: &MemoryId) -> Result<Vec<Memory>, StoreError> {
        let mut stmt = self.conn().prepare(&format!(
            "WITH RECURSIVE c(id) AS ( \
                 SELECT ?2 \
                 UNION SELECT d.memory_id FROM memories d, json_each(d.links) l, c \
                 WHERE d.session_id = ?1 AND d.kind = 'distilled' AND l.value = c.id) \
             SELECT {} FROM memories m WHERE m.session_id = ?1 \
             AND m.memory_id IN (SELECT id FROM c) AND m.memory_id <> ?2 \
             ORDER BY m.event_seq",
            memory_cols_m()
        ))?;
        let rows = stmt.query_map((room.as_str(), original.as_str()), memory_row)?;
        rows.map(|r| memory_from(r?)).collect()
    }

    /// The latest `audit.started` of `room`: its week and sim day.
    pub fn last_audit(&self, room: &RoomId) -> Result<Option<(String, u32)>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT json_extract(json, '$.payload.week'), json_extract(json, '$.day') \
                 FROM events WHERE session_id = ?1 AND kind = 'audit.started' \
                 ORDER BY seq DESC LIMIT 1",
                [room.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// What `persona` is told in its reflection on sim `day` (D37): the
    /// quarantines of its own memories recorded on `day − 1`, in log
    /// order. The auditor runs after that day's reflections, so `day` is
    /// the first reflection after the quarantine, and no later day shows it.
    pub fn quarantine_notices(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        day: u32,
    ) -> Result<Vec<QuarantineNotice>, StoreError> {
        let Some(prev) = day.checked_sub(1) else {
            return Ok(vec![]);
        };
        let mut stmt = self.conn().prepare(
            "SELECT q.memory_id, q.reason, q.via FROM memory_quarantine q \
             JOIN memories m ON m.memory_id = q.memory_id \
             WHERE q.session_id = ?1 AND m.persona_id = ?2 AND q.day = ?3 \
             ORDER BY q.event_seq",
        )?;
        let rows = stmt.query_map((room.as_str(), persona.as_str(), prev), |r| {
            Ok(QuarantineNotice {
                memory_id: MemoryId::new(r.get::<_, String>(0)?),
                reason: r.get(1)?,
                via: r.get::<_, Option<String>>(2)?.map(MemoryId::new),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

// Final whole-branch review C1
/// A room's current run of failed chat calls: the first failed chat
/// `model.response` after its last ok one, and the latest failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureStreak {
    /// `ts` of the first failure of the run (RFC 3339).
    pub since_ts: String,
    /// The latest failure's HTTP status (`None`: a transport error).
    pub last_status: Option<u16>,
    /// The latest failure's recorded error text (keys already scrubbed).
    pub last_error: Option<String>,
}

impl Store {
    // Final whole-branch review C1
    /// `room`'s failure streak, or `None` when its latest chat
    /// `model.response` is ok (or it has none). Counts only responses to a
    /// `model.request {purpose: "chat"}` (linked by `caused_by`), so
    /// embedding calls (their own per-day latch) stay out, and skips the
    /// actors `exclude_actors` (`system/<id>`: the auditor and, chronicler,
    /// the chronicler, whose failures are soft). A budget pause writes no response, so it never resets
    /// the streak; a restart reads the same log, so it keeps it.
    pub fn failure_streak(
        &self,
        room: &str,
        exclude_actors: &[&str],
    ) -> Result<Option<FailureStreak>, StoreError> {
        // Chronicler: several soft system actors (a JSON array for SQL).
        let exclude = serde_json::to_string(exclude_actors)?;
        let mut stmt = self.conn().prepare_cached(
            "WITH chat AS ( \
                 SELECT r.seq AS seq, r.ts AS ts, \
                        json_extract(r.json, '$.payload.outcome') AS outcome, \
                        json_extract(r.json, '$.payload.status') AS status, \
                        json_extract(r.json, '$.payload.error') AS error \
                 FROM events r JOIN events q ON q.id = r.caused_by \
                 WHERE r.session_id = ?1 AND r.kind = 'model.response' \
                 AND q.kind = 'model.request' \
                 AND json_extract(q.json, '$.payload.purpose') = 'chat' \
                 AND NOT (r.actor_kind = 'system' \
                          AND r.actor_id IN (SELECT value FROM json_each(?2)))), \
             run AS (SELECT * FROM chat WHERE outcome <> 'ok' AND seq > \
                 COALESCE((SELECT MAX(seq) FROM chat WHERE outcome = 'ok'), 0)) \
             SELECT (SELECT ts FROM run ORDER BY seq LIMIT 1), status, error \
             FROM run ORDER BY seq DESC LIMIT 1",
        )?;
        Ok(stmt
            .query_row((room, exclude.as_str()), |r| {
                Ok(FailureStreak {
                    since_ts: r.get(0)?,
                    last_status: r.get(1)?,
                    last_error: r.get(2)?,
                })
            })
            .optional()?)
    }
}

// v2 Task 1
/// `personas` gene columns: provider, model, reasoning, origin (JSON).
type GeneCols = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

// v2 Task 1
#[allow(clippy::type_complexity)]
fn gene_from(
    (provider, model, reasoning, origin): GeneCols,
) -> Result<
    (
        Option<room_core::config::ModelRef>,
        Option<room_core::kinds::ModelOrigin>,
    ),
    StoreError,
> {
    let model = match (provider, model) {
        (Some(provider), Some(model)) => Some(room_core::config::ModelRef {
            provider,
            model,
            reasoning: reasoning
                .map(|r| serde_json::from_value(Value::String(r)))
                .transpose()?,
        }),
        _ => None,
    };
    let origin = origin.map(|o| serde_json::from_str(&o)).transpose()?;
    Ok((model, origin))
}

// v2.1 Task 2
impl Store {
    // v2.1 Task 5 (design v2.1 A9)
    /// How many times `persona` rewrote its philosophy during a turn
    /// (`persona.versioned` with `by.via = "turn"`) in `day`'s `round`.
    pub fn turn_rewrites_in_round(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        day: u32,
        round: u32,
    ) -> Result<u32, StoreError> {
        Ok(self.conn().query_row(
            "SELECT COUNT(*) FROM events WHERE session_id = ?1 AND kind = 'persona.versioned' \
             AND json_extract(json, '$.payload.persona_id') = ?2 \
             AND json_extract(json, '$.payload.provenance.by.via') = 'turn' \
             AND json_extract(json, '$.day') = ?3 AND json_extract(json, '$.round') = ?4",
            (room.as_str(), persona.as_str(), day, round),
            |r| r.get(0),
        )?)
    }

    // v2.1 Task 3 (design v2.1 A7)
    /// The room's norms in force: each norm's latest passed version, unless
    /// it was repealed, in the order the norms first passed. `by` is the
    /// proposer of that version and `by_name` its birth name.
    pub fn active_norms(&self, room: &RoomId) -> Result<Vec<ActiveNorm>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT n.norm_id, n.version, n.text, n.persona_id, p.name FROM norms n \
             LEFT JOIN personas p ON p.session_id = n.session_id AND p.persona_id = n.persona_id \
             WHERE n.session_id = ?1 AND n.phase = 'passed' \
               AND n.version = (SELECT MAX(m.version) FROM norms m \
                    WHERE m.session_id = n.session_id AND m.norm_id = n.norm_id \
                      AND m.phase = 'passed') \
               AND NOT EXISTS (SELECT 1 FROM norms r WHERE r.session_id = n.session_id \
                    AND r.norm_id = n.norm_id AND r.phase = 'repealed') \
             ORDER BY (SELECT MIN(f.event_seq) FROM norms f WHERE f.session_id = n.session_id \
                    AND f.norm_id = n.norm_id AND f.phase = 'passed')",
        )?;
        let rows = stmt.query_map([room.as_str()], |r| {
            Ok(ActiveNorm {
                norm_id: r.get(0)?,
                version: r.get(1)?,
                text: r.get(2)?,
                by: PersonaId::new(r.get::<_, String>(3)?),
                by_name: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // v2.1 Task 3
    /// The `norm.proposed` whose proposal (= vote) id is `proposal`.
    pub fn norm_proposal(
        &self,
        room: &RoomId,
        proposal: &VoteId,
    ) -> Result<Option<NormProposal>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT persona_id, text, replaces, repeal, event_seq FROM norms \
                 WHERE session_id = ?1 AND proposal_id = ?2 AND phase = 'proposed'",
                [room.as_str(), proposal.as_str()],
                |r| {
                    Ok(NormProposal {
                        proposal_id: proposal.clone(),
                        persona_id: PersonaId::new(r.get::<_, String>(0)?),
                        text: r.get(1)?,
                        replaces: r.get(2)?,
                        repeal: r.get(3)?,
                        seq: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    // v2.1 Task 3
    /// How many norms `persona` proposed on sim day `day` (the limit is one).
    pub fn norm_proposals_by(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        day: u32,
    ) -> Result<u32, StoreError> {
        Ok(self.conn().query_row(
            "SELECT COUNT(*) FROM norms WHERE session_id = ?1 AND phase = 'proposed' \
             AND persona_id = ?2 AND day = ?3",
            (room.as_str(), persona.as_str(), day),
            |r| r.get(0),
        )?)
    }

    // v2.1 Task 3
    /// Where norm `norm_id` stands: `None` if it never passed.
    pub fn norm_state(
        &self,
        room: &RoomId,
        norm_id: &str,
    ) -> Result<Option<NormState>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT MAX(CASE WHEN phase = 'passed' THEN version END), \
                        MAX(phase = 'repealed'), MAX(event_seq) \
                 FROM norms WHERE session_id = ?1 AND norm_id = ?2 \
                 HAVING COUNT(*) > 0",
                [room.as_str(), norm_id],
                |r| {
                    Ok(NormState {
                        version: r.get(0)?,
                        repealed: r.get(1)?,
                        last_seq: r.get(2)?,
                    })
                },
            )
            .optional()?)
    }
    // v2.1 Task 4 (design v2.1 A8)
    /// The whispers to `persona` it has not yet been shown: those sent
    /// after its last spoken turn (a pass counts), oldest first.
    pub fn whispers_to(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<Vec<Whisper>, StoreError> {
        self.whispers_where(
            "w.to_id = ?2 AND w.event_seq > COALESCE((SELECT MAX(t.event_seq) FROM turns t \
             WHERE t.session_id = ?1 AND t.persona_id = ?2 AND t.phase = 'spoken'), 0)",
            &[&room.as_str(), &persona.as_str()],
        )
    }

    // v2.1 Task 4
    /// The whispers `persona` sent on sim day `day`, oldest first.
    pub fn whispers_from(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        day: u32,
    ) -> Result<Vec<Whisper>, StoreError> {
        self.whispers_where(
            "w.from_id = ?2 AND w.day = ?3",
            &[&room.as_str(), &persona.as_str(), &day],
        )
    }

    // v2.1 Task 4
    /// How many whispers `persona` sent in round `round` of sim day `day`
    /// (the limit is one).
    pub fn whispers_in_round(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        day: u32,
        round: u32,
    ) -> Result<u32, StoreError> {
        Ok(self.conn().query_row(
            "SELECT COUNT(*) FROM whispers WHERE session_id = ?1 AND from_id = ?2 \
             AND day = ?3 AND round = ?4",
            (room.as_str(), persona.as_str(), day, round),
            |r| r.get(0),
        )?)
    }

    // v2.1 final fix I3
    /// `persona`'s memories that record a whisper it received (their
    /// links name a `whisper.sent`): not the persona's own words.
    pub fn whisper_memory_ids(
        &self,
        room: &RoomId,
        persona: &PersonaId,
    ) -> Result<BTreeSet<MemoryId>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT DISTINCT m.memory_id FROM memories m, json_each(m.links) j \
             JOIN events e ON e.id = j.value JOIN whispers w ON w.event_seq = e.seq \
             WHERE m.session_id = ?1 AND m.persona_id = ?2 AND w.session_id = ?1",
        )?;
        let rows = stmt.query_map([room.as_str(), persona.as_str()], |r| {
            r.get::<_, String>(0).map(MemoryId::new)
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // v2.1 Task 4
    fn whispers_where(
        &self,
        cond: &str,
        params: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<Whisper>, StoreError> {
        let sql = format!(
            "SELECT e.id, w.event_seq, w.day, w.round, w.from_id, f.name, w.to_id, t.name, w.text, \
               (SELECT m.memory_id FROM memories m, json_each(m.links) j \
                 WHERE m.session_id = w.session_id AND m.persona_id = w.to_id \
                   AND j.value = e.id ORDER BY m.event_seq LIMIT 1) \
             FROM whispers w JOIN events e ON e.seq = w.event_seq \
             LEFT JOIN personas f ON f.session_id = w.session_id AND f.persona_id = w.from_id \
             LEFT JOIN personas t ON t.session_id = w.session_id AND t.persona_id = w.to_id \
             WHERE w.session_id = ?1 AND {cond} ORDER BY w.event_seq"
        );
        let mut stmt = self.conn().prepare(&sql)?;
        let rows = stmt.query_map(params, |r| {
            Ok(Whisper {
                event_id: EventId::new(r.get::<_, String>(0)?),
                seq: r.get(1)?,
                day: r.get(2)?,
                round: r.get(3)?,
                from: PersonaId::new(r.get::<_, String>(4)?),
                from_name: r.get(5)?,
                to: PersonaId::new(r.get::<_, String>(6)?),
                to_name: r.get(7)?,
                text: r.get(8)?,
                memory_id: r.get::<_, Option<String>>(9)?.map(MemoryId::new),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

// v2.1 Task 3 (design v2.1 A7)
/// A norm in force, as the prompt lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveNorm {
    pub norm_id: String,
    pub version: u32,
    pub text: String,
    pub by: PersonaId,
    pub by_name: Option<String>,
}

// v2.1 Task 3
/// One `norm.proposed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormProposal {
    pub proposal_id: VoteId,
    pub persona_id: PersonaId,
    pub text: Option<String>,
    pub replaces: Option<String>,
    pub repeal: Option<String>,
    /// `seq` of the `norm.proposed` event.
    pub seq: i64,
}

// v2.1 Task 3
/// A norm that passed at least once: its latest version, whether it was
/// repealed, and the `seq` of its latest row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NormState {
    pub version: u32,
    pub repealed: bool,
    pub last_seq: i64,
}

// v2.1 Task 4 (design v2.1 A8)
/// One `whisper.sent`, with both birth names and the recipient's memory of
/// it (the memory whose `links` name the event).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Whisper {
    pub event_id: EventId,
    pub seq: i64,
    pub day: Option<u32>,
    pub round: u32,
    pub from: PersonaId,
    pub from_name: Option<String>,
    pub to: PersonaId,
    pub to_name: Option<String>,
    pub text: String,
    pub memory_id: Option<MemoryId>,
}

// v2.1 Task 7 (design v2.1 A13–A15)
/// One spoken turn as a beat hears it: where it was said, by whom, its
/// recorded text and whether it was a `pass`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeardTurn {
    pub seq: i64,
    pub day: u32,
    pub round: u32,
    pub persona_id: PersonaId,
    pub text: String,
    pub passed: bool,
    /// v2.1 Task 7 fix round 1 (ruling O-R11): the turn called a tool
    /// other than `pass` (it acted, even if it said nothing).
    pub acted: bool,
}

// v2.1 Task 7
impl Store {
    /// The room's spoken turns with `from <= event_seq < before`, in record
    /// order (a beat's turns are recorded in seat order).
    pub fn heard_between(
        &self,
        room: &RoomId,
        from: i64,
        before: i64,
    ) -> Result<Vec<HeardTurn>, StoreError> {
        self.heard_where(
            "t.event_seq >= ?2 AND t.event_seq < ?3",
            &[&room.as_str(), &from, &before],
        )
    }

    /// The spoken turns of `day` recorded before event `before`, in record
    /// order.
    pub fn heard_on_before(
        &self,
        room: &RoomId,
        day: u32,
        before: i64,
    ) -> Result<Vec<HeardTurn>, StoreError> {
        self.heard_where(
            "t.day = ?2 AND t.event_seq < ?3",
            &[&room.as_str(), &day, &before],
        )
    }

    /// The spoken turns of `day`'s beat `round`, in record order.
    pub fn beat_turns(
        &self,
        room: &RoomId,
        day: u32,
        round: u32,
    ) -> Result<Vec<HeardTurn>, StoreError> {
        self.heard_where(
            "t.day = ?2 AND t.round = ?3",
            &[&room.as_str(), &day, &round],
        )
    }

    fn heard_where(
        &self,
        cond: &str,
        params: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<HeardTurn>, StoreError> {
        let sql = format!(
            "SELECT t.event_seq, t.day, t.round, t.persona_id, COALESCE(t.text, ''), \
               EXISTS (SELECT 1 FROM events e WHERE e.session_id = t.session_id \
                 AND e.kind = 'turn.passed' AND e.turn_id = t.turn_id), \
               EXISTS (SELECT 1 FROM events e WHERE e.session_id = t.session_id \
                 AND e.kind = 'tool.called' AND e.turn_id = t.turn_id \
                 AND json_extract(e.json, '$.payload.tool') != 'pass') \
             FROM turns t WHERE t.session_id = ?1 AND t.phase = 'spoken' AND {cond} \
             ORDER BY t.event_seq"
        );
        let mut stmt = self.conn().prepare(&sql)?;
        let rows = stmt.query_map(params, |r| {
            Ok(HeardTurn {
                seq: r.get(0)?,
                day: r.get(1)?,
                round: r.get(2)?,
                persona_id: PersonaId::new(r.get::<_, String>(3)?),
                text: r.get(4)?,
                passed: r.get(5)?,
                acted: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// `(round, persona)` of every turn spoken on `day`: who has already
    /// been heard in each beat (a resumed beat skips them).
    pub fn spoken_on(
        &self,
        room: &RoomId,
        day: u32,
    ) -> Result<BTreeSet<(u32, PersonaId)>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT round, persona_id FROM turns WHERE session_id = ?1 AND day = ?2 \
             AND phase = 'spoken'",
        )?;
        let rows = stmt.query_map((room.as_str(), day), |r| {
            Ok((r.get(0)?, PersonaId::new(r.get::<_, String>(1)?)))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// `(day, round)` of the event at `seq` in this room, if it has both.
    pub fn beat_of(&self, room: &RoomId, seq: i64) -> Result<Option<(u32, u32)>, StoreError> {
        let row: Option<(Option<u32>, Option<u32>)> = self
            .conn()
            .query_row(
                "SELECT json_extract(json, '$.day'), json_extract(json, '$.round') FROM events \
                 WHERE session_id = ?1 AND seq = ?2",
                (room.as_str(), seq),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(match row {
            Some((Some(d), Some(r))) => Some((d, r)),
            _ => None,
        })
    }

    /// The `(day, round)` of `persona`'s last spoken turn here recorded
    /// before `before`, if any.
    pub fn last_beat_of(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        before: i64,
    ) -> Result<Option<(u32, u32)>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT day, round FROM turns WHERE session_id = ?1 AND persona_id = ?2 \
                 AND phase = 'spoken' AND event_seq < ?3 ORDER BY event_seq DESC LIMIT 1",
                (room.as_str(), persona.as_str(), before),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// The `(day, round)` of the room's last turn requested before
    /// `before`, if any (the beat before the current one).
    pub fn beat_before(
        &self,
        room: &RoomId,
        before: i64,
    ) -> Result<Option<(u32, u32)>, StoreError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT day, round FROM turns WHERE session_id = ?1 AND phase = 'requested' \
                 AND event_seq < ?2 ORDER BY event_seq DESC LIMIT 1",
                (room.as_str(), before),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Personas who finished a turn in this room in a beat after the beat
    /// of event `seq` (a vote's call): they were asked with the vote open.
    /// An event with no beat counts every turn after it.
    pub fn spoke_after_beat_of(
        &self,
        room: &RoomId,
        seq: i64,
    ) -> Result<Vec<PersonaId>, StoreError> {
        let (sql, beat) = match self.beat_of(room, seq)? {
            Some((d, r)) => (
                "SELECT DISTINCT persona_id FROM turns WHERE session_id = ?1 AND phase = 'spoken' \
                 AND (day > ?2 OR (day = ?2 AND round > ?3)) ORDER BY persona_id",
                (i64::from(d), i64::from(r)),
            ),
            None => (
                "SELECT DISTINCT persona_id FROM turns WHERE session_id = ?1 AND phase = 'spoken' \
                 AND event_seq > ?2 AND ?3 = ?3 ORDER BY persona_id",
                (seq, 0),
            ),
        };
        let mut stmt = self.conn().prepare(sql)?;
        let rows = stmt.query_map((room.as_str(), beat.0, beat.1), |r| {
            Ok(PersonaId::new(r.get::<_, String>(0)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The whispers to `persona` recorded with `from <= seq < before`,
    /// oldest first: those sent since its last beat began and before this
    /// one did.
    pub fn whispers_to_between(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        from: i64,
        before: i64,
    ) -> Result<Vec<Whisper>, StoreError> {
        self.whispers_where(
            "w.to_id = ?2 AND w.event_seq >= ?3 AND w.event_seq < ?4",
            &[&room.as_str(), &persona.as_str(), &from, &before],
        )
    }

    /// [`Store::commons_latest`] as the room stood before event `before`.
    pub fn commons_latest_before(
        &self,
        room: &RoomId,
        n: u32,
        before: i64,
    ) -> Result<Vec<CommonsNote>, StoreError> {
        self.commons_latest_upto(room, n, before)
    }
}

// Reply reaches requester; operator broadcast (2026-11-07)
/// Mustafa's words to one persona not yet shown in its turns: its
/// `from_human` memory written with a `human.replied` or `operator.said`
/// that no `human.shown` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanWords {
    /// The memory's `seq` (requester learns outcome: merged with
    /// [`Outcome`]s in event order).
    pub seq: i64,
    /// The persona's memory of the words (the delivery's identity).
    pub memory_id: MemoryId,
    /// The `human.replied` or `operator.said`.
    pub cause: EventId,
    pub text: String,
    /// For a reply: the action it answers and the request's subject and
    /// body (as the persona wrote them). `None` for `operator.said`.
    pub action_id: Option<String>,
    pub subject: Option<String>,
    pub body: Option<String>,
}

impl Store {
    /// [`HumanWords`] for `persona` in `room` written before event
    /// `before`, oldest first. Derived from the log alone, so a resume or a
    /// replay sees the same; a reply recorded before `human.shown` existed
    /// is still unshown.
    pub fn human_words_unshown(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        before: i64,
    ) -> Result<Vec<HumanWords>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT json_extract(m.json, '$.payload.memory_id'), c.id, m.seq, \
             json_extract(m.json, '$.payload.text'), \
             json_extract(c.json, '$.payload.action_id'), \
             (SELECT CASE json_type(a.json, '$.payload.payload.subject') \
              WHEN 'text' THEN json_extract(a.json, '$.payload.payload.subject') END FROM events a \
              WHERE a.session_id = ?1 AND a.kind = 'action.requested' \
              AND json_extract(a.json, '$.payload.action_id') = \
                  json_extract(c.json, '$.payload.action_id') ORDER BY a.seq LIMIT 1), \
             (SELECT CASE json_type(a.json, '$.payload.payload.body') \
              WHEN 'text' THEN json_extract(a.json, '$.payload.payload.body') END FROM events a \
              WHERE a.session_id = ?1 AND a.kind = 'action.requested' \
              AND json_extract(a.json, '$.payload.action_id') = \
                  json_extract(c.json, '$.payload.action_id') ORDER BY a.seq LIMIT 1) \
             FROM events m JOIN events c ON c.id = m.caused_by \
             WHERE m.session_id = ?1 AND m.kind = 'memory.written' AND m.seq < ?3 \
             AND c.kind IN ('human.replied', 'operator.said') \
             AND json_extract(m.json, '$.payload.kind') = 'from_human' \
             AND json_extract(m.json, '$.payload.persona_id') = ?2 \
             AND NOT EXISTS (SELECT 1 FROM events s WHERE s.session_id = ?1 \
                 AND s.kind = 'human.shown' \
                 AND json_extract(s.json, '$.payload.memory_id') = \
                     json_extract(m.json, '$.payload.memory_id')) \
             ORDER BY m.seq",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![room.as_str(), persona.as_str(), before],
            |r| {
                Ok(HumanWords {
                    memory_id: MemoryId::new(r.get::<_, String>(0)?),
                    cause: EventId::new(r.get::<_, String>(1)?),
                    seq: r.get(2)?,
                    text: r.get(3)?,
                    action_id: r.get(4)?,
                    subject: r.get(5)?,
                    body: r.get(6)?,
                })
            },
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

// Requester learns outcome (2026-11-07)
/// Mustafa's decision on one of a persona's requests not yet shown in its
/// turns: an `action.approved` / `action.denied` of an action it requested
/// that no `outcome.shown` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The decision's `seq` (event order beside [`HumanWords`]).
    pub seq: i64,
    /// The `action.approved` or `action.denied`.
    pub decision: EventId,
    pub action_id: ActionId,
    pub approved: bool,
    /// The deny reason, or the approve note, as the operator wrote it.
    pub note: Option<String>,
    /// Whether the outbox recorded `action.sent` for it before `before`.
    pub sent: bool,
    /// The request's subject and body (as the persona wrote them).
    pub subject: Option<String>,
    pub body: Option<String>,
}

impl Store {
    /// [`Outcome`]s for `persona` in `room` decided before event `before`,
    /// oldest first. Derived from the log alone, so a resume or a replay
    /// sees the same; a decision recorded before `outcome.shown` existed is
    /// still unshown.
    pub fn outcomes_unshown(
        &self,
        room: &RoomId,
        persona: &PersonaId,
        before: i64,
    ) -> Result<Vec<Outcome>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT d.seq, d.id, json_extract(d.json, '$.payload.action_id'), \
             d.kind = 'action.approved', \
             CASE d.kind WHEN 'action.approved' THEN json_extract(d.json, '$.payload.note') \
                 ELSE json_extract(d.json, '$.payload.reason') END, \
             EXISTS (SELECT 1 FROM events x WHERE x.kind = 'action.sent' AND x.seq < ?3 \
                 AND json_extract(x.json, '$.payload.action_id') = \
                     json_extract(d.json, '$.payload.action_id')), \
             CASE json_type(a.json, '$.payload.payload.subject') \
                 WHEN 'text' THEN json_extract(a.json, '$.payload.payload.subject') END, \
             CASE json_type(a.json, '$.payload.payload.body') \
                 WHEN 'text' THEN json_extract(a.json, '$.payload.payload.body') END \
             FROM events d JOIN events a ON a.id = d.caused_by \
             WHERE d.session_id = ?1 AND d.seq < ?3 \
             AND d.kind IN ('action.approved', 'action.denied') \
             AND a.kind = 'action.requested' \
             AND json_extract(a.json, '$.payload.requested_by') = ?2 \
             AND NOT EXISTS (SELECT 1 FROM events s WHERE s.session_id = ?1 \
                 AND s.kind = 'outcome.shown' AND s.caused_by = d.id) \
             ORDER BY d.seq",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![room.as_str(), persona.as_str(), before],
            |r| {
                Ok(Outcome {
                    seq: r.get(0)?,
                    decision: EventId::new(r.get::<_, String>(1)?),
                    action_id: ActionId::new(r.get::<_, String>(2)?),
                    approved: r.get(3)?,
                    note: r.get(4)?,
                    sent: r.get(5)?,
                    subject: r.get(6)?,
                    body: r.get(7)?,
                })
            },
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
