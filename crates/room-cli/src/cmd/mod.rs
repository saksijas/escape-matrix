//! Shared plumbing of the `room` commands (v0 Task 12).
//!
//! Paths in `room.toml` are used as written: a relative path is relative
//! to the directory `room` runs in. The data dir (reports, exports) is the
//! directory of `paths.db`, as the engine's reports use it.
//!
//! Production ids and time: every store this binary opens uses
//! `UlidGen` over `SystemClock`, so a restart never mints an id an earlier
//! process used. `SeqIdGen` and `FakeClock` are for tests only.

pub mod approve;
pub mod chronicle; // chronicle backfill
pub mod diff;
pub mod export;
pub mod read;
pub mod replay;
pub mod resume;
pub mod retire; // retire-room
pub mod run; // v0 Task 14
pub mod serve; // v1 Task 9
pub mod start;
pub mod stop_all;
pub mod upgrade;
pub mod world; // v3.2 Task 4 // v1 Task 1

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use room_core::config::OuterConfig;
use room_core::id::{RoomId, UlidGen};
use room_core::search::{BoxFuture, SearchError, SearchRequest, SearchResponse, WebSearch};
use room_core::time::{Clock, SystemClock};
use room_engine::day::{DayOutcome, Wait};
use room_engine::engine::Engine;
use room_engine::rooms::{RoomEnd, Stop};
use room_engine::search::{BraveSearch, FakeSearch};
use room_llm::{HttpGet, MOCK_SCHEME, PriceTable, ReqwestTransport, Router, Secrets};
use room_store::Store;
use room_tools::KillSwitch;

/// What every command gets from the global flags.
pub struct Ctx {
    pub config: PathBuf,
}

/// How a successful command exits (see `main.rs` for the codes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Ok,
    /// A run stopped at a budget wall.
    Paused,
    /// A run stopped at the kill switch.
    Killed,
    // v0 Task 14 (ruling D21)
    /// `room run` found a room that has ended (collapsed): nothing to run,
    /// and a supervisor must not restart around it. v1 Task 3: every room
    /// of the run has ended (collapsed in it, or before it).
    Ended,
}

impl Exit {
    pub fn code(self) -> u8 {
        match self {
            Exit::Ok => 0,
            Exit::Paused => 3,
            Exit::Killed => 4,
            Exit::Ended => 5, // v0 Task 14
        }
    }
}

pub type CmdResult = Result<Exit, String>;

/// `room.toml`, parsed and validated. Parse errors never echo a value the
/// parser rejected as a secret (room-core's validation).
pub fn load_config(path: &Path) -> Result<OuterConfig, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read config {}: {e}", path.display()))?;
    let mut cfg =
        OuterConfig::from_toml_str(&text).map_err(|e| format!("config {}: {e}", path.display()))?;
    // Ruling D41: relative `paths.seeds` resolve against the config's dir.
    cfg.config_dir = Some(match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    });
    Ok(cfg)
}

pub fn db_path(cfg: &OuterConfig) -> PathBuf {
    PathBuf::from(&cfg.paths.db)
}

