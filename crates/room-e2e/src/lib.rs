//! End-to-end harness (retarget Task 2). Used by tests only.
//!
//! A [`Harness`] is one throwaway room: a file `room.db` in a temp dir, a
//! [`FakeClock`] and a [`SeqIdGen`], so a scenario's `events.jsonl` is
//! deterministic and *is* the golden artifact
//! (`tests/e2e/artifacts/<scenario>.e2e.jsonl`). `ROOM_UPDATE_ARTIFACTS=1`
//! rewrites artifacts after an intended change.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Event, write_jsonl};
use room_core::id::{RoomId, SeqIdGen, SessionId};
use room_core::search::{BoxFuture, SearchError, SearchRequest, SearchResponse, WebSearch};
use room_core::time::{FakeClock, Timestamp};
use room_llm::{
    ApiKey, Backend, MockTransport, OpenAiCompatible, PriceTable, Router, RouterConfig,
};
use room_store::{SharedStore, Store, rebuild};
use room_tools::KillSwitch;
use tempfile::TempDir;

/// The fake clock's first instant; each `now()` then steps [`STEP_MS`].
pub const START: &str = "2026-11-05T00:00:00.000Z";
pub const STEP_MS: i64 = 1000;
/// Set to `1` to (re)write artifacts instead of comparing.
pub const UPDATE_VAR: &str = "ROOM_UPDATE_ARTIFACTS";

/// Fields drop in declaration order: `store` (closing SQLite, which
/// checkpoints and removes the WAL files) must drop before `dir` deletes the
/// directory, so `dir` stays last (retarget Task 3).
pub struct Harness {
    pub store: Store,
    pub clock: Arc<FakeClock>,
    pub ids: Arc<SeqIdGen>,
    scenario: String,
    artifacts: PathBuf,
    pub dir: TempDir,
}

/// `tests/e2e` at the workspace root.
fn e2e_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/e2e")
}

impl Harness {
    /// A fresh file store (WAL) in a new temp dir.
    pub fn new(scenario: &str) -> Self {
        let dir = tempfile::tempdir().expect("e2e temp dir");
        let start = Timestamp::parse_rfc3339(START).expect("START is RFC 3339");
        let clock = Arc::new(FakeClock::new(start, STEP_MS));
        let ids = Arc::new(SeqIdGen::new());
        let store = Store::open(dir.path().join("room.db"), clock.clone(), ids.clone())
            .expect("open e2e store");
        Self {
            store,
            clock,
            ids,
            scenario: scenario.to_owned(),
            artifacts: e2e_root().join("artifacts"),
            dir,
        }
    }

    // v1 Task 1
    /// A harness whose `room.db` is `room upgrade` of the old database
    /// `from` (whose log is `events`). The clock starts one step after the
    /// last old event and the ids continue after the old ones, so what the
    /// scenario appends next is deterministic and never collides.
    pub fn upgraded(scenario: &str, from: &Path, events: &[Event]) -> Self {
        let dir = tempfile::tempdir().expect("e2e temp dir");
        let start = events.last().map_or_else(
            || Timestamp::parse_rfc3339(START).expect("START is RFC 3339"),
            |e| e.ts.checked_add_millis(STEP_MS).expect("clock fits"),
        );
        let clock = Arc::new(FakeClock::new(start, STEP_MS));
        let ids = Arc::new(SeqIdGen::with_counters(id_counters(events)));
        let up = room_store::upgrade(
            from,
            &dir.path().join("room.db"),
            clock.clone(),
            ids.clone(),
        )
        .expect("upgrade the old room.db");
        Self {
            store: up.store,
            clock,
            ids,
            scenario: scenario.to_owned(),
            artifacts: e2e_root().join("artifacts"),
            dir,
        }
    }

