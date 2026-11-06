//! v1 Task 1 (D33, R3): `room upgrade`, a v0 `room.db` replayed into a new
//! file with the current schema.
//!
//! The old file is opened read-only and is the rollback; nothing is
//! written to it. Every event is imported unchanged (seq, id, ts, body), so
//! the projections are rebuilt by the same [`crate::project`] as live
//! appends. Then every old table is compared with the new one over the old
//! table's columns (identity tables gained the room in their keys and
//! `rules` gained a `session_id` column; nothing else changed), which
//! verifies every room at once. Last, the operator's `store.upgraded`
//! marker is appended: an ordinary event, so a replay of the new DB keeps
//! it.

use std::path::Path;
use std::sync::Arc;

use rusqlite::{Connection, OpenFlags};

use room_core::event::{Actor, Event};
use room_core::id::{IdGen, RoomId};
use room_core::json::to_canonical_string;
use room_core::kinds::{EventKind, StoreUpgraded};
use room_core::time::Clock;

use crate::{Store, StoreError, cell, user_version};

/// The only schema `room upgrade` reads: v0's.
const FROM_VERSION: u32 = 1;

/// One room of the upgraded DB and how many of its events were replayed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomCount {
    pub room: RoomId,
    pub events: u64,
}

/// A finished upgrade: the new store (marker appended) and what was moved.
pub struct Upgraded {
    pub store: Store,
    pub from_user_version: u32,
    pub events_replayed: u64,
    /// Every room in the new DB, in start order.
    pub rooms: Vec<RoomCount>,
    /// The `store.upgraded` event.
    pub marker: Event,
}

/// Replays the v0 database `from` into the new file `to`.
///
/// Refuses ([`StoreError::Refused`]), creating nothing, when `to` exists or
/// `from` is not a v0 database. Any later failure removes the half-written
/// `to` (and its WAL side files); `from` is never written.
pub fn upgrade(
    from: &Path,
    to: &Path,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdGen>,
) -> Result<Upgraded, StoreError> {
    if to.exists() {
        return Err(StoreError::Refused(format!(
            "{} exists; upgrade writes only into a new database",
            to.display()
        )));
    }
    if !from.is_file() {
        return Err(StoreError::Refused(format!(
            "{} is not a database file",
            from.display()
        )));
    }
    let old = Connection::open_with_flags(
        from,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let found = user_version(&old)?;
    // v2 Task 3: a v1 room.db (schema 2 up to the current one) is not
    // replayed: any writing command migrates it in place on open, and the
    // first start with a pool records its genes (D52).
    if found > FROM_VERSION && found <= crate::SCHEMA_VERSION {
        return Err(StoreError::Refused(format!(
            "{} has schema version {found}; it needs no `room upgrade`: `room resume` or \
             `room run` migrates it in place, and records the genes at its first start with \
             a model pool",
            from.display()
        )));
    }
    if found != FROM_VERSION {
        return Err(StoreError::Refused(format!(
            "{} has schema version {found}; only a v0 room.db (version {FROM_VERSION}) is upgraded",
            from.display()
        )));
    }
    // One read snapshot of the old file for the events and the comparison.
    old.execute_batch("BEGIN")?;
    let events = old_events(&old)?;
    let result = replay(&old, &events, to, clock, ids);
    let _ = old.execute_batch("COMMIT");
    if result.is_err() {
        for suffix in ["", "-wal", "-shm"] {
            let mut p = to.as_os_str().to_owned();
            p.push(suffix);
            let _ = std::fs::remove_file(p);
        }
    }
    result
}

fn old_events(old: &Connection) -> Result<Vec<Event>, StoreError> {
    let mut stmt = old.prepare("SELECT json FROM events ORDER BY seq")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    rows.map(|json| Ok(serde_json::from_str(&json?)?)).collect()
}

fn replay(
    old: &Connection,
    events: &[Event],
    to: &Path,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdGen>,
) -> Result<Upgraded, StoreError> {
    let mut store = Store::open(to, clock, ids)?;
    for e in events {
        store.import(e).map_err(|err| {
            StoreError::Refused(format!("replay stopped at seq {}: {err}", e.seq))
        })?;
    }
    for table in tables(old)? {
        compare_table(old, store.conn(), &table)?;
    }
    let events_replayed = u64::try_from(events.len()).unwrap_or(u64::MAX);
    let mut rooms = vec![];
    for room in store.room_ids()? {
        let n: i64 = store.conn().query_row(
            "SELECT COUNT(*) FROM events WHERE session_id = ?1",
            [room.as_str()],
            |r| r.get(0),
        )?;
        rooms.push(RoomCount {
            room,
            events: u64::try_from(n).unwrap_or_default(),
        });
    }
    let marker = store.new_event(
        Actor::operator(),
        EventKind::StoreUpgraded(StoreUpgraded {
            from_user_version: FROM_VERSION,
            events_replayed,
        }),
    );
    let marker = store.append(marker)?;
    Ok(Upgraded {
        store,
        from_user_version: FROM_VERSION,
        events_replayed,
        rooms,
        marker,
    })
}

fn tables(conn: &Connection) -> Result<Vec<String>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type = 'table' \
         AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )?;
    let names = stmt.query_map([], |r| r.get(0))?;
    Ok(names.collect::<Result<_, _>>()?)
}

fn columns(conn: &Connection, table: &str) -> Result<Vec<String>, StoreError> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid")?;
    let names = stmt.query_map([table], |r| r.get(0))?;
    Ok(names.collect::<Result<_, _>>()?)
}

/// `table`'s rows over `cols`, each a canonical JSON array, in column order.
fn rows(conn: &Connection, table: &str, cols: &[String]) -> Result<Vec<String>, StoreError> {
    let list = cols.join(", ");
    let mut stmt = conn.prepare(&format!("SELECT {list} FROM {table} ORDER BY {list}"))?;
    let mut rows = stmt.query([])?;
    let mut out = vec![];
    while let Some(row) = rows.next()? {
        let values = (0..cols.len())
            .map(|i| row.get_ref(i).map(cell))
            .collect::<Result<Vec<_>, _>>()?;
        out.push(to_canonical_string(&values)?);
    }
    Ok(out)
}

/// The new table holds exactly the old rows, over the old columns.
fn compare_table(old: &Connection, new: &Connection, table: &str) -> Result<(), StoreError> {
    let cols = columns(old, table)?;
    let new_cols = columns(new, table)?;
    if let Some(missing) = cols.iter().find(|c| !new_cols.contains(c)) {
        return Err(StoreError::Corrupt(format!(
            "upgrade: {table}.{missing} has no column in the new schema"
        )));
    }
    let (before, after) = (rows(old, table, &cols)?, rows(new, table, &cols)?);
    if before != after {
        let first = before
            .iter()
            .zip(&after)
            .position(|(a, b)| a != b)
            .unwrap_or(before.len().min(after.len()));
        return Err(StoreError::Corrupt(format!(
            "upgrade: {table} differs after replay ({} rows before, {} after; first difference at \
             row {first})",
            before.len(),
            after.len()
        )));
    }
    Ok(())
}