/// The directory of `paths.db`: reports and exports go under it.
pub fn data_dir(cfg: &OuterConfig) -> PathBuf {
    match db_path(cfg).parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

pub fn kill_switch(cfg: &OuterConfig) -> Arc<KillSwitch> {
    Arc::new(KillSwitch::new(PathBuf::from(&cfg.paths.kill_file)))
}

/// Opens `paths.db` with production ids and clock, for a command that
/// does not hold the room lock (the append-only commands beside a running
/// service: `approve`, `reply`, `nudge`, `chronicle`, …). `must_exist`:
/// refuse instead of creating an empty DB.
///
/// v2 final fix wave (I4): a DB this binary would migrate is migrated only
/// under the room lock. When another process holds it (say, the older
/// `room` service still running), the open is refused and the DB is left
/// at its version: stop the service first.
pub fn open_store(cfg: &OuterConfig, must_exist: bool) -> Result<Store, String> {
    let path = db_path(cfg);
    if must_exist && !path.exists() {
        return Err(format!(
            "no room database at {} (paths.db); `room start` creates it",
            path.display()
        ));
    }
    let pending = room_store::pending_migration(&path)
        .map_err(|e| format!("open {}: {e}", path.display()))?;
    if let Some(found) = pending {
        let Some(lock) = try_lock(cfg)? else {
            return Err(refuse_migration(cfg, found));
        };
        return open_store_locked(cfg, must_exist, &lock);
    }
    open_unlocked(&path)
}

// v2 final fix wave (I4)
/// Opens `paths.db` for the process that holds the room lock (`run`,
/// `start`, `resume`): it may migrate, since no other process runs it.
pub fn open_store_locked(
    cfg: &OuterConfig,
    must_exist: bool,
    _lock: &RoomLock,
) -> Result<Store, String> {
    let path = db_path(cfg);
    if must_exist && !path.exists() {
        return Err(format!(
            "no room database at {} (paths.db); `room start` creates it",
            path.display()
        ));
    }
    open_unlocked(&path)
}

fn open_unlocked(path: &Path) -> Result<Store, String> {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let ids = Arc::new(UlidGen::new(clock.clone()));
    Store::open(path, clock, ids).map_err(|e| format!("open {}: {e}", path.display()))
}

// v2 final fix wave (I4)
/// The refusal of `run`/`start` when another process holds the room lock:
/// naming the migration it would need, if any.
pub fn locked_out(cfg: &OuterConfig, hint: &str) -> String {
    match room_store::pending_migration(db_path(cfg)) {
        Ok(Some(found)) => refuse_migration(cfg, found),
        _ => format!("another room process is running {}; {hint}", cfg.paths.db),
    }
}

// v2 final fix wave (I4)
/// The refusal of a migration while another process holds the room lock.
pub fn refuse_migration(cfg: &OuterConfig, found: u32) -> String {
    format!(
        "{} is at schema version {found} and this room binary needs {}: opening it would \
         migrate it, but another room process is running it (an older `room` service?). \
         Stop it first (`sudo systemctl stop room`, or `room stop-all` and wait for it to \
         exit), then run this again",
        cfg.paths.db,
        room_store::SCHEMA_VERSION
    )
}

// v1 Task 9
/// `paths.db` opened read-only (`Store::open_read_only`): never created,
/// migrated or written. For readers beside a running room process.
pub fn open_store_read_only(cfg: &OuterConfig) -> Result<Store, String> {
    let path = db_path(cfg);
    if !path.is_file() {
        return Err(format!(
            "no room database at {} (paths.db); `room start` creates it",
            path.display()
        ));
    }
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let ids = Arc::new(UlidGen::new(clock.clone()));
    Store::open_read_only(&path, clock, ids)
        .map_err(|e| format!("open {} read-only: {e}", path.display()))
}

// v2.2 Task 5 (G16)
/// The trait library `paths.traits` names (`None` when unset), for the
/// readers that name atoms: the report (`read report`, `export`) and the
/// web view. An unreadable or invalid library is refused, as `start` and
/// `resume` refuse it.
pub fn load_traits(
    cfg: &OuterConfig,
) -> Result<Option<Arc<room_core::traits::TraitLibrary>>, String> {
    match cfg.traits_dir() {
        Some(dir) => room_core::traits::TraitLibrary::load(&dir)
            .map(|l| Some(Arc::new(l)))
            .map_err(|e| format!("paths.traits {}: {e}", dir.display())),
        None => Ok(None),
    }
}

/// `--room-id`, or the DB's only room.
pub fn resolve_room(store: &Store, room: Option<&str>) -> Result<RoomId, String> {
    let rooms = store.room_ids().map_err(|e| e.to_string())?;
    match room {
        Some(r) => {
            let r = RoomId::new(r);
            if rooms.contains(&r) {
                Ok(r)
            } else {
                Err(format!("room.db holds no room {r}"))
            }
        }
        None => match rooms.as_slice() {
            [] => Err("room.db holds no room yet; `room start` creates one".into()),
            [one] => Ok(one.clone()),
            many => Err(format!(
                "room.db holds {} rooms; pass --room-id",
                many.len()
            )),
        },
    }
}

/// The process lock of a room DB (see [`try_lock`]); dropping it releases it.
pub struct RoomLock {
    _conn: rusqlite::Connection,
}

/// One process runs a room DB at a time: an exclusive SQLite transaction
/// on the side file `<paths.db>.lock`, held open until the process exits
/// (the OS drops the file lock when the process dies, so a crash leaves no
/// stale lock). `Ok(None)` when another process holds it. (`std`'s
/// `File::try_lock` needs Rust 1.89; the workspace MSRV is 1.85.)
pub fn try_lock(cfg: &OuterConfig) -> Result<Option<RoomLock>, String> {
    let path = PathBuf::from(format!("{}.lock", cfg.paths.db));
    let err = |e: rusqlite::Error| format!("lock {}: {e}", path.display());
    let conn = rusqlite::Connection::open(&path).map_err(err)?;
    conn.busy_timeout(Duration::ZERO).map_err(err)?;
    match conn.execute_batch("BEGIN EXCLUSIVE") {
        Ok(()) => Ok(Some(RoomLock { _conn: conn })),
        Err(rusqlite::Error::SqliteFailure(f, _))
            if matches!(
                f.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(err(e)),
    }
}

/// `room.toml` with every provider (and embeddings) served from the mock
/// fixture `fixture` — `room start --mock <fixture>`: a run that cannot
/// reach a provider or spend money.
pub fn with_mock(mut cfg: OuterConfig, fixture: Option<&str>) -> OuterConfig {
    if let Some(f) = fixture {
        let url = format!("{MOCK_SCHEME}{f}");
        for p in cfg.providers.values_mut() {
            p.base_url = url.clone();
        }
        // v1 Task 5: `[embeddings]` is optional.
        if let Some(e) = cfg.embeddings.as_mut() {
            e.base_url = url;
        }
    }
    cfg
}

fn is_mock(url: &str) -> bool {
    url.starts_with(MOCK_SCHEME)
}

/// Every provider a model role (v2 Task 1: or a pool entry) uses is a
/// `mock://` fixture.
pub fn models_are_mock(cfg: &OuterConfig) -> bool {
    let pool = cfg
        .pool
        .iter()
        .flat_map(|p| p.entries.iter().map(|e| &e.model));
    cfg.models.values().chain(pool).all(|m| {
        cfg.providers
            .get(&m.provider)
            .is_some_and(|p| is_mock(&p.base_url))
    })
}

/// Search when `search.base_url` is not a fixture in a `--mock` run: every
/// query fails, so nothing leaves the machine.
struct OffSearch;

impl WebSearch for OffSearch {
    fn search<'a>(
        &'a self,
        _req: &'a SearchRequest,
    ) -> BoxFuture<'a, Result<SearchResponse, SearchError>> {
        Box::pin(async {
            Err(SearchError::Transport(
                "search is off in a --mock run (search.base_url is not mock://)".into(),
            ))
        })
    }
}

