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
