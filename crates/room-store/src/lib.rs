//! SQLite store: migrations, append-only projections and replay (v0 Task 3;
//! evolution-room schema since retarget Task 2).
//!
//! `rusqlite` with bundled SQLite (as-built "Decisions for Wave 3"). The
//! store is synchronous; async callers use `spawn_blocking` or a writer
//! thread.

mod project;
mod society; // v3 Task 1
mod wealth; // v3 Task 1
// v0 Task 6
mod queries;
mod schema;
// v1 Task 1
mod upgrade;
// v1 Task 8
mod outbox;
// v2.2 Task 4
mod strength;
pub use strength::{
    MAX as STRENGTH_MAX, MIN as STRENGTH_MIN, STEP as STRENGTH_STEP, StrengthAsOf, StrengthChange,
};

use std::path::Path;
use std::sync::Arc;

use rusqlite::types::{Value, ValueRef};
use rusqlite::{OptionalExtension, Transaction, params_from_iter};

use room_core::event::{Actor, ActorKind, Event, NewEvent};
use room_core::id::{ActionId, IdGen, RoomId, SessionId, UlidGen}; // v1 Task 9: RoomId
use room_core::json::{CanonicalError, to_canonical_string};
use room_core::kinds::{ActionApproved, ActionDenied, EventKind, MemoryKind};
use room_core::time::{Clock, SystemClock};

pub use project::{Row, project};
// v0 Task 6
pub use queries::{BallotRow, CurrentRule, LivingPersona, OpenVote, SpokenTurn, ToolResultRow};
// v0 Task 7
pub use queries::HeardTurn;
pub use queries::{DayTurn, Memory}; // v2.1 Task 7
// v0 Task 8
pub use queries::{BornPersona, OpenDay, PersonaVersion, RoomRow};
// v0 Task 10
pub use queries::ModelSwitch;
pub use queries::{PersonaRow, RetiredPersona, VersionDay, VitalityRow}; // v2 Task 3
// v0 Task 11
pub use queries::{ActionRequest, PauseRow};
// v0 Task 12 fix round 1
pub use queries::{resumed_after, spent_since}; // v1 Task 2: spent_since
// v1 Task 1
pub use upgrade::{RoomCount, Upgraded, upgrade};
pub use wealth::{LedgerRow, account_key}; // v3 Task 1
// v1 Task 2 (R4)
mod shared;
pub use queries::OpenReservation;
// v1 Task 4
pub use queries::CommonsNote;
// v1 Task 7
pub use queries::QuarantineNotice;
// Final whole-branch review C1
pub use queries::FailureStreak;
// v2 Task 5
pub use queries::ChildWish;
// v2.1 Task 1
pub use queries::CompanyChange;
// v2.1 Task 2
// v2.1 Task 3
pub use queries::{ActiveNorm, NormProposal, NormState};
// v2.1 Task 4
pub use queries::Whisper;
// v2.2 Task 2
pub use queries::PersonaGenes;
// reply reaches requester
pub use queries::HumanWords;
// requester learns outcome
pub use queries::Outcome;
// v1 Task 8
pub use outbox::{EmailToSend, SendStatus, digest_started, emails_to_send};
/// v1 Task 2: the connection type [`Store::append_computed`] hands its
/// builder (the budget gate reads spend through it).
pub use rusqlite::Connection;
pub use shared::{SharedStore, StoreGuard};
pub use society::budget_share; // v3 Task 6

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Canonical(#[from] CanonicalError),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    /// An identity or state check failed; nothing was written.
    #[error("refused: {0}")]
    Refused(String),
    #[error("corrupt store: {0}")]
    Corrupt(String),
    // v1 Task 1 (D33)
    /// The database is a v0 `room.db` (user_version 1). It is never
    /// migrated in place: `room upgrade` replays it into a new file. (v1
    /// Task 2: later versions, 2 on, migrate in place.)
    #[error(
        "room.db has schema version {found}, this room needs {SCHEMA_VERSION}; \
         run `room upgrade --from <old.db> --to <new.db>` and point paths.db at the new file \
         (the old file is kept as the rollback)"
    )]
    NeedsUpgrade { found: u32 },
}