/// What a running room needs besides its store.
pub struct Boot {
    pub cfg: OuterConfig,
    pub router: Router,
    pub search: Arc<dyn WebSearch>,
    pub kill: Arc<KillSwitch>,
}

/// Builds the router and search from `room.toml`, before any DB is touched.
///
/// A non-mock run is refused unless the price file has a row for every
/// configured model (and the search provider), and unless every key it
/// needs is in env (`Secrets` reads each named var once; a refusal names
/// the var, never a value). It then prints one warning line naming the
/// unverified prices in use.
pub fn boot(cfg: OuterConfig, prices: &Path, mock_flag: bool) -> Result<Boot, String> {
    let text = std::fs::read_to_string(prices)
        .map_err(|e| format!("cannot read prices {}: {e}", prices.display()))?;
    let table =
        PriceTable::from_json(&text).map_err(|e| format!("prices {}: {e}", prices.display()))?;
    let mock = models_are_mock(&cfg);
    let search_mock = is_mock(&cfg.search.base_url);
    let search_kind = match serde_json::to_value(cfg.search.kind) {
        Ok(serde_json::Value::String(s)) => s,
        _ => "unknown".to_owned(),
    };
    // v1 Task 5: read once, before the price check (which asks whether
    // the embeddings key is set).
    let secrets = Secrets::from_env(&cfg);
    if !mock {
        let mut missing = vec![];
        let mut unverified = vec![];
        // v2 Task 1 (D47): every pool entry needs a price row too.
        let pool = cfg
            .pool
            .iter()
            .flat_map(|p| p.entries.iter().map(|e| ("pool".to_owned(), &e.model)));
        let roles = cfg.models.iter().map(|(r, m)| (r.clone(), m));
        for (role, m) in roles.chain(pool) {
            match table.get(&m.provider, &m.model) {
                None => missing.push(format!("{}/{} (models.{role})", m.provider, m.model)),
                Some(p) if !p.verified => {
                    let name = format!("{}/{}", m.provider, m.model);
                    if !unverified.contains(&name) {
                        unverified.push(name);
                    }
                }
                Some(_) => {}
            }
        }
        // v1 Task 5 (D28): embeddings whose key is in env will be called,
        // so they need a price too (routed under `openai`).
        if let Some(e) = &cfg.embeddings {
            if !is_mock(&e.base_url) && secrets.get(&e.api_key_env).is_some() {
                let provider = room_llm::EMBEDDINGS_PROVIDER;
                match table.get(provider, &e.model) {
                    None => missing.push(format!("{provider}/{} (embeddings)", e.model)),
                    Some(p) if !p.verified => {
                        unverified.push(format!("{provider}/{}", e.model));
                    }
                    Some(_) => {}
                }
            }
        }
        if !search_mock && !mock_flag {
            match table.search_price(&search_kind) {
                None => missing.push(format!("search {search_kind}")),
                Some(p) if !p.verified => unverified.push(format!("search {search_kind}")),
                Some(_) => {}
            }
        }
        if !missing.is_empty() {
            return Err(format!(
                "{} has no price for {}; a paid run needs a price for every configured model \
                 so the caps can count its spend",
                prices.display(),
                missing.join(", ")
            ));
        }
        if !unverified.is_empty() {
            eprintln!(
                "room: warning: unverified prices in use (copy them from the provider pages): {}",
                unverified.join(", ")
            );
        }
    }
    let kill = kill_switch(&cfg);
    let router = Router::from_config(&cfg, &secrets, table, kill.clone())
        .map_err(|e| format!("cannot build the model router: {e}"))?;
    let search: Arc<dyn WebSearch> =
        if let Some(path) = cfg.search.base_url.strip_prefix(MOCK_SCHEME) {
            Arc::new(
                FakeSearch::from_fixture(Path::new(path))
                    .map_err(|e| format!("search fixture {path}: {e}"))?,
            )
        } else if mock_flag || mock {
            Arc::new(OffSearch)
        } else {
            let env = &cfg.search.api_key_env;
            // Search is optional (docs/HANDOVER.md): without its key the
            // personas' `web_search` reports itself unavailable and the room
            // goes on; nothing is sent and nothing is charged.
            match secrets.get(env) {
                None => {
                    eprintln!(
                        "room: search ({search_kind}) is off: env var {env} is not set; \
                         web_search answers \"not available\""
                    );
                    Arc::new(OffSearch)
                }
                Some(key) => {
                    let http: Arc<dyn HttpGet> = Arc::new(
                        ReqwestTransport::new(room_llm::HTTP_TIMEOUT).map_err(|e| e.to_string())?,
                    );
                    Arc::new(BraveSearch::new(
                        cfg.search.base_url.clone(),
                        key.clone(),
                        http,
                    ))
                }
            }
        };
    Ok(Boot {
        cfg,
        router,
        search,
        kill,
    })
}