    // v2 Task 3
    /// A harness over a private copy of the v1 database `from` (whose log
    /// is `events`), opened by the current [`Store::open`]: from schema 2
    /// on, migrations run in place, so this is how a v1 `room.db` becomes
    /// a v2 one. The clock starts one step after the last old event and the
    /// ids continue after the old ones, as in [`Harness::upgraded`].
    pub fn migrated(scenario: &str, from: &Path, events: &[Event]) -> Self {
        let dir = tempfile::tempdir().expect("e2e temp dir");
        let start = events.last().map_or_else(
            || Timestamp::parse_rfc3339(START).expect("START is RFC 3339"),
            |e| e.ts.checked_add_millis(STEP_MS).expect("clock fits"),
        );
        let clock = Arc::new(FakeClock::new(start, STEP_MS));
        let ids = Arc::new(SeqIdGen::with_counters(id_counters(events)));
        std::fs::copy(from, dir.path().join("room.db")).expect("copy the old room.db");
        let store = Store::open(dir.path().join("room.db"), clock.clone(), ids.clone())
            .expect("open (and migrate) the old room.db");
        Self {
            store,
            clock,
            ids,
            scenario: scenario.to_owned(),
            artifacts: e2e_root().join("artifacts"),
            dir,
        }
    }

    // v2 Task 7 (T4 m1, T5 m3)
    /// A harness whose `room.db` holds exactly `prefix` (a log cut where a
    /// process died), imported event by event. The clock starts one step
    /// after the last event and the ids continue after the prefix's, as in
    /// [`Harness::upgraded`], so a resume appends deterministically.
    pub fn crashed(scenario: &str, prefix: &[Event]) -> Self {
        let mut h = Self::new(scenario);
        for e in prefix {
            h.store.import(e).expect("import the prefix");
        }
        let start = Timestamp::parse_rfc3339(START).expect("START is RFC 3339");
        if let Some(last) = prefix.last() {
            let ahead = last.ts.unix_millis() - start.unix_millis() + STEP_MS;
            h.clock.advance_millis(ahead);
        }
        let ids = Arc::new(SeqIdGen::with_counters(id_counters(prefix)));
        h.store = Store::open(h.dir.path().join("room.db"), h.clock.clone(), ids.clone())
            .expect("reopen the crashed room.db");
        h.ids = ids;
        h
    }