// v1 Task 1
/// The schema version (`PRAGMA user_version`) this code creates.
pub const SCHEMA_VERSION: u32 = 17; // v4 Task 1: 17. // v3 Task 8: 16. // v3 Task 1: 15. // v2.2 Task 2: 14. // v2.1 Task 4: 13. // v2.1 Task 3: 12. // v2 Task 4: 11. // v2 Task 1: 10 (after main's chronicler 9). // v1 Task 2: migration 3; v1 Task 4: 4; v1 Task 5: 5; v1 Task 6: 6; v1 Task 7: 7; v1 Task 8: 8; chronicler: 9
// v1 Task 2
/// The v0 schema: the only version `room upgrade` reads and `Store::open`
/// refuses.
pub const V0_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Approve,
    Deny,
}

pub struct Store {
    conn: Connection,
    clock: Arc<dyn Clock>,
    ids: Arc<dyn IdGen>,
    // v2.2 Task 5 (G16)
    /// The trait library readers name atoms with (the report's `## Traits`
    /// section, the web view). An operational input like `paths.traits`
    /// itself: never written to a table, and it changes no stored byte.
    traits: Option<Arc<room_core::traits::TraitLibrary>>,
}

const MIGRATIONS: &[&str] = &[
    schema::V1,
    schema::V2,  // v1 Task 1
    schema::V3,  // v1 Task 2
    schema::V4,  // v1 Task 4
    schema::V5,  // v1 Task 5
    schema::V6,  // v1 Task 6
    schema::V7,  // v1 Task 7
    schema::V8,  // v1 Task 8
    schema::V9,  // chronicler
    schema::V10, // v2 Task 1
    schema::V11, // v2 Task 4
    schema::V12, // v2.1 Task 3
    schema::V13, // v2.1 Task 4
    schema::V14, // v2.2 Task 2
    schema::V15, // v3 Task 1
    schema::V16, // v3 Task 8
    schema::V17, // v4 Task 1
];
// v1 Task 1: one migration per schema version.
const _: () = assert!(MIGRATIONS.len() == SCHEMA_VERSION as usize);