/// Why and after which day a room ended, from its `room.ended`.
pub fn ended_reason(store: &Store, room: &RoomId) -> Result<Option<(String, u32)>, String> {
    let rows = store
        .query_json(
            "SELECT json_extract(json, '$.payload.reason') AS reason, \
             json_extract(json, '$.payload.days') AS days FROM events \
             WHERE session_id = ?1 AND kind = 'room.ended' ORDER BY seq LIMIT 1",
            &[&room.as_str()],
            &[],
        )
        .map_err(|e| e.to_string())?;
    Ok(rows.into_iter().next().map(|r| {
        (
            r.get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("?")
                .to_owned(),
            r.get("days")
                .and_then(|v| v.as_u64())
                .and_then(|d| u32::try_from(d).ok())
                .unwrap_or(0),
        )
    }))
}

// v1 Task 3: `run_room` → `run_rooms` (several rooms, one process).
/// Runs `engines` side by side, each as its own tokio task on one thread
/// (`room_engine::rooms::run_rooms`), until every room has ended its run;
/// prints one line per room. Each room waits through its intervention
/// windows (D18, polling every `POLL_SECONDS` of real time) and its budget
/// pauses on a rolling window (D22, every `BUDGET_POLL_SECONDS`).
/// `room.ended` is recorded only when a room collapses (D14), as soon as
/// it does. Reaching `--days` is a run limit (ruling D19): the room stays
/// alive for `room resume`; so do a kill and a park.
pub fn run_rooms(engines: Vec<Engine>, days: Option<u32>) -> Result<Vec<RoomEnd>, String> {
    run_rooms_mailing(engines, days, None, None)
}