    /// Compare against (and write) artifacts in `dir` instead of
    /// `tests/e2e/artifacts`; the harness's own tests use a temp dir.
    pub fn artifacts_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.artifacts = dir.into();
        self
    }

    /// `tests/e2e/fixtures/<fixture>.mock.json` as a mock transport.
    /// v2 Task 7 (T4 m3): a supervisor `judge` call the fixture has no
    /// `"kind": "judge"` entry for fails the test loudly
    /// ([`MockTransport::requiring_judge`]); a test that means its judge
    /// calls to fail uses [`Harness::mock_without_judge`].
    pub fn mock(&self, fixture: &str) -> MockTransport {
        self.mock_without_judge(fixture).requiring_judge()
    }

    // v2 Task 7 (T4 m3)
    /// [`Harness::mock`] that lets a judge call go unanswered (it then
    /// fails as a provider would, and the supervisor records
    /// `supervisor.failed`): the opt-in for tests about that failure.
    pub fn mock_without_judge(&self, fixture: &str) -> MockTransport {
        let path = e2e_root()
            .join("fixtures")
            .join(format!("{fixture}.mock.json"));
        let json = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read mock fixture {}: {e}", path.display()));
        MockTransport::from_fixture_json(&json)
            .unwrap_or_else(|e| panic!("parse mock fixture {}: {e}", path.display()))
    }

    /// retarget Task 4: a second connection to this harness's `room.db`,
    /// sharing its clock and id generator, for an `Engine` to own. The
    /// harness's own `store` then reads what the engine wrote (WAL). Drop
    /// the engine before the harness.
    pub fn open_store(&self) -> Store {
        Store::open(
            self.dir.path().join("room.db"),
            self.clock.clone(),
            self.ids.clone(),
        )
        .expect("open second e2e store")
    }

    // v1 Task 2
    /// A second connection to `room.db` (as [`Harness::open_store`]) as the
    /// shared handle several engines and their budget gate use.
    pub fn shared_store(&self) -> SharedStore {
        SharedStore::new(self.open_store())
    }

    /// retarget Task 4: the room's kill switch, `<temp dir>/KILL`.
    pub fn kill_switch(&self) -> Arc<KillSwitch> {
        Arc::new(KillSwitch::new(self.dir.path().join("KILL")))
    }

    pub fn artifact_path(&self) -> PathBuf {
        self.artifacts.join(format!("{}.e2e.jsonl", self.scenario))
    }

    /// The room's `events.jsonl` against `<scenario>.e2e.jsonl`. With
    /// `ROOM_UPDATE_ARTIFACTS=1` it writes the file instead; otherwise a
    /// missing file or any difference panics with a unified diff
    /// (`-` committed, `+` this run).
    pub fn assert_artifact(&self, room_id: &RoomId) {
        let events = self
            .store
            .session_events(&SessionId::new(room_id.as_str()))
            .expect("read room events");
        self.compare_artifact(&events);
    }

    fn compare_artifact(&self, events: &[Event]) {
        let actual = String::from_utf8(write_jsonl(events).expect("write events.jsonl"))
            .expect("canonical JSON is UTF-8");
        let path = self.artifact_path();
        if std::env::var(UPDATE_VAR).as_deref() == Ok("1") {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create artifacts dir");
            }
            std::fs::write(&path, &actual)
                .unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
            return;
        }
        let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!(
                "artifact {} unreadable ({e}); run with {UPDATE_VAR}=1 to write it",
                path.display()
            )
        });
        if expected != actual {
            let diff = similar::TextDiff::from_lines(&expected, &actual)
                .unified_diff()
                .context_radius(2)
                .header(&path.display().to_string(), "this run")
                .to_string();
            panic!(
                "artifact {} differs from this run; if intended, rerun with {UPDATE_VAR}=1\n{diff}",
                path.display()
            );
        }
    }

    // v1 Task 2
    /// The whole database's event log (every room, in `seq` order) against
    /// `<scenario>.e2e.jsonl`, as [`Harness::assert_artifact`] does for one
    /// room.
    pub fn assert_db_artifact(&self) {
        let events = self.store.events(None).expect("read events");
        self.compare_artifact(&events);
    }

    /// Spec §17: projections rebuilt from the event log equal the live
    /// tables byte for byte.
    pub fn assert_replay_equal(&self) {
        let events = self.store.events(None).expect("read events");
        let rebuilt = rebuild(&events, None).expect("rebuild from events");
        let (live, replayed) = (
            self.store.dump().expect("dump live"),
            rebuilt.dump().expect("dump replay"),
        );
        if live != replayed {
            let diff = similar::TextDiff::from_lines(&live, &replayed)
                .unified_diff()
                .context_radius(1)
                .header("live", "replay")
                .to_string();
            panic!("replay differs from the live store\n{diff}");
        }
    }
}

impl Harness {
    // v1 Task 3
    /// Each room's log (its `events.jsonl`, say), replayed alone into a
    /// fresh store, gives exactly that room's rows: per table, the rows of
    /// every room's replay together equal the live table's rows byte for
    /// byte (each row once). So no room's projection holds a row another
    /// room's events made, and no event lies outside the rooms' logs.
    pub fn assert_rooms_replay_apart(&self, rooms: &[Vec<Event>]) {
        fn rows(dump: &str) -> Vec<String> {
            let mut table = String::new();
            let mut out = vec![];
            for line in dump.lines() {
                match line.strip_prefix("# ") {
                    Some(t) => table = t.to_owned(),
                    None => out.push(format!("{table}\t{line}")),
                }
            }
            out
        }
        let mut replayed = vec![];
        for events in rooms {
            let store = rebuild(events, None).expect("rebuild one room");
            replayed.extend(rows(&store.dump().expect("dump one room")));
        }
        let mut live = rows(&self.store.dump().expect("dump live"));
        replayed.sort();
        live.sort();
        let (live, replayed) = (live.join("\n"), replayed.join("\n"));
        if live != replayed {
            let diff = similar::TextDiff::from_lines(&live, &replayed)
                .unified_diff()
                .context_radius(1)
                .header("live", "per-room replays")
                .to_string();
            panic!("the rooms' replays differ from the live store\n{diff}");
        }
    }
}