impl Store {
    /// Opens (or creates) a file store in WAL mode and runs migrations.
    pub fn open(
        path: impl AsRef<Path>,
        clock: Arc<dyn Clock>,
        ids: Arc<dyn IdGen>,
    ) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        // v1 Task 1: refuse an old schema before anything (even the WAL
        // pragma) touches the file.
        refuse_old_schema(&conn)?;
        let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        if mode != "wal" {
            return Err(StoreError::Corrupt(format!(
                "journal_mode is {mode}, not wal"
            )));
        }
        Self::init(conn, clock, ids)
    }

    // v1 Task 9 (D31)
    /// Opens an existing file store for reading only: the connection is
    /// `SQLITE_OPEN_READ_ONLY` (it cannot create, migrate, checkpoint or
    /// write the file) and `PRAGMA query_only = ON`. Nothing is migrated:
    /// a schema other than [`SCHEMA_VERSION`] is refused (a writing
    /// command migrates it first). The web view and `room read --follow`
    /// read through this; it is never a service's write store.
    pub fn open_read_only(
        path: impl AsRef<Path>,
        clock: Arc<dyn Clock>,
        ids: Arc<dyn IdGen>,
    ) -> Result<Self, StoreError> {
        use rusqlite::OpenFlags;
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags)?;
        conn.execute_batch("PRAGMA query_only = ON; PRAGMA busy_timeout = 5000;")?;
        refuse_old_schema(&conn)?;
        let found = user_version(&conn)?;
        if found != SCHEMA_VERSION {
            return Err(StoreError::Refused(format!(
                "room.db has schema version {found}, this binary reads {SCHEMA_VERSION}; \
                 a read-only open never migrates (any writing command, e.g. `room run`, does)"
            )));
        }
        Ok(Self {
            conn,
            clock,
            ids,
            traits: None,
        })
    }

    // v1 Task 9
    /// True when this store's connection cannot write: opened read-only,
    /// or `query_only` is on.
    pub fn refuses_writes(&self) -> bool {
        let ro = self.conn.is_readonly(rusqlite::MAIN_DB).unwrap_or(false);
        let q: bool = self
            .conn
            .query_row("PRAGMA query_only", [], |r| r.get(0))
            .unwrap_or(false);
        ro && q
    }

    pub fn open_in_memory(clock: Arc<dyn Clock>, ids: Arc<dyn IdGen>) -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?, clock, ids)
    }

    fn init(
        mut conn: Connection,
        clock: Arc<dyn Clock>,
        ids: Arc<dyn IdGen>,
    ) -> Result<Self, StoreError> {
        conn.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA recursive_triggers = ON; PRAGMA busy_timeout = 5000;",
        )?;
        migrate(&mut conn)?;
        Ok(Self {
            conn,
            clock,
            ids,
            traits: None,
        })
    }

    // v0 Task 11
    /// The directory holding the database file (the room's data dir);
    /// `None` for an in-memory store.
    pub fn data_dir(&self) -> Option<std::path::PathBuf> {
        let path = self.conn.path().filter(|p| !p.is_empty())?;
        Path::new(path).parent().map(Path::to_path_buf)
    }

    // v2.2 Task 5 (G16)
    /// Attaches the trait library `paths.traits` names, so the report and
    /// the web view can show atom texts and sources. `None` detaches it.
    pub fn set_traits(&mut self, lib: Option<Arc<room_core::traits::TraitLibrary>>) {
        self.traits = lib;
    }

    // v2.2 Task 5 (G16)
    /// The attached trait library, if any ([`Store::set_traits`]).
    pub fn traits(&self) -> Option<&room_core::traits::TraitLibrary> {
        self.traits.as_deref()
    }

    /// Read access for queries. History tables reject writes by trigger.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    pub fn ids(&self) -> &Arc<dyn IdGen> {
        &self.ids
    }

    /// A new event stamped by the injected clock and id generator.
    pub fn new_event(&self, actor: Actor, body: EventKind) -> NewEvent {
        NewEvent::new(&*self.clock, &*self.ids, actor, body)
    }

    pub fn last_seq(&self) -> Result<u64, StoreError> {
        let seq: i64 =
            self.conn
                .query_row("SELECT COALESCE(MAX(seq), 0) FROM events", [], |r| r.get(0))?;
        u64::try_from(seq).map_err(|_| StoreError::Corrupt(format!("negative seq {seq}")))
    }

    /// Assigns the next `seq` and writes the event and its projection rows
    /// in one transaction. Any failure writes nothing.
    pub fn append(&mut self, new: NewEvent) -> Result<Event, StoreError> {
        let tx = self.conn.transaction()?;
        let event = new.with_seq(next_seq(&tx)?);
        write(&tx, &event)?;
        tx.commit()?;
        Ok(event)
    }

    // v0 Task 10 fix round 1 (ruling D15)
    /// Appends `events` in order, each with the next `seq`, writing every
    /// event and its projection rows in ONE transaction: any refusal
    /// (trigger, check, identity rule) writes none of them. Ids are minted
    /// when each `NewEvent` is built, so later events may be `caused_by`
    /// earlier ones of the same batch.
    pub fn append_all(&mut self, events: Vec<NewEvent>) -> Result<Vec<Event>, StoreError> {
        let tx = self.conn.transaction()?;
        let mut out = Vec::with_capacity(events.len());
        for new in events {
            let event = new.with_seq(next_seq(&tx)?);
            write(&tx, &event)?;
            out.push(event);
        }
        tx.commit()?;
        Ok(out)
    }

    // v0 Task 12 fix round 1
    /// [`Store::append_all`] guarded by `cond`, checked inside the same
    /// `BEGIN IMMEDIATE` transaction (the write lock is taken first), so
    /// two processes cannot both pass the check and both append. `Ok(None)`
    /// when `cond` is false: nothing is written.
    pub fn append_all_if(
        &mut self,
        cond: impl FnOnce(&Connection) -> Result<bool, StoreError>,
        events: Vec<NewEvent>,
    ) -> Result<Option<Vec<Event>>, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !cond(&tx)? {
            return Ok(None);
        }
        let mut out = Vec::with_capacity(events.len());
        for new in events {
            let event = new.with_seq(next_seq(&tx)?);
            write(&tx, &event)?;
            out.push(event);
        }
        tx.commit()?;
        Ok(Some(out))
    }

    // v1 Task 2 (R4)
    /// Builds events from what the store holds and appends them, in ONE
    /// `BEGIN IMMEDIATE` transaction: the write lock is taken before
    /// `build` reads, so no other writer (another connection or process)
    /// can append between the read and the append. `build` also returns a
    /// value for the caller. Any error writes nothing.
    pub fn append_computed<T>(
        &mut self,
        build: impl FnOnce(&Connection) -> Result<(Vec<NewEvent>, T), StoreError>,
    ) -> Result<(Vec<Event>, T), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (events, value) = build(&tx)?;
        let mut out = Vec::with_capacity(events.len());
        for new in events {
            let event = new.with_seq(next_seq(&tx)?);
            write(&tx, &event)?;
            out.push(event);
        }
        tx.commit()?;
        Ok((out, value))
    }

    /// Writes an already-recorded event (replay). Its `seq` must be above
    /// every stored `seq`; gaps are allowed (a session slice).
    pub fn import(&mut self, event: &Event) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        let next = next_seq(&tx)?;
        if event.seq < next {
            return Err(StoreError::Refused(format!(
                "import seq {} is not above stored seq {}",
                event.seq,
                next - 1
            )));
        }
        write(&tx, event)?;
        tx.commit()?;
        Ok(())
    }

    /// Events in `seq` order, up to and including `until`.
    pub fn events(&self, until: Option<u64>) -> Result<Vec<Event>, StoreError> {
        let until = until.map_or(Ok(i64::MAX), |u| {
            i64::try_from(u).map_err(|_| StoreError::Corrupt(format!("seq {u} exceeds i64")))
        })?;
        self.read_events(
            "SELECT json FROM events WHERE seq <= ?1 ORDER BY seq",
            until,
        )
    }

    pub fn session_events(&self, session: &SessionId) -> Result<Vec<Event>, StoreError> {
        self.read_events(
            "SELECT json FROM events WHERE session_id = ?1 ORDER BY seq",
            session.as_str(),
        )
    }

    // Final whole-branch review M1
    /// The events that name no room (`session_id` null: `store.upgraded`,
    /// `digest.*`), in `seq` order: no room's `events.jsonl` holds them.
    pub fn roomless_events(&self) -> Result<Vec<Event>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT json FROM events WHERE session_id IS NULL ORDER BY seq")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|json| Ok(serde_json::from_str(&json?)?)).collect()
    }

    // v1 Task 9 (D31)
    /// `room`'s events with `seq > after`, in order: the tail query the
    /// web view's SSE stream and `room read transcript --follow` poll.
    pub fn events_after(&self, room: &RoomId, after: u64) -> Result<Vec<Event>, StoreError> {
        let after = i64::try_from(after)
            .map_err(|_| StoreError::Corrupt(format!("seq {after} exceeds i64")))?;
        let mut stmt = self
            .conn
            .prepare("SELECT json FROM events WHERE session_id = ?1 AND seq > ?2 ORDER BY seq")?;
        let rows = stmt.query_map((room.as_str(), after), |r| r.get::<_, String>(0))?;
        rows.map(|json| Ok(serde_json::from_str(&json?)?)).collect()
    }

    // News from outside
    /// `room`'s `news.arrived` and `news.failed` events (of sim `day`, by
    /// payload, when given), in `seq` order.
    pub fn news_events(&self, room: &RoomId, day: Option<u32>) -> Result<Vec<Event>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT json FROM events WHERE session_id = ?1 \
             AND kind IN ('news.arrived', 'news.failed') \
             AND (?2 IS NULL OR json_extract(json, '$.payload.day') = ?2) ORDER BY seq",
        )?;
        let rows = stmt.query_map((room.as_str(), day), |r| r.get::<_, String>(0))?;
        rows.map(|json| Ok(serde_json::from_str(&json?)?)).collect()
    }

    // v2.2 Task 5b (design v2.2 G18)
    /// The room's `floor.given` and `floor.spent` events, of sim `day` only
    /// when given, in `seq` order.
    pub fn floor_events(&self, room: &RoomId, day: Option<u32>) -> Result<Vec<Event>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT json FROM events WHERE session_id = ?1 \
             AND kind IN ('floor.given', 'floor.spent') \
             AND (?2 IS NULL OR json_extract(json, '$.payload.day') = ?2) ORDER BY seq",
        )?;
        let rows = stmt.query_map((room.as_str(), day), |r| r.get::<_, String>(0))?;
        rows.map(|json| Ok(serde_json::from_str(&json?)?)).collect()
    }

    // v1 Task 9
    /// The highest `seq` of `room`'s events (0 when it has none).
    pub fn room_last_seq(&self, room: &RoomId) -> Result<u64, StoreError> {
        let seq: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM events WHERE session_id = ?1",
            [room.as_str()],
            |r| r.get(0),
        )?;
        u64::try_from(seq).map_err(|_| StoreError::Corrupt(format!("negative seq {seq}")))
    }

    fn read_events(&self, sql: &str, arg: impl rusqlite::ToSql) -> Result<Vec<Event>, StoreError> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([arg], |r| r.get::<_, String>(0))?;
        rows.map(|json| Ok(serde_json::from_str(&json?)?)).collect()
    }

    /// The operator's approve/deny path (plan Decision 11). Refuses, and
    /// writes nothing, unless the action is `awaiting_approval`. The event
    /// joins the request's session and is caused by it.
    pub fn decide_action(
        &mut self,
        action_id: &ActionId,
        decision: Decision,
        note: Option<String>,
    ) -> Result<Event, StoreError> {
        let current: Option<(String, i64, Option<String>)> = self
            .conn
            .query_row(
                "SELECT a.state, r.event_seq, r.session_id FROM current_actions a \
                 JOIN actions r ON r.action_id = a.action_id AND r.state = 'awaiting_approval' \
                 WHERE a.action_id = ?1",
                [action_id.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((state, request_seq, session)) = current else {
            return Err(StoreError::Refused(format!("no action {action_id}")));
        };
        if state != "awaiting_approval" {
            return Err(StoreError::Refused(format!(
                "action {action_id} is already {state}"
            )));
        }
        let request_id: String =
            self.conn
                .query_row("SELECT id FROM events WHERE seq = ?1", [request_seq], |r| {
                    r.get(0)
                })?;
        let body = match decision {
            Decision::Approve => EventKind::ActionApproved(ActionApproved {
                action_id: action_id.clone(),
                note,
            }),
            Decision::Deny => EventKind::ActionDenied(ActionDenied {
                action_id: action_id.clone(),
                reason: note,
            }),
        };
        let mut new = self
            .new_event(Actor::operator(), body)
            .caused_by(room_core::id::EventId::new(request_id));
        if let Some(session) = session {
            new = new.session(SessionId::new(session));
        }
        self.append(new)
    }

    /// User tables, sorted by name.
    pub fn table_names(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' \
             AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )?;
        let names = stmt.query_map([], |r| r.get(0))?;
        Ok(names.collect::<Result<_, _>>()?)
    }

    /// Canonical dump of every table, rows ordered by all columns. Two
    /// stores with the same history produce identical bytes.
    pub fn dump(&self) -> Result<String, StoreError> {
        let mut out = String::new();
        for table in self.table_names()? {
            out.push_str(&format!("# {table}\n"));
            let stmt = self.conn.prepare(&format!("SELECT * FROM {table}"))?;
            let n = stmt.column_count();
            let order: Vec<String> = (1..=n).map(|i| i.to_string()).collect();
            drop(stmt);
            let mut stmt = self.conn.prepare(&format!(
                "SELECT * FROM {table} ORDER BY {}",
                order.join(", ")
            ))?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let values = (0..n)
                    .map(|i| row.get_ref(i).map(cell))
                    .collect::<Result<Vec<_>, _>>()?;
                out.push_str(&to_canonical_string(&values)?);
                out.push('\n');
            }
        }
        Ok(out)
    }
}