// v1 Task 8 (D36)
/// The service's outbox and the store it reads (`room run` only).
pub struct ServiceOutbox {
    pub outbox: room_engine::outbox::Outbox,
    pub store: room_store::SharedStore,
}

// v1 Task 8 (D36)
/// [`run_rooms`] with the outbox polled beside the rooms every
/// `outbox::POLL_SECONDS`, and once more when they end. Prints one line
/// per send and per poll error; never the recipient or a credential.
/// v3 Task 9: `factory` starts rooms founded during the run (`room run`).
pub fn run_rooms_mailing(
    engines: Vec<Engine>,
    days: Option<u32>,
    outbox: Option<ServiceOutbox>,
    factory: Option<room_engine::rooms::RoomFactory>,
) -> Result<Vec<RoomEnd>, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("tokio runtime: {e}"))?;
    let poll = Duration::from_secs(room_engine::human::POLL_SECONDS);
    // v0 Task 14 (ruling D22): a full rolling cap window is re-checked
    // once a minute.
    let budget_poll = Duration::from_secs(room_engine::day::BUDGET_POLL_SECONDS);
    let wait = move |_: &RoomId, w: Wait| {
        tokio::time::sleep(match w {
            Wait::Window => poll,
            Wait::Budget => budget_poll,
        })
    };
    let rooms = room_engine::rooms::run_rooms(engines, days, wait, factory); // v3 Task 9
    // v1 Task 8
    let ends = match &outbox {
        None => rt.block_on(rooms),
        Some(o) => {
            let tick =
                || tokio::time::sleep(Duration::from_secs(room_engine::outbox::POLL_SECONDS));
            rt.block_on(room_engine::outbox::beside(
                rooms, &o.outbox, &o.store, tick, print_poll,
            ))
        }
    };
    for end in &ends {
        print_end(end)?;
    }
    Ok(ends)
}

// v1 Task 8
fn print_poll(polled: Result<&room_engine::outbox::Polled, &room_engine::engine::EngineError>) {
    match polled {
        Ok(p) => {
            for id in &p.sent {
                println!("room: outbox sent {id} (action.sent)");
            }
            for id in &p.failed {
                eprintln!(
                    "room: outbox could not send {id}; recorded as action.send_failed and \
                     never retried (`room read actions` shows the error)"
                );
            }
            if let Some(date) = &p.digest {
                println!("room: outbox handed over the daily digest of {date}");
            }
        }
        Err(e) => eprintln!("room: outbox: {e}"),
    }
}