// v1 Task 1
/// The highest `<prefix>_<n>` used anywhere in `events` (ids are strings
/// in the envelope and the payloads), per prefix: what a [`SeqIdGen`]
/// continues after.
fn id_counters(events: &[Event]) -> std::collections::BTreeMap<String, u64> {
    fn walk(v: &serde_json::Value, out: &mut std::collections::BTreeMap<String, u64>) {
        match v {
            serde_json::Value::String(s) => {
                if let Some((prefix, n)) = s.rsplit_once('_')
                    && !prefix.is_empty()
                    && prefix.chars().all(|c| c.is_ascii_lowercase())
                    && let Ok(n) = n.parse::<u64>()
                {
                    let max = out.entry(prefix.to_owned()).or_insert(0);
                    *max = (*max).max(n);
                }
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            serde_json::Value::Object(o) => o.values().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut out = std::collections::BTreeMap::new();
    for e in events {
        walk(
            &serde_json::to_value(e).expect("events serialise"),
            &mut out,
        );
    }
    out
}

// retarget Task 4: building an engine against the mock.

/// `seeds/personas` at the workspace root.
pub fn seeds_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../seeds/personas")
}

/// The env var the mock provider's key is named by in [`mock_config`].
// v0 Task 10 fix round 1
/// `cfg` with `paths.seeds` = the repo's seed library: what
/// `Engine::resume` needs (it refuses without one). Ruling D41: written
/// relative (`seeds/personas`, as in room.toml.example) with the config
/// dir at the workspace root, so no golden records a machine path.
pub fn with_seeds(mut cfg: OuterConfig) -> OuterConfig {
    cfg.paths.seeds = Some("seeds/personas".to_owned());
    cfg.config_dir = Some(workspace_root());
    cfg
}

// v2.2 Task 2
/// `seeds/traits` at the workspace root.
pub fn traits_dir() -> PathBuf {
    workspace_root().join("seeds/traits")
}

// v2.2 Task 2
/// `cfg` with `paths.traits` = the repo's trait library, written relative
/// (`seeds/traits`, as in room.toml.example) with the config dir at the
/// workspace root, as [`with_seeds`] does. Not in [`mock_config`]: a room
/// without it records no genotype, so older goldens stay unchanged.
pub fn with_traits(mut cfg: OuterConfig) -> OuterConfig {
    cfg.paths.traits = Some("seeds/traits".to_owned());
    cfg.config_dir = Some(workspace_root());
    cfg
}

// Ruling D41
/// The workspace root (where `room.toml.example` and `seeds/` live).
pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub const MOCK_KEY_ENV: &str = "MOCK_API_KEY";
/// The mock model's price row (every E2E routes both roles to it).
/// v0 Task 11: plus a per-call price for `brave` search (the mock
/// config's `search.kind`).
pub const MOCK_PRICES: &str = r#"{"models": [{"provider": "mock", "model": "mock-1",
    "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false}],
    "search": [{"provider": "brave", "usd_per_call": 0.005, "verified": false}]}"#;

const MOCK_TOML: &str = r#"
[caps]
weekly_usd_cap = 75.0
usd_per_day = 12.0
usd_per_room_day = 5.0
max_tokens_per_call = 4096
search_calls_per_hour = 20

[providers.mock]
kind = "openai_compatible"
base_url = "mock://unused"
api_key_env = "MOCK_API_KEY"

[models]
moderator = { provider = "mock", model = "mock-1" }
persona = { provider = "mock", model = "mock-1" }

[embeddings]
kind = "openai_compatible"
base_url = "mock://unused"
api_key_env = "MOCK_EMBEDDINGS_KEY"
model = "mock-embed"
dimensions = 8

[search]
kind = "brave"
base_url = "mock://unused"
api_key_env = "MOCK_SEARCH_KEY"

[paths]
db = "room.db"
exports = "exports"
kill_file = "KILL"
"#;

// v3.1 Task 1
/// The room.toml knobs the committed v1 and main fixtures were started
/// with (`v1_day_one`, `main_day_one`). A resume under other knobs reseeds
/// the rules the room never voted on (v3.1 Task 1), so a test about
/// something else resumes them under these.
pub const V1_FIXTURE_KNOBS: &str = "[world]\npopulation = 4\nrounds_per_day = 1\n";

/// A valid `room.toml` routing both roles to the mock provider, plus
/// `knobs_toml` (e.g. `"[world]\npopulation = 2\n"`). Caps as the example.
pub fn mock_config(knobs_toml: &str) -> OuterConfig {
    OuterConfig::from_toml_str(&format!("{MOCK_TOML}\n{knobs_toml}")).expect("mock room.toml")
}

/// [`mock_config`] with every USD hard cap (week, day, v1 Task 2: room
/// day) set to `usd`. The knobs must set a soft cap at most `usd`.
/// v1 Task 3 (R7): unless the knobs set `room_cap`, it is 1 (the default
/// 3 rooms at the soft cap would not fit a day cap this small).
pub fn mock_config_capped(knobs_toml: &str, usd: f64) -> OuterConfig {
    let knobs_toml = &if knobs_toml.contains("room_cap") {
        knobs_toml.to_owned()
    } else if knobs_toml.contains("[world]\n") {
        knobs_toml.replacen("[world]\n", "[world]\nroom_cap = 1\n", 1)
    } else {
        format!("[world]\nroom_cap = 1\n{knobs_toml}")
    };
    mock_config_caps(knobs_toml, usd, usd, usd)
}

// Brave budget (2026-11-07)
/// [`mock_config`] with one more `[caps]` line (e.g.
/// `"search_calls_per_month = 2"`).
pub fn mock_config_with_cap(knobs_toml: &str, cap_line: &str) -> OuterConfig {
    let toml = MOCK_TOML.replace(
        "search_calls_per_hour = 20\n",
        &format!("search_calls_per_hour = 20\n{cap_line}\n"),
    );
    OuterConfig::from_toml_str(&format!("{toml}\n{knobs_toml}")).expect("mock room.toml")
}

// v1 Task 10
/// [`mock_config`] with its three USD hard caps set: the shared week and
/// day, and the per-room day. The knobs set the per-room soft cap
/// (`world.cost_pressure_usd_per_day`) and `room_cap`, which must nest
/// under these (config validation).
pub fn mock_config_caps(knobs_toml: &str, week: f64, day: f64, room_day: f64) -> OuterConfig {
    let toml = MOCK_TOML
        .replace(
            "weekly_usd_cap = 75.0",
            &format!("weekly_usd_cap = {week:?}"),
        )
        .replace("usd_per_day = 12.0", &format!("usd_per_day = {day:?}"))
        .replace(
            "usd_per_room_day = 5.0",
            &format!("usd_per_room_day = {room_day:?}"),
        );
    OuterConfig::from_toml_str(&format!("{toml}\n{knobs_toml}")).expect("capped mock room.toml")
}

/// A router over `mock` with `cfg`'s roles (v1 Task 2: the spend caps
/// are the engine's budget gate's, from the same `cfg`).
/// `key` (a fake) lets a test prove the router redacts it.
pub fn mock_router(
    cfg: &OuterConfig,
    mock: Arc<MockTransport>,
    kill: Arc<KillSwitch>,
    key: Option<ApiKey>,
) -> Router {
    mock_router_priced(cfg, mock, kill, key, MOCK_PRICES)
}

// v0 Task 11
/// `tests/e2e/fixtures/<name>` (e.g. a fake search fixture).
pub fn fixture_path(name: &str) -> PathBuf {
    e2e_root().join("fixtures").join(name)
}

// v0 Task 11
/// `tests/e2e/artifacts/<name>` (e.g. a committed report).
pub fn artifact_file(name: &str) -> PathBuf {
    e2e_root().join("artifacts").join(name)
}

// v0 Task 11
/// [`mock_router`] with its own price table JSON.
pub fn mock_router_priced(
    cfg: &OuterConfig,
    mock: Arc<MockTransport>,
    kill: Arc<KillSwitch>,
    key: Option<ApiKey>,
    prices: &str,
) -> Router {
    mock_router_named(cfg, mock, kill, key, prices, "mock")
}

// v2 Task 6 (D46)
/// [`mock_router_priced`] with the mock backend registered under
/// `provider` (the `[providers.<provider>]` name `cfg` routes to), so a
/// test can give the provider a name no prompt could contain by chance.
pub fn mock_router_named(
    cfg: &OuterConfig,
    mock: Arc<MockTransport>,
    kill: Arc<KillSwitch>,
    key: Option<ApiKey>,
    prices: &str,
    provider: &str,
) -> Router {
    Router::new(
        RouterConfig {
            caps: cfg.caps.clone(),
            roles: cfg.models.clone(),
            embeddings: None,
            kill,
        },
        PriceTable::from_json(prices).expect("mock prices"),
        [(
            provider.to_owned(),
            Backend {
                adapter: Arc::new(OpenAiCompatible),
                transport: mock,
                base_url: "mock://e2e".into(),
                key,
            },
        )]
        .into(),
    )
    // v2 Task 1: `cfg`'s pool (none: v1); every entry must be priced.
    .with_pool(cfg.pool.clone())
    .expect("every pool entry is priced")
}

// v1 Task 5 (design v1 §5.3, D28)
/// [`mock_router`] with embedding on: `cfg`'s `[embeddings]` model routed
/// under `openai` to the same mock (which computes the vectors) and priced
/// at `embed_usd_per_mtok` per million input tokens.
pub fn mock_router_embedded(
    cfg: &OuterConfig,
    mock: Arc<MockTransport>,
    kill: Arc<KillSwitch>,
    embed_usd_per_mtok: f64,
) -> Router {
    let none = room_llm::Secrets::from_lookup(cfg, |_| None);
    mock_router_embedded_keyed(cfg, mock, kill, embed_usd_per_mtok, &none)
}

// v1 Task 10
/// [`mock_router_embedded`] whose backends carry the keys `secrets` holds
/// for `cfg`'s env var names (the chat provider's `api_key_env` and
/// `[embeddings] api_key_env`), as `room run` builds them from env, so a
/// test can prove no key value is ever recorded.
pub fn mock_router_embedded_keyed(
    cfg: &OuterConfig,
    mock: Arc<MockTransport>,
    kill: Arc<KillSwitch>,
    embed_usd_per_mtok: f64,
    secrets: &room_llm::Secrets,
) -> Router {
    let e = cfg
        .embeddings
        .as_ref()
        .expect("the mock config has [embeddings]");
    let prices = format!(
        r#"{{"models": [{{"provider": "mock", "model": "mock-1",
    "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false}},
    {{"provider": "{p}", "model": "{m}", "input_per_mtok": {embed_usd_per_mtok:?},
    "cached_per_mtok": {embed_usd_per_mtok:?}, "output_per_mtok": 0.0, "verified": false}}],
    "search": [{{"provider": "brave", "usd_per_call": 0.005, "verified": false}}]}}"#,
        p = room_llm::EMBEDDINGS_PROVIDER,
        m = e.model,
    );
    mock_router_keyed(cfg, mock, kill, &prices, "mock", secrets)
}

