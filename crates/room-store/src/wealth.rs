//! Coin reads over `wealth_ledger` (v3 Task 1). A balance is the sum of a
//! room's ledger deltas for an account; nothing here writes.

use std::collections::BTreeMap;

use room_core::id::RoomId;
use room_core::kinds::Account;

use crate::{Store, StoreError};

/// The ledger account string of `account`: `treasury` or `p:<persona_id>`.
pub fn account_key(account: &Account) -> String {
    match account {
        Account::Treasury => "treasury".to_owned(),
        Account::Persona(id) => format!("p:{id}"),
        // v4 Task 1: a `{"room": …}` half is this log's own treasury row;
        // the named room books the other half in its own log.
        Account::Room(_) => "treasury".to_owned(),
    }
}

/// One `wealth_ledger` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerRow {
    pub event_seq: i64,
    pub line: i64,
    pub day: Option<u32>,
    pub account: String,
    pub delta: i64,
    pub kind: String,
}

impl Store {
    /// Every account the room's ledger has touched, with its balance.
    pub fn balances(&self, room: &RoomId) -> Result<BTreeMap<String, i64>, StoreError> {
        self.balances_before(room, i64::MAX)
    }

    /// As [`Store::balances`], over the rows of events with `seq < seq`.
    pub fn balances_before(
        &self,
        room: &RoomId,
        seq: i64,
    ) -> Result<BTreeMap<String, i64>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT account, SUM(delta) FROM wealth_ledger \
             WHERE session_id = ?1 AND event_seq < ?2 GROUP BY account ORDER BY account",
        )?;
        let rows = stmt.query_map((room.as_str(), seq), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// One account's balance (0 when it has no rows).
    pub fn balance(&self, room: &RoomId, account: &Account) -> Result<i64, StoreError> {
        Ok(self.conn().query_row(
            "SELECT COALESCE(SUM(delta), 0) FROM wealth_ledger \
             WHERE session_id = ?1 AND account = ?2",
            (room.as_str(), account_key(account)),
            |r| r.get(0),
        )?)
    }

    /// The room's ledger rows in log order, of sim `day` only when given.
    pub fn ledger_rows(
        &self,
        room: &RoomId,
        day: Option<u32>,
    ) -> Result<Vec<LedgerRow>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT event_seq, line, day, account, delta, kind FROM wealth_ledger \
             WHERE session_id = ?1 AND (?2 IS NULL OR day = ?2) ORDER BY event_seq, line",
        )?;
        let rows = stmt.query_map((room.as_str(), day), |r| {
            Ok(LedgerRow {
                event_seq: r.get(0)?,
                line: r.get(1)?,
                day: r.get(2)?,
                account: r.get(3)?,
                delta: r.get(4)?,
                kind: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

// v3 Task 2
impl Store {
    /// The author of commons note `note_id` in `room`, or `None` when the
    /// room has no such note (a citation of another room's note names
    /// nobody here).
    pub fn commons_author(
        &self,
        room: &RoomId,
        note_id: &str,
    ) -> Result<Option<room_core::id::PersonaId>, StoreError> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn()
            .query_row(
                "SELECT persona_id FROM commons WHERE session_id = ?1 AND note_id = ?2",
                [room.as_str(), note_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(room_core::id::PersonaId::new))
    }
}

// v3.2 Task 2
impl Store {
    /// Whether `id` is named, as a whole JSON string, by one of `room`'s
    /// records that mint ids personas can point at (norms, votes, jobs,
    /// claims, loans, pacts, foundings, petitions, envoys). Memories,
    /// events and notes are [`Store::is_commons_cite`].
    pub fn room_names_id(&self, room: &RoomId, id: &str) -> Result<bool, StoreError> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE session_id = ?1 \
             AND kind IN ('norm.proposed', 'norm.passed', 'vote.called', 'job.posted', \
             'claim.filed', 'loan.made', 'pact.proposed', 'founding.proposed', \
             'petition.filed', 'envoy.sent') \
             AND instr(json, '\"' || ?2 || '\"') > 0)",
            [room.as_str(), id],
            |r| r.get(0),
        )?)
    }
}

// v3 Task 2
impl Store {
    /// Events of the given `kinds` recorded in `room` under sim `day`, in
    /// `seq` order (the envelope's `day`).
    pub fn events_on_day(
        &self,
        room: &RoomId,
        kinds: &[&str],
        day: u32,
    ) -> Result<Vec<room_core::event::Event>, StoreError> {
        if kinds.is_empty() {
            return Ok(vec![]);
        }
        let marks = vec!["?"; kinds.len()].join(", ");
        let sql = format!(
            "SELECT json FROM events WHERE kind IN ({marks}) AND session_id = ?{a} \
             AND json_extract(json, '$.day') = ?{b} ORDER BY seq",
            a = kinds.len() + 1,
            b = kinds.len() + 2
        );
        let mut params: Vec<&str> = kinds.to_vec();
        params.push(room.as_str());
        let mut stmt = self.conn().prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::params_from_iter(
                params
                    .iter()
                    .map(|p| rusqlite::types::Value::Text((*p).to_owned()))
                    .chain([rusqlite::types::Value::Integer(i64::from(day))]),
            ),
            |r| r.get::<_, String>(0),
        )?;
        rows.map(|json| Ok(serde_json::from_str(&json?)?)).collect()
    }
}

// v3 Task 2
impl Store {
    /// The id of the event at `seq` (a resumed day's `day.started` is known
    /// by its seq).
    pub fn event_id_at(&self, seq: i64) -> Result<Option<room_core::id::EventId>, StoreError> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn()
            .query_row("SELECT id FROM events WHERE seq = ?1", [seq], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .map(room_core::id::EventId::new))
    }
}