/// Rebuilds a fresh in-memory store from `events` (up to and including
/// `until`). Projections come from the same [`project`] as live appends.
pub fn rebuild(events: &[Event], until: Option<u64>) -> Result<Store, StoreError> {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let ids = Arc::new(UlidGen::new(clock.clone()));
    let mut store = Store::open_in_memory(clock, ids)?;
    for event in events.iter().filter(|e| until.is_none_or(|u| e.seq <= u)) {
        store.import(event)?;
    }
    Ok(store)
}

pub(crate) fn cell(v: ValueRef<'_>) -> serde_json::Value {
    match v {
        ValueRef::Null => serde_json::Value::Null,
        ValueRef::Integer(i) => i.into(),
        ValueRef::Real(f) => {
            serde_json::Number::from_f64(f).map_or(serde_json::Value::Null, Into::into)
        }
        ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned().into(),
        ValueRef::Blob(b) => {
            let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
            format!("x'{hex}'").into()
        }
    }
}

// v1 Task 1
/// `NeedsUpgrade` for a v0 database (user_version 1; 0 is a new, empty
/// file). v1 Task 2: from version 2 on, migrations run in place.
// v2 final fix wave (I4)
/// The schema version a writing [`Store::open`] of `path` would migrate
/// from: `Some(found)` when the file exists and is older than
/// [`SCHEMA_VERSION`] (0 for an empty file), `None` when there is nothing
/// to migrate (no file, already current, or a v0/newer file that `open`
/// refuses untouched). Read-only: never creates, migrates or writes.
pub fn pending_migration(path: impl AsRef<Path>) -> Result<Option<u32>, StoreError> {
    use rusqlite::OpenFlags;
    let path = path.as_ref();
    if !path.is_file() {
        return Ok(None);
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)?;
    conn.execute_batch("PRAGMA busy_timeout = 5000;")?;
    let found = user_version(&conn)?;
    Ok((found < SCHEMA_VERSION && found != V0_SCHEMA_VERSION).then_some(found))
}