// v2 Task 7
/// The router `room run` builds, over `mock`: the chat backend registered
/// under `provider` (every `[models]` role, `[models.pool]` entry and so
/// the chronicler's and supervisor's roles route there), `cfg`'s
/// `[embeddings]` (when set) routed under `openai` to the same mock, every
/// price from `prices`, and each backend carrying the key `secrets` holds
/// for its env var name.
pub fn mock_router_keyed(
    cfg: &OuterConfig,
    mock: Arc<MockTransport>,
    kill: Arc<KillSwitch>,
    prices: &str,
    provider: &str,
    secrets: &room_llm::Secrets,
) -> Router {
    transport_router_keyed(cfg, mock, kill, prices, provider, secrets)
}

// v2.2 Task 6
/// [`mock_router_keyed`] over any transport: a test that wraps the mock
/// (to answer a call from what its prompt shows) routes through this.
pub fn transport_router_keyed(
    cfg: &OuterConfig,
    mock: Arc<dyn room_llm::HttpTransport>,
    kill: Arc<KillSwitch>,
    prices: &str,
    provider: &str,
    secrets: &room_llm::Secrets,
) -> Router {
    let backend = |mock: Arc<dyn room_llm::HttpTransport>, env: Option<&str>| Backend {
        adapter: Arc::new(OpenAiCompatible),
        transport: mock,
        base_url: "mock://e2e".into(),
        key: env.and_then(|name| secrets.get(name)).cloned(),
    };
    let chat_env = cfg.providers.get(provider).map(|p| p.api_key_env.as_str());
    let mut backends: std::collections::BTreeMap<String, Backend> =
        [(provider.to_owned(), backend(mock.clone(), chat_env))].into();
    let embeddings = cfg.embeddings.as_ref().map(|e| {
        backends.insert(
            room_llm::EMBEDDINGS_PROVIDER.to_owned(),
            backend(mock, Some(e.api_key_env.as_str())),
        );
        room_llm::EmbeddingRoute {
            provider: room_llm::EMBEDDINGS_PROVIDER.to_owned(),
            model: e.model.clone(),
            dimensions: e.dimensions,
        }
    });
    Router::new(
        RouterConfig {
            caps: cfg.caps.clone(),
            roles: cfg.models.clone(),
            embeddings,
            kill,
        },
        PriceTable::from_json(prices).expect("mock prices"),
        backends.into_iter().collect(),
    )
    .with_pool(cfg.pool.clone())
    .expect("every pool entry is priced")
}