// v3 Task 5
impl Store {
    /// The `seq` of `day`'s `day.ended` in `room`, if it has ended.
    pub fn day_ended_seq(&self, room: &RoomId, day: u32) -> Result<Option<i64>, StoreError> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn()
            .query_row(
                "SELECT seq FROM events WHERE session_id = ?1 AND kind = 'day.ended' \
                 AND json_extract(json, '$.payload.day') = ?2 ORDER BY seq LIMIT 1",
                (room.as_str(), day),
                |r| r.get(0),
            )
            .optional()?)
    }
}

// v3 Task 5
impl Store {
    /// Events of the given `kinds` in `room` under any sim day up to and
    /// including `day`, in `seq` order.
    pub fn events_up_to_day(
        &self,
        room: &RoomId,
        kinds: &[&str],
        day: u32,
    ) -> Result<Vec<room_core::event::Event>, StoreError> {
        let mut out = vec![];
        for d in 0..=day {
            out.extend(self.events_on_day(room, kinds, d)?);
        }
        out.sort_by_key(|e| e.seq);
        Ok(out)
    }
}

// v3.1 Task 3
impl Store {
    /// The `seq` of the latest completed `turn.requested` before `before`
    /// of any of `seats` (`(room, persona)`: a guest's turns here and at
    /// home). Completed: its turn has a `turn.spoken` (a pass records one
    /// too); a turn cut off by a stop or a failed call does not count.
    /// (v3.1 review fix, item 2.)
    pub fn prev_turn_requested(
        &self,
        seats: &[(&RoomId, &room_core::id::PersonaId)],
        before: i64,
    ) -> Result<Option<i64>, StoreError> {
        let mut best: Option<i64> = None;
        for (room, persona) in seats {
            let mut stmt = self.conn().prepare(
                "SELECT event_seq, turn_id, phase FROM turns WHERE session_id = ?1 \
                 AND persona_id = ?2 AND event_seq < ?3 ORDER BY event_seq",
            )?;
            let rows = stmt.query_map((room.as_str(), persona.as_str(), before), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            let mut requested: Vec<(i64, Option<String>)> = vec![];
            let mut spoken: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
            for row in rows {
                let (seq, turn, phase) = row?;
                if phase == "spoken" {
                    if let Some(t) = turn {
                        spoken.insert(t);
                    }
                } else if phase == "requested" {
                    requested.push((seq, turn));
                }
            }
            let done = requested
                .iter()
                .rev()
                .find(|(_, t)| t.as_ref().is_some_and(|t| spoken.contains(t)))
                .map(|(seq, _)| *seq);
            best = best.max(done);
        }
        Ok(best)
    }

    // v3.1 review fix (item 1)
    /// The `seq` of `persona`'s row in `room` (its birth or arrival there).
    pub fn persona_row_seq(
        &self,
        room: &RoomId,
        persona: &room_core::id::PersonaId,
    ) -> Result<Option<i64>, StoreError> {
        Ok(self.conn().query_row(
            "SELECT MAX(event_seq) FROM personas WHERE session_id = ?1 AND persona_id = ?2",
            (room.as_str(), persona.as_str()),
            |r| r.get(0),
        )?)
    }

    // v3.1 review fix (item 3)
    /// Every persona the room ever held (living, retired, departed), by
    /// id, with the name it was born or arrived with.
    pub fn persona_names(
        &self,
        room: &RoomId,
    ) -> Result<BTreeMap<room_core::id::PersonaId, String>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT persona_id, name FROM personas WHERE session_id = ?1 ORDER BY event_seq",
        )?;
        let rows = stmt.query_map([room.as_str()], |r| {
            Ok((
                room_core::id::PersonaId::new(r.get::<_, String>(0)?),
                r.get::<_, String>(1)?,
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// `account`'s ledger rows in `room` after event `after`, with the
    /// event behind each, in log order.
    pub fn account_moves(
        &self,
        room: &RoomId,
        account: &Account,
        after: i64,
    ) -> Result<Vec<(i64, room_core::event::Event)>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT l.delta, e.json FROM wealth_ledger l JOIN events e ON e.seq = l.event_seq \
             WHERE l.session_id = ?1 AND l.account = ?2 AND l.event_seq > ?3 \
             ORDER BY l.event_seq, l.line",
        )?;
        let rows = stmt.query_map((room.as_str(), account_key(account), after), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (delta, json) = row?;
            Ok((delta, serde_json::from_str(&json)?))
        })
        .collect()
    }

    /// `account`'s balance in `room` over the ledger rows of events with
    /// `seq <= upto`.
    pub fn balance_upto(
        &self,
        room: &RoomId,
        account: &Account,
        upto: i64,
    ) -> Result<i64, StoreError> {
        Ok(self.conn().query_row(
            "SELECT COALESCE(SUM(delta), 0) FROM wealth_ledger \
             WHERE session_id = ?1 AND account = ?2 AND event_seq <= ?3",
            (room.as_str(), account_key(account), upto),
            |r| r.get(0),
        )?)
    }

    /// The event with id `id`, if the log holds it.
    pub fn event_by_id(
        &self,
        id: &room_core::id::EventId,
    ) -> Result<Option<room_core::event::Event>, StoreError> {
        use rusqlite::OptionalExtension;
        let json: Option<String> = self
            .conn()
            .query_row(
                "SELECT json FROM events WHERE id = ?1",
                [id.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        json.map(|j| Ok(serde_json::from_str(&j)?)).transpose()
    }
}