fn refuse_old_schema(conn: &Connection) -> Result<(), StoreError> {
    let found = user_version(conn)?;
    if found == V0_SCHEMA_VERSION {
        return Err(StoreError::NeedsUpgrade { found });
    }
    if found > SCHEMA_VERSION {
        return Err(StoreError::Corrupt(format!(
            "schema version {found} is newer than this room ({SCHEMA_VERSION})"
        )));
    }
    Ok(())
}

pub(crate) fn user_version(conn: &Connection) -> Result<u32, StoreError> {
    let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    u32::try_from(v).map_err(|_| StoreError::Corrupt(format!("user_version {v}")))
}

fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    refuse_old_schema(conn)?;
    let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let current = usize::try_from(current)
        .map_err(|_| StoreError::Corrupt(format!("user_version {current}")))?;
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        let tables: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' \
                 AND name NOT LIKE 'sqlite_%' AND name NOT IN \
                 (SELECT tbl_name FROM sqlite_master WHERE type = 'trigger' \
                  AND name LIKE '%_no_update')",
            )?;
            stmt.query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        for table in tables {
            tx.execute_batch(&schema::append_only_triggers(&table))?;
        }
        tx.execute_batch(&format!("PRAGMA user_version = {}", i + 1))?;
        tx.commit()?;
    }
    Ok(())
}