/// The line `room run` / `start` / `resume` prints for a room's ending.
fn print_end(end: &RoomEnd) -> Result<(), String> {
    let room = &end.room_id;
    let Some(engine) = &end.engine else {
        if let Err(e) = &end.outcome {
            eprintln!("room {room} stopped: {e}");
        }
        return Ok(());
    };
    let days = || engine.days_ended().map_err(|e| e.to_string());
    match &end.outcome {
        Err(e) => eprintln!("room {room} stopped: {e}"),
        // v1 Task 3 fix round 1 (R12)
        Ok(_) if engine.is_halted() => eprintln!(
            "room {room} stopped at a turn boundary because another room failed (day {} \
             ended); a restart continues it",
            days()?
        ),
        Ok(DayOutcome::Completed) => println!(
            "room {room} stopped after its --days limit (day {} ended); `room resume` continues it",
            days()?
        ),
        Ok(DayOutcome::Collapsed) => {
            println!("room {room} ended: collapsed after day {}", days()?);
        }
        // v3 Task 7 (R13)
        Ok(DayOutcome::Emptied) => {
            println!("room {room} ended: empty after day {}", days()?);
        }
        // v4 Task 4
        Ok(DayOutcome::Merged) => {
            let into = room_engine::merge::merged_into(&engine.store.lock(), room)
                .map_err(|e| e.to_string())?
                .map_or_else(|| "another room".to_owned(), |r| r.to_string());
            println!(
                "room {room} ended: merged into {into} after day {}",
                days()?
            );
        }
        Ok(DayOutcome::Killed) => eprintln!(
            "room {room} stopped: the kill switch is pulled ({}); \
             `room resume` releases it (recorded) and continues",
            engine.kill.path().display()
        ),
        Ok(DayOutcome::Paused) => {
            // v0 Task 14 (D22): only a pause no wait can free gets here.
            // Final review C1: naming the cap and its numbers.
            let wall = engine
                .budget_room()
                .map(|r| r.describe())
                .unwrap_or_default();
            let wall = if wall.is_empty() {
                "a call estimate over a cap by itself".to_owned()
            } else {
                wall
            };
            // v1 Task 2 (D34): such a room is parked (`room.paused`
            // "parked: <scope>"); other rooms are not affected.
            eprintln!(
                "room {room} parked at a budget wall that waiting cannot free ({wall}); \
                 `room read costs` shows the spend; raise or remove the cap in room.toml, \
                 then `room resume`"
            );
        }
    }
    Ok(())
}

/// `room start` and `room resume`: one room, v0's exits (a collapse is
/// `0`: the command did what it says, and `room.ended` is recorded).
pub fn run_room(engine: Engine, days: Option<u32>) -> CmdResult {
    let ends = run_rooms(vec![engine], days)?;
    let Some(end) = ends.into_iter().next() else {
        return Err("no room ran".into());
    };
    // v3 final fix wave (M5): a founding settled here (no factory) starts
    // only at the next `room run`; say so.
    if let Some(engine) = &end.engine {
        let lines = room_engine::founding::waiting_lines(&engine.store.lock())
            .map_err(|e| e.to_string())?;
        for line in lines {
            println!("{line}");
        }
    }
    match end.stop() {
        Stop::Completed | Stop::Collapsed | Stop::Emptied | Stop::Merged => Ok(Exit::Ok), // v3 Task 7; v4 Task 4
        Stop::Killed => Ok(Exit::Killed),
        Stop::Parked => Ok(Exit::Paused),
        Stop::Failed | Stop::Halted => Err(format!("room {} stopped", end.room_id)),
    }
}

// v1 Task 3
/// `room run`'s exit over its rooms' endings ([`room_engine::rooms::verdict`]):
/// stop-all `4`; a failed room `1` (restartable); every room collapsed or
/// ended `5`; a parked room `3`; otherwise `0`.
pub fn run_exit(stops: Vec<Stop>) -> CmdResult {
    let failed = stops.iter().filter(|s| **s == Stop::Failed).count();
    let halted = stops.iter().filter(|s| **s == Stop::Halted).count();
    let total = stops.len();
    match room_engine::rooms::verdict(stops) {
        None => Err("no room to run".into()),
        Some(Stop::Completed) => Ok(Exit::Ok),
        Some(Stop::Collapsed | Stop::Emptied | Stop::Merged) => Ok(Exit::Ended), // v3 Task 7; v4 Task 4
        Some(Stop::Killed) => Ok(Exit::Killed),
        Some(Stop::Parked) => Ok(Exit::Paused),
        Some(Stop::Failed | Stop::Halted) => Err(format!(
            "{failed} of {total} room(s) stopped on an error (above); {halted} other room(s) \
             stopped at a turn boundary so a restart continues every room"
        )),
    }
}

pub fn pretty(v: &serde_json::Value) -> Result<String, String> {
    serde_json::to_string_pretty(v).map_err(|e| e.to_string())
}
