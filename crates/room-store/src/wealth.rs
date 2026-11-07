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