// v1 Task 8
/// The actor id of every send event (`system/outbox`).
pub const OUTBOX_ACTOR: &str = "outbox";

// v1 Task 8
fn is_send(body: &EventKind) -> bool {
    matches!(
        body,
        EventKind::ActionSendStarted(_)
            | EventKind::ActionSent(_)
            | EventKind::ActionSendFailed(_)
            | EventKind::DigestSendStarted(_)
            | EventKind::DigestSent(_)
            | EventKind::DigestSendFailed(_)
    )
}

fn next_seq(tx: &Transaction<'_>) -> Result<u64, StoreError> {
    let last: i64 = tx.query_row("SELECT COALESCE(MAX(seq), 0) FROM events", [], |r| r.get(0))?;
    u64::try_from(last)
        .map(|l| l + 1)
        .map_err(|_| StoreError::Corrupt(format!("negative seq {last}")))
}

/// Identity checks, then the event row, then its projection rows.
fn write(tx: &Transaction<'_>, event: &Event) -> Result<(), StoreError> {
    if matches!(
        event.body,
        EventKind::ActionApproved(_)
            | EventKind::ActionDenied(_)
            | EventKind::ChronicleRequested(_)
    ) && event.actor.kind != ActorKind::Operator
    {
        return Err(StoreError::Refused(format!(
            "{} may only come from the operator, not {}",
            event.body.name(),
            event.actor.id
        )));
    }
    // v3.2 Task 4: the world desk and a world claim's settlement are the
    // operator's alone; a room claim's payout is the system's alone.
    let world_write = matches!(
        &event.body,
        EventKind::WorldProfit(_) | EventKind::WorldLoss(_) | EventKind::WorldCost(_)
    ) || matches!(&event.body, EventKind::ClaimSettled(c) if c.to == room_core::kinds::ClaimTo::World);
    if world_write && event.actor.kind != ActorKind::Operator {
        return Err(StoreError::Refused(format!(
            "{} may only come from the operator, not {}",
            event.body.name(),
            event.actor.id
        )));
    }
    if matches!(&event.body, EventKind::ClaimSettled(c) if c.to == room_core::kinds::ClaimTo::Room)
        && event.actor.kind != ActorKind::System
    {
        return Err(StoreError::Refused(format!(
            "a room claim's payout may only come from the system, not {}",
            event.actor.id
        )));
    }
    // v1 Task 8 (D36): only the service's outbox records a send.
    if is_send(&event.body) && event.actor != Actor::system(OUTBOX_ACTOR) {
        return Err(StoreError::Refused(format!(
            "{} may only come from system/{OUTBOX_ACTOR}, not {}",
            event.body.name(),
            event.actor.id
        )));
    }
    // v0 Task 11: Mustafa's writes (design §5.1) come from the operator
    // only: a reply or nudge, and any `from_human` memory.
    let human_write = matches!(
        &event.body,
        EventKind::HumanNudged(_)
            | EventKind::HumanReplied(_)
            | EventKind::ActionReplied(_)
            | EventKind::OperatorSaid(_) // operator broadcast
    ) || matches!(&event.body, EventKind::MemoryWritten(m) if m.kind == MemoryKind::FromHuman);
    if human_write && event.actor.kind != ActorKind::Operator {
        return Err(StoreError::Refused(format!(
            "{} from a human may only come from the operator, not {}",
            event.body.name(),
            event.actor.id
        )));
    }
    // Reply reaches requester: only the engine marks Mustafa's words shown.
    // Requester learns outcome: likewise `outcome.shown`.
    if matches!(
        &event.body,
        EventKind::HumanShown(_) | EventKind::OutcomeShown(_)
    ) && event.actor.kind != ActorKind::System
    {
        return Err(StoreError::Refused(format!(
            "{} may only come from the system, not {}",
            event.body.name(),
            event.actor.id
        )));
    }
    let actor_kind = match serde_json::to_value(event.actor.kind)? {
        serde_json::Value::String(s) => s,
        other => return Err(StoreError::Corrupt(format!("actor kind {other}"))),
    };
    tx.execute(
        "INSERT INTO events (seq, id, ts, session_id, group_id, turn_id, actor_kind, actor_id, \
         kind, caused_by, usd, json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        rusqlite::params![
            project::seq(event)?,
            event.id.as_str(),
            event.ts.to_rfc3339(),
            event.session_id.as_ref().map(|s| s.as_str()),
            event.group_id.as_ref().map(|s| s.as_str()),
            event.turn_id.as_ref().map(|s| s.as_str()),
            actor_kind,
            event.actor.id,
            event.body.name(),
            event.caused_by.as_ref().map(|s| s.as_str()),
            event.cost.as_ref().map(|c| c.usd.get()),
            to_canonical_string(event)?,
        ],
    )?;
    for row in project(event)? {
        let cols: Vec<&str> = row.cols.iter().map(|(c, _)| *c).collect();
        let marks: Vec<String> = (1..=cols.len()).map(|i| format!("?{i}")).collect();
        let sql = format!(
            "INSERT INTO {} ({}) VALUES ({})",
            row.table,
            cols.join(", "),
            marks.join(", ")
        );
        let values: Vec<&Value> = row.cols.iter().map(|(_, v)| v).collect();
        tx.execute(&sql, params_from_iter(values))?;
    }
    Ok(())
}