/// Web search that is never reached (scenarios before plan Task 5/12a).
/// Any call fails loudly instead of inventing results.
pub struct NoSearch;

impl WebSearch for NoSearch {
    fn search<'a>(
        &'a self,
        req: &'a SearchRequest,
    ) -> BoxFuture<'a, Result<SearchResponse, SearchError>> {
        let msg = format!("NoSearch: unexpected search {:?}", req.query);
        Box::pin(async move { Err(SearchError::Transport(msg)) })
    }
}

// v0 Task 11
/// `actual` against the committed `tests/e2e/artifacts/<name>` (a report,
/// say). With `ROOM_UPDATE_ARTIFACTS=1` it writes the file instead;
/// otherwise a missing file or any difference panics with a unified diff.
pub fn assert_text_artifact(name: &str, actual: &str) {
    let path = artifact_file(name);
    if std::env::var(UPDATE_VAR).as_deref() == Ok("1") {
        std::fs::write(&path, actual).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "artifact {} unreadable ({e}); run with {UPDATE_VAR}=1 to write it",
            path.display()
        )
    });
    if expected != actual {
        let diff = similar::TextDiff::from_lines(expected.as_str(), actual)
            .unified_diff()
            .context_radius(2)
            .header(&path.display().to_string(), "this run")
            .to_string();
        panic!(
            "artifact {} differs from this run; if intended, rerun with {UPDATE_VAR}=1\n{diff}",
            path.display()
        );
    }
}
