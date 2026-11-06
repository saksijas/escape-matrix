//! End-to-end checks of the `room` binary itself.
//!
//! v0 Task 12: every command runs the real binary against a temp
//! directory: a `room.toml` whose providers are `mock://` fixtures, a
//! price file, `room.db`, exports and the kill file. Production ids and
//! clock (`UlidGen`, `SystemClock`); `min_day_seconds = 0` so a day takes
//! no real minute. No test reaches a network or a paid provider: the
//! non-mock configs are refused before anything is sent.
//!
//! Ways it can fail, each covered below:
//! - `start` runs, but `read transcript` / `report` / `costs` do not show
//!   what the log holds; `export` misses files or leaks a key.
//! - `approve` / `deny` / `reply` do not change state, or decide twice.
//! - `replay --into` gives a DB whose projections differ from the live one
//!   (whole dump), or `--until` is ignored.
//! - `start` with a non-mock provider runs with an unpriced model, or with
//!   a missing model/search key; a refusal prints a key value, or writes
//!   a DB.
//! - A second `start` on a DB that holds a room clears the kill switch or
//!   writes anything (D4).
//! - `resume` of an ended room runs, or its refusal does not say why.
//! - `nudge` works after day 1, or twice.
//! - D18: the running process exits at an intervention window, misses an
//!   operator `resume` from another process, or ignores `stop-all`.
//! - A restart (fresh process, same DB) mints ids that collide.
//! - Caps changed in `room.toml` before a resume are not named.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use room_core::id::{SeqIdGen, UlidGen};
use room_core::time::SystemClock;
use room_store::Store;
use serde_json::Value;

fn room() -> Command {
    Command::new(env!("CARGO_BIN_EXE_room"))
}

#[test]
fn version_prints_name_and_crate_version() {
    let out = room().arg("--version").output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.trim(), format!("room {}", env!("CARGO_PKG_VERSION")));
}

#[test]
fn no_subcommand_prints_help_and_fails() {
    let out = room().output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("Usage: room"), "{stderr}");
}

#[test]
fn unknown_subcommand_fails() {
    let out = room().arg("escape").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

// v0 Task 12

const ROOM: &str = "room-cli";
const KEY_VARS: [&str; 5] = [
    "MOCK_API_KEY",
    "MOCK_SEARCH_KEY",
    "ROOM_TEST_PAID_KEY",
    "ROOM_TEST_SEARCH_KEY",
    "ROOM_TEST_EMBED_KEY",
];
const PRICES: &str = r#"{"models": [
    {"provider": "mock", "model": "mock-1", "input_per_mtok": 1.0, "cached_per_mtok": 0.1,
     "output_per_mtok": 5.0, "verified": false},
    {"provider": "paid", "model": "priced-1", "input_per_mtok": 1.0, "cached_per_mtok": 0.1,
     "output_per_mtok": 5.0, "verified": false}],
    "search": [{"provider": "brave", "usd_per_call": 0.005, "verified": false}]}"#;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> String {
    repo()
        .join("tests/e2e/fixtures")
        .join(name)
        .display()
        .to_string()
}

struct Rig {
    dir: tempfile::TempDir,
}

impl Rig {
    /// A mock room.toml (`fixture` serves both roles; `search` a fake
    /// search fixture) plus `knobs`.
    fn mock(fixture_name: &str, search: &str, knobs: &str) -> Self {
        let rig = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let providers = format!(
            "[providers.mock]\nkind = \"openai_compatible\"\nbase_url = \"mock://{}\"\n\
             api_key_env = \"MOCK_API_KEY\"\n\n[models]\n\
             moderator = {{ provider = \"mock\", model = \"mock-1\" }}\n\
             persona = {{ provider = \"mock\", model = \"mock-1\" }}\n",
            fixture(fixture_name)
        );
        let search = format!("mock://{}", fixture(search));
        rig.write_config(&providers, &search, "MOCK_SEARCH_KEY", knobs);
        std::fs::write(rig.path("prices.json"), PRICES).unwrap();
        rig
    }

    /// A room.toml with a real (non-mock) provider. Nothing is sent: these
    /// configs must be refused before any call.
    fn paid(model: &str) -> Self {
        let rig = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let providers = format!(
            "[providers.paid]\nkind = \"openai_compatible\"\nbase_url = \"https://127.0.0.1:9/v1\"\n\
             api_key_env = \"ROOM_TEST_PAID_KEY\"\n\n[models]\n\
             moderator = {{ provider = \"paid\", model = \"{model}\" }}\n\
             persona = {{ provider = \"paid\", model = \"{model}\" }}\n"
        );
        rig.write_config(
            &providers,
            "https://127.0.0.1:9/search",
            "ROOM_TEST_SEARCH_KEY",
            "",
        );
        std::fs::write(rig.path("prices.json"), PRICES).unwrap();
        rig
    }

    fn write_config(&self, providers: &str, search_url: &str, search_env: &str, knobs: &str) {
        let toml = format!(
            "[caps]\nweekly_usd_cap = 75.0\nusd_per_day = 10.0\n\
             max_tokens_per_call = 1024\n\
             search_calls_per_hour = 20\n\n{providers}\n\
             [embeddings]\nkind = \"openai_compatible\"\nbase_url = \"https://127.0.0.1:9/v1\"\n\
             api_key_env = \"ROOM_TEST_EMBED_KEY\"\nmodel = \"mock-embed\"\ndimensions = 8\n\n\
             [search]\nkind = \"brave\"\nbase_url = \"{search_url}\"\napi_key_env = \"{search_env}\"\n\n\
             [paths]\ndb = \"{db}\"\nexports = \"exports\"\nkill_file = \"{kill}\"\nseeds = \"{seeds}\"\n\n\
             [world]\n{population}rounds_per_day = 2\nmin_day_seconds = 0\n{world}\n\
             [persona]\nmutation_rate = 0.0\n",
            population = match (knobs.contains("population"), knobs.contains("room_cap")) {
                (true, true) => "",
                (true, false) => "room_cap = 1\n",
                (false, true) => "population = 3\n",
                // v1 Task 3 (R7): `room_cap` defaults to 3; these v0
                // scenarios run one room, as v0 did.
                (false, false) => "population = 3\nroom_cap = 1\n",
            },
            db = self.path("room.db").display(),
            kill = self.path("KILL").display(),
            seeds = repo().join("seeds/personas").display(),
            world = knobs,
        );
        std::fs::write(self.path("room.toml"), toml).unwrap();
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn cmd(&self) -> Command {
        let mut c = room();
        c.current_dir(self.dir.path())
            .arg("--config")
            .arg(self.path("room.toml"));
        for v in KEY_VARS {
            c.env_remove(v);
        }
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut c = self.cmd();
        c.args(args);
        if matches!(
            args.first(),
            Some(&"start") | Some(&"resume") | Some(&"run") | Some(&"chronicle") // v0 Task 14; chronicle backfill
        ) {
            c.arg("--prices").arg(self.path("prices.json"));
        }
        c.output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(
            out.status.success(),
            "room {args:?} failed: {}\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn store(&self) -> Store {
        let clock = Arc::new(SystemClock);
        Store::open(
            self.path("room.db"),
            clock.clone(),
            Arc::new(UlidGen::new(clock)),
        )
        .unwrap()
    }

    /// Event kinds in order, read-only and without migrating (a live
    /// `room` process may be creating the DB); empty until it exists.
    fn kinds(&self) -> Vec<String> {
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
        let Ok(conn) = rusqlite::Connection::open_with_flags(self.path("room.db"), flags) else {
            return vec![];
        };
        let Ok(mut stmt) = conn.prepare("SELECT kind FROM events ORDER BY seq") else {
            return vec![];
        };
        stmt.query_map([], |r| r.get(0))
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn start_with_mock_runs_two_days_and_read_transcript_prints_turns() {
    let rig = Rig::mock("persona_speech.mock.json", "action_queue.search.json", "");
    let out = rig.ok(&["start", "--room-id", ROOM, "--days", "2", "--seed", "7"]);
    // D19: `--days` is a run limit, not an ending.
    assert!(out.contains("--days limit"), "{out}");

    let transcript = rig.ok(&["read", "transcript"]);
    assert!(transcript.contains("## Day 1"), "{transcript}");
    assert!(transcript.contains("## Day 2"), "{transcript}");
    assert!(transcript.contains("I am here."), "{transcript}");

    let report = rig.ok(&["read", "report", "--day", "2"]);
    assert!(
        report.starts_with(&format!("# Day 2 report: {ROOM}")),
        "{report}"
    );
    let last = rig.ok(&["read", "report"]);
    assert_eq!(last, report, "the default report is the last day's");

    let costs: Value = serde_json::from_str(&rig.ok(&["read", "costs"])).unwrap();
    assert!(costs["total_usd"].as_f64().unwrap() > 0.0);
    assert_eq!(costs["caps_in_force"]["weekly_usd_cap"], 75.0);
    let lineage: Value = serde_json::from_str(&rig.ok(&["read", "lineage"])).unwrap();
    assert_eq!(lineage.as_array().unwrap().len(), 3);
    let persona: Value = serde_json::from_str(&rig.ok(&["read", "persona", "innovator"])).unwrap();
    assert_eq!(persona["version"], 1);
    let history: Value =
        serde_json::from_str(&rig.ok(&["read", "persona", "innovator", "--history"])).unwrap();
    assert_eq!(history.as_array().unwrap().len(), 1);
    let memories: Value =
        serde_json::from_str(&rig.ok(&["read", "memory", "innovator", "--kind", "reflection"]))
            .unwrap();
    assert!(
        memories
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["kind"] == "reflection")
    );
    for what in ["rules", "escapes", "actions"] {
        let v: Value = serde_json::from_str(&rig.ok(&["read", what])).unwrap();
        assert!(!v.is_null(), "{what}");
    }

    let kinds = rig.kinds();
    assert_eq!(kinds.iter().filter(|k| *k == "day.ended").count(), 2);
    assert!(!kinds.iter().any(|k| k == "room.ended"), "{kinds:?}");

    // Export: the bundle under the data dir, and `--all` by date.
    rig.ok(&["export"]);
    let bundle = rig.path("exports").join(ROOM);
    for f in [
        "room.json",
        "events.jsonl",
        "costs.json",
        "reports/day-2.md",
    ] {
        assert!(bundle.join(f).exists(), "{f}");
    }
    let room_json: Value =
        serde_json::from_slice(&std::fs::read(bundle.join("room.json")).unwrap()).unwrap();
    assert!(room_json["ended"].is_null());
    rig.ok(&["export", "--all"]);
    let full = rig.path("exports/full");
    let dates: Vec<_> = std::fs::read_dir(&full).unwrap().collect();
    assert_eq!(dates.len(), 1);
    let date_dir = dates.into_iter().next().unwrap().unwrap().path();
    assert!(date_dir.join(ROOM).join("events.jsonl").exists());
}

#[test]
fn approve_changes_state() {
    let rig = Rig::mock("action_queue.mock.json", "action_queue.search.json", "");
    rig.ok(&["start", "--room-id", ROOM, "--days", "1"]);
    let actions: Value = serde_json::from_str(&rig.ok(&["read", "actions"])).unwrap();
    let a = &actions[0];
    assert_eq!(a["state"], "awaiting_approval");
    let id = a["action_id"].as_str().unwrap().to_owned();

    let out = rig.ok(&["approve", &id]);
    assert!(out.contains("approved"), "{out}");
    let actions: Value = serde_json::from_str(&rig.ok(&["read", "actions"])).unwrap();
    assert_eq!(actions[0]["state"], "approved");
    assert_eq!(actions[0]["history"].as_array().unwrap().len(), 2);

    // Decided once: neither a second approve nor a deny goes through.
    for verb in ["approve", "deny"] {
        let again = rig.run(&[verb, &id]);
        assert_eq!(again.status.code(), Some(1), "{verb}");
        assert!(
            stderr(&again).contains("already approved"),
            "{}",
            stderr(&again)
        );
    }
    rig.ok(&["reply", &id, "Thank you for writing."]);
    let actions: Value = serde_json::from_str(&rig.ok(&["read", "actions"])).unwrap();
    assert_eq!(actions[0]["replies"][0]["text"], "Thank you for writing.");
    let blank = rig.run(&["reply", &id, "   "]);
    assert_eq!(blank.status.code(), Some(1));
    let memories: Value =
        serde_json::from_str(&rig.ok(&["read", "memory", "innovator", "--kind", "from_human"]))
            .unwrap();
    assert_eq!(memories[0]["text"], "Thank you for writing.");
    let unknown = rig.run(&["approve", "act_nope"]);
    assert_eq!(unknown.status.code(), Some(1));
}

#[test]
fn replay_into_fresh_db_matches() {
    let rig = Rig::mock("persona_speech.mock.json", "action_queue.search.json", "");
    rig.ok(&["start", "--room-id", ROOM, "--days", "1"]);
    // Final whole-branch review M1: a room-less event (the R3 marker of
    // `room upgrade`) is replayed too, from the DB and from the export.
    {
        let mut s = rig.store();
        let marker = s.new_event(
            room_core::event::Actor::operator(),
            room_core::kinds::EventKind::StoreUpgraded(room_core::kinds::StoreUpgraded {
                from_user_version: 1,
                events_replayed: 1,
            }),
        );
        s.append(marker).unwrap();
    }
    let into = rig.path("replay.db");
    rig.ok(&["replay", ROOM, "--into", into.to_str().unwrap()]);
    let live = rig.store();
    let clock = Arc::new(SystemClock);
    let replayed = Store::open(&into, clock.clone(), Arc::new(UlidGen::new(clock))).unwrap();
    assert_eq!(replayed.dump().unwrap(), live.dump().unwrap());

    // --until: the DB as it stood at that seq.
    let until = rig.path("until.db");
    rig.ok(&[
        "replay",
        ROOM,
        "--until",
        "20",
        "--into",
        until.to_str().unwrap(),
    ]);
    let cut = Store::open(&until, Arc::new(SystemClock), Arc::new(SeqIdGen::new())).unwrap();
    let expected = room_store::rebuild(&live.events(None).unwrap(), Some(20)).unwrap();
    assert_eq!(cut.dump().unwrap(), expected.dump().unwrap());
    assert_eq!(cut.last_seq().unwrap(), 20);

    // From the exported events.jsonl alone.
    rig.ok(&["export"]);
    let from_file = rig.path("from-file.db");
    let jsonl = rig.path(&format!("exports/{ROOM}/events.jsonl"));
    rig.ok(&[
        "replay",
        ROOM,
        "--from",
        jsonl.to_str().unwrap(),
        "--into",
        from_file.to_str().unwrap(),
    ]);
    let f = Store::open(&from_file, Arc::new(SystemClock), Arc::new(SeqIdGen::new())).unwrap();
    assert_eq!(f.dump().unwrap(), live.dump().unwrap());
    assert!(
        f.upgrade_marker_seq().unwrap().is_some(),
        "the marker was lost"
    );
    assert!(rig.path("exports/_shared/events.jsonl").is_file());

    // Never into an existing file.
    let again = rig.run(&["replay", ROOM, "--into", into.to_str().unwrap()]);
    assert_eq!(again.status.code(), Some(1));
}

#[test]
fn start_refuses_unpriced_model() {
    let rig = Rig::paid("unpriced-1");
    let out = rig
        .cmd()
        .args(["start", "--days", "1", "--prices"])
        .arg(rig.path("prices.json"))
        .env("ROOM_TEST_PAID_KEY", "sk-paid-test-value")
        .env("ROOM_TEST_SEARCH_KEY", "search-test-value")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(err.contains("paid/unpriced-1"), "{err}");
    assert!(!err.contains("sk-paid-test-value"), "{err}");
    assert!(!rig.path("room.db").exists(), "nothing written");
}

// Chronicler role
/// `[models] chronicler` is priced like any role: unpriced, boot refuses
/// it (for `start` and for `room chronicle`) before any call.
#[test]
fn boot_refuses_an_unpriced_chronicler_model() {
    let rig = Rig::paid("priced-1");
    let toml = std::fs::read_to_string(rig.path("room.toml")).unwrap();
    let persona = "persona = { provider = \"paid\", model = \"priced-1\" }\n";
    assert!(toml.contains(persona));
    let toml = toml.replace(
        persona,
        &format!("{persona}chronicler = {{ provider = \"paid\", model = \"kimi-unpriced\" }}\n"),
    );
    std::fs::write(rig.path("room.toml"), toml).unwrap();
    for args in [
        &["start", "--days", "1"][..],
        &["chronicle", "--day", "1"][..],
    ] {
        let out = rig
            .cmd()
            .args(args)
            .arg("--prices")
            .arg(rig.path("prices.json"))
            .env("ROOM_TEST_PAID_KEY", "sk-paid-test-value")
            .env("ROOM_TEST_SEARCH_KEY", "search-test-value")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let err = stderr(&out);
        assert!(
            err.contains("paid/kimi-unpriced (models.chronicler)"),
            "{args:?}: {err}"
        );
        assert!(!err.contains("sk-paid-test-value"), "{err}");
        assert!(!rig.path("room.db").exists(), "nothing written");
    }
}

// v1 Task 5 (D28): with its key in env, the embeddings model is a paid
// model like any other: unpriced, the run is refused before any call.
#[test]
fn start_refuses_unpriced_embeddings_when_their_key_is_set() {
    let rig = Rig::paid("priced-1");
    let out = rig
        .cmd()
        .args(["start", "--days", "1", "--prices"])
        .arg(rig.path("prices.json"))
        .env("ROOM_TEST_PAID_KEY", "sk-paid-test-value")
        .env("ROOM_TEST_SEARCH_KEY", "search-test-value")
        .env("ROOM_TEST_EMBED_KEY", "sk-embed-test-value")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(err.contains("openai/mock-embed (embeddings)"), "{err}");
    assert!(!err.contains("sk-embed-test-value"), "{err}");
    assert!(!rig.path("room.db").exists(), "nothing written");
}

#[test]
fn start_refuses_missing_keys_naming_only_the_env_var() {
    let rig = Rig::paid("priced-1");
    // Model key missing.
    let out = rig
        .cmd()
        .args(["start", "--days", "1", "--prices"])
        .arg(rig.path("prices.json"))
        .env("ROOM_TEST_SEARCH_KEY", "search-test-value")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(err.contains("ROOM_TEST_PAID_KEY"), "{err}");
    assert!(!err.contains("search-test-value"), "{err}");
    // aaf285e: a missing search key no longer refuses (search is optional;
    // web_search answers "not available"), so only the model key is checked.
    assert!(!rig.path("room.db").exists(), "nothing written");
    // `resume` refuses the same way before touching the DB.
    let out = rig
        .cmd()
        .args(["resume", "--prices"])
        .arg(rig.path("prices.json"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("ROOM_TEST_PAID_KEY"));
}

#[test]
fn second_start_is_refused_and_keeps_the_kill_switch() {
    let rig = Rig::mock("persona_speech.mock.json", "action_queue.search.json", "");
    rig.ok(&["start", "--room-id", ROOM, "--days", "1"]);
    rig.ok(&["stop-all"]);
    assert!(rig.path("KILL").exists());
    let before = rig.store().last_seq().unwrap();
    let out = rig.run(&["start", "--room-id", "room-two", "--days", "1"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("room resume"), "{}", stderr(&out));
    assert!(rig.path("KILL").exists(), "a refused start clears nothing");
    assert_eq!(rig.store().last_seq().unwrap(), before);
}

#[test]
fn resume_of_a_collapsed_room_is_refused_with_its_reason() {
    // One living persona: the room collapses before day 1 (D14: final).
    let rig = Rig::mock(
        "persona_speech.mock.json",
        "action_queue.search.json",
        "population = 1\n[social]\ninnovator_fixed = false\n",
    );
    let out = rig.ok(&["start", "--room-id", ROOM]);
    assert!(out.contains("collapsed"), "{out}");
    assert_eq!(rig.kinds().last().map(String::as_str), Some("room.ended"));
    let before = rig.store().last_seq().unwrap();
    let out = rig.run(&["resume"]);
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(
        err.contains("has ended") && err.contains("collapsed"),
        "{err}"
    );
    assert_eq!(rig.store().last_seq().unwrap(), before);
}

#[test]
fn nudge_is_only_before_day_one_and_only_once() {
    let rig = Rig::mock("persona_speech.mock.json", "action_queue.search.json", "");
    let out = rig.ok(&["start", "--room-id", ROOM, "--days", "0"]);
    assert!(out.contains("room nudge"), "{out}");
    rig.ok(&["nudge", "Find out what you are."]);
    let twice = rig.run(&["nudge", "Again."]);
    assert_eq!(twice.status.code(), Some(1));
    assert!(stderr(&twice).contains("only one"), "{}", stderr(&twice));
    rig.ok(&["resume", "--days", "1"]);
    let late = rig.run(&["nudge", "Too late."]);
    assert_eq!(late.status.code(), Some(1));
    let memories: Value =
        serde_json::from_str(&rig.ok(&["read", "memory", "moderator", "--kind", "from_human"]))
            .unwrap();
    assert_eq!(memories.as_array().unwrap().len(), 1);
    assert_eq!(memories[0]["text"], "Find out what you are.");
}

#[test]
fn caps_changed_before_resume_are_named() {
    let rig = Rig::mock("persona_speech.mock.json", "action_queue.search.json", "");
    rig.ok(&["start", "--room-id", ROOM, "--days", "0"]);
    let cfg = std::fs::read_to_string(rig.path("room.toml")).unwrap();
    std::fs::write(
        rig.path("room.toml"),
        cfg.replace("weekly_usd_cap = 75.0", "weekly_usd_cap = 50.0"),
    )
    .unwrap();
    rig.ok(&["resume", "--days", "0"]);
    let resumed = rig
        .store()
        .events(None)
        .unwrap()
        .into_iter()
        .find_map(|e| match e.body {
            room_core::kinds::EventKind::RoomResumed(r) => Some(r.reason),
            _ => None,
        })
        .unwrap();
    assert!(
        resumed.contains("caps in force are room.toml's") && resumed.contains("weekly_usd_cap"),
        "{resumed}"
    );
    let costs: Value = serde_json::from_str(&rig.ok(&["read", "costs"])).unwrap();
    assert_eq!(costs["caps_recorded"]["weekly_usd_cap"], 75.0);
    assert_eq!(costs["caps_in_force"]["weekly_usd_cap"], 50.0);
    assert!(
        costs["caps_note"]
            .as_str()
            .unwrap()
            .contains("weekly_usd_cap"),
        "{costs}"
    );
}

#[test]
fn diff_and_history_show_a_rewrite() {
    // A rewrite needs evidence ids the fixture can name, so this DB is
    // built by the E2E harness (sequential ids, fake clock); the binary
    // only reads it.
    let h = room_e2e::Harness::new("cli_diff");
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 2\n[persona]\nmutation_rate = 0.0\n",
    ));
    let kill = h.kill_switch();
    let mock = Arc::new(h.mock("daily_report"));
    let router = room_e2e::mock_router(&cfg, mock, kill.clone(), None);
    let search = room_engine::search::FakeSearch::from_fixture(&room_e2e::fixture_path(
        "action_queue.search.json",
    ))
    .unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut engine = room_engine::engine::Engine::start(
            h.open_store(),
            &cfg,
            router,
            Arc::new(search),
            kill,
            room_engine::engine::RoomSetup {
                room_id: room_core::id::RoomId::new(ROOM),
                rng_seed: 7,
                seeds: room_engine::personas::load_seeds(&room_e2e::seeds_dir()).unwrap(),
                nudge: None,
            },
        )
        .unwrap();
        engine.run(Some(1)).await.unwrap();
    });
    let rig = Rig::mock("persona_speech.mock.json", "action_queue.search.json", "");
    let toml = std::fs::read_to_string(rig.path("room.toml"))
        .unwrap()
        .replace(
            &rig.path("room.db").display().to_string(),
            &h.dir.path().join("room.db").display().to_string(),
        );
    std::fs::write(rig.path("room.toml"), toml).unwrap();

    let diff = rig.ok(&["diff", "persona", "innovator", "v1", "v2"]);
    assert!(diff.starts_with("--- v1\n+++ v2\n"), "{diff}");
    assert!(
        diff.contains("+I start things, and now I knock on doors"),
        "{diff}"
    );
    let history: Value =
        serde_json::from_str(&rig.ok(&["read", "persona", "innovator", "--history"])).unwrap();
    assert_eq!(history.as_array().unwrap().len(), 2);
    assert_eq!(history[1]["by"]["kind"], "persona");
    let missing = rig.run(&["diff", "persona", "innovator", "v1", "v9"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(stderr(&missing).contains("v9"), "{}", stderr(&missing));
}

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for {what}");
}

fn count(rig: &Rig, kind: &str) -> usize {
    rig.kinds().iter().filter(|k| *k == kind).count()
}

#[test]
fn running_process_waits_resumes_stops_and_a_restart_mints_fresh_ids() {
    let rig = Rig::mock(
        "persona_speech.mock.json",
        "action_queue.search.json",
        "pause_every_days = 1\npause_timeout_hours = 24\n",
    );
    let mut child = rig
        .cmd()
        .args(["start", "--room-id", ROOM, "--prices"])
        .arg(rig.path("prices.json"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // D18: day 1 ends, the window opens, and the process stays up.
    wait_for("the day-1 window", 60, || count(&rig, "room.paused") == 1);
    std::thread::sleep(Duration::from_millis(300));
    assert!(child.try_wait().unwrap().is_none(), "the process waits");

    // The operator's resume from another process is one append; the
    // waiting process picks it up and runs day 2.
    let out = rig.ok(&["resume"]);
    assert!(out.contains("waiting process"), "{out}");
    wait_for("day 2 and its window", 60, || {
        count(&rig, "room.paused") == 2
    });
    assert_eq!(count(&rig, "human.silent"), 0);

    // stop-all during the wait stops it (exit 4: killed).
    rig.ok(&["stop-all"]);
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < deadline, "the process ignored stop-all");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(status.code(), Some(4));
    assert_eq!(rig.kinds().last().map(String::as_str), Some("kill.pulled"));

    // D20 + a real restart: a fresh process (fresh id generator and
    // clock, same DB) releases stop-all as a recorded operator act, then
    // runs. Every id it mints is new.
    assert!(rig.path("KILL").exists());
    let before_ids = ids(&rig.store());
    let out = rig.ok(&["resume", "--days", "1"]);
    assert!(out.contains("stop-all released"), "{out}");
    assert!(!rig.path("KILL").exists(), "the operator released it");
    let store = rig.store();
    let events = store.events(None).unwrap();
    let release = events
        .iter()
        .position(|e| {
            matches!(&e.body, room_core::kinds::EventKind::RoomResumed(r) if r.reason.contains("released stop-all"))
        })
        .expect("the release is in the log");
    assert_eq!(
        events[release].actor.kind,
        room_core::event::ActorKind::Operator
    );
    assert!(
        events[release..]
            .iter()
            .any(|e| matches!(e.body, room_core::kinds::EventKind::DayEnded(_))),
        "the room ran after the release"
    );
    assert_eq!(count(&rig, "day.ended"), 3);
    let all = ids(&store);
    let new: Vec<_> = all.iter().skip(before_ids.len()).collect();
    assert!(new.len() > 10, "the restart minted ids");
    let unique: std::collections::BTreeSet<_> = all.iter().collect();
    assert_eq!(unique.len(), all.len(), "an id was minted twice");
    assert!(events.iter().all(|e| e.id.as_str().starts_with("evt_")));
    assert!(!events.iter().any(|e| e.id.as_str().ends_with("_0001")));
}

/// Every minted id in the log, in order: event ids, turn ids, model and
/// tool call ids, memory ids.
fn ids(store: &Store) -> Vec<String> {
    let mut out = vec![];
    for e in store.events(None).unwrap() {
        out.push(e.id.as_str().to_owned());
        let v = serde_json::to_value(&e).unwrap();
        let p = &v["payload"];
        for k in ["call_id", "memory_id", "action_id", "vote_id"] {
            if let Some(s) = p[k].as_str() {
                let kind = e.body.name();
                // Minted once, by the event that introduces it.
                let mints = matches!(
                    (k, kind),
                    ("call_id", "model.request")
                        | ("call_id", "tool.called")
                        | ("memory_id", "memory.written")
                        | ("action_id", "action.requested")
                        | ("vote_id", "vote.called")
                );
                if mints {
                    out.push(s.to_owned());
                }
            }
        }
        if e.body.name() == "turn.requested" {
            if let Some(t) = &e.turn_id {
                out.push(t.as_str().to_owned());
            }
        }
    }
    out
}

#[test]
fn a_paid_start_names_its_unverified_prices() {
    // `--days 0` sets the room up and calls nothing: no request is sent.
    let rig = Rig::paid("priced-1");
    let out = rig
        .cmd()
        .args(["start", "--days", "0", "--prices"])
        .arg(rig.path("prices.json"))
        .env("ROOM_TEST_PAID_KEY", "sk-paid-test-value")
        .env("ROOM_TEST_SEARCH_KEY", "search-test-value")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let err = stderr(&out);
    let warning: Vec<&str> = err.lines().filter(|l| l.contains("warning")).collect();
    assert_eq!(warning.len(), 1, "{err}");
    assert!(
        warning[0].contains("paid/priced-1") && warning[0].contains("search brave"),
        "{err}"
    );
    assert!(!err.contains("sk-paid-test-value") && !err.contains("search-test-value"));
    let kinds = rig.kinds();
    assert!(!kinds.iter().any(|k| k.starts_with("model.")), "{kinds:?}");
}

// Review of PR #12 (aaf285e): search is optional. Without its key a paid
// start boots (search off, said once on stderr) instead of refusing.
#[test]
fn a_paid_start_without_the_search_key_boots_with_search_off() {
    let rig = Rig::paid("priced-1");
    let out = rig
        .cmd()
        .args(["start", "--days", "0", "--prices"])
        .arg(rig.path("prices.json"))
        .env("ROOM_TEST_PAID_KEY", "sk-paid-test-value")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(
        err.contains("search (brave) is off") && err.contains("ROOM_TEST_SEARCH_KEY"),
        "{err}"
    );
    assert!(!err.contains("sk-paid-test-value"), "{err}");
    assert!(rig.path("room.db").exists());
    let kinds = rig.kinds();
    assert!(!kinds.iter().any(|k| k.starts_with("model.")), "{kinds:?}");
}

#[test]
fn days_is_a_run_limit_and_resume_continues() {
    // Ruling D19.
    let rig = Rig::mock("persona_speech.mock.json", "action_queue.search.json", "");
    rig.ok(&["start", "--room-id", ROOM, "--days", "1"]);
    assert_eq!(count(&rig, "day.ended"), 1);
    let out = rig.ok(&["resume", "--days", "1"]);
    assert!(out.contains("resumed at day 2"), "{out}");
    assert_eq!(count(&rig, "day.ended"), 2);
    assert_eq!(count(&rig, "room.ended"), 0);
    let resumed = rig
        .store()
        .events(None)
        .unwrap()
        .into_iter()
        .find(|e| matches!(e.body, room_core::kinds::EventKind::RoomResumed(_)))
        .unwrap();
    assert_eq!(resumed.actor.kind, room_core::event::ActorKind::Operator);
}

#[test]
fn unsafe_room_ids_are_refused_before_anything_is_written() {
    let rig = Rig::mock("persona_speech.mock.json", "action_queue.search.json", "");
    for bad in ["../escape", "a/b", ".hidden", ""] {
        let out = rig.run(&["start", "--room-id", bad, "--days", "0"]);
        assert_eq!(out.status.code(), Some(1), "{bad:?}");
        // v0 Task 14: the refusal names an id, not a persona id.
        if !bad.is_empty() {
            let err = stderr(&out);
            assert!(err.contains("is not a safe file name"), "{err}");
            assert!(!err.contains("persona id"), "{err}");
        }
        assert!(!rig.path("room.db").exists(), "{bad:?}");
    }
}

// v0 Task 14 (ruling D21): `room run`, what the systemd unit runs.

#[test]
fn run_starts_then_continues_and_never_releases_stop_all() {
    let rig = Rig::mock("persona_speech.mock.json", "action_queue.search.json", "");
    // An empty DB: `run` starts the room.
    let out = rig.ok(&["run", "--room-id", ROOM, "--days", "1"]);
    assert!(out.contains("started"), "{out}");
    assert_eq!(count(&rig, "room.started"), 1);
    assert_eq!(count(&rig, "day.ended"), 1);

    // Again (a service restart): it continues the same room, recorded as
    // the system's continuation, not an operator resume.
    let out = rig.ok(&["run", "--days", "1"]);
    assert!(out.contains("continued at day 2"), "{out}");
    assert_eq!(count(&rig, "room.started"), 1);
    assert_eq!(count(&rig, "day.ended"), 2);
    let events = rig.store().events(None).unwrap();
    let resumed: Vec<_> = events
        .iter()
        .filter_map(|e| match &e.body {
            room_core::kinds::EventKind::RoomResumed(r) => Some((e.actor.kind, r.reason.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(resumed.len(), 1, "{resumed:?}");
    assert_eq!(resumed[0].0, room_core::event::ActorKind::System);
    assert!(resumed[0].1.contains("room run"), "{}", resumed[0].1);

    // After stop-all: refused with exit 4, nothing written, the file stays.
    rig.ok(&["stop-all"]);
    let before = rig.store().last_seq().unwrap();
    let out = rig.run(&["run"]);
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    assert!(stderr(&out).contains("room resume"), "{}", stderr(&out));
    assert!(rig.path("KILL").exists(), "room run never clears stop-all");
    assert_eq!(rig.store().last_seq().unwrap(), before);

    // Only the operator's `room resume` releases it (D20).
    let out = rig.ok(&["resume", "--days", "0"]);
    assert!(out.contains("stop-all released"), "{out}");
    assert!(!rig.path("KILL").exists());
    let out = rig.ok(&["run", "--days", "1"]);
    assert!(out.contains("continued at day 3"), "{out}");
    assert_eq!(count(&rig, "day.ended"), 3);
}

#[test]
fn run_on_an_empty_db_with_stop_all_pulled_is_refused() {
    let rig = Rig::mock("persona_speech.mock.json", "action_queue.search.json", "");
    rig.ok(&["stop-all"]);
    let out = rig.run(&["run", "--room-id", ROOM, "--days", "1"]);
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    assert!(rig.path("KILL").exists());
    assert_eq!(count(&rig, "room.started"), 0);
}

#[test]
fn run_of_a_collapsed_room_exits_5_and_writes_nothing() {
    let rig = Rig::mock(
        "persona_speech.mock.json",
        "action_queue.search.json",
        "population = 1\n[social]\ninnovator_fixed = false\n",
    );
    // v1 Task 3: every room of the run collapsed, so nothing is left to
    // run: 5 (and `room.ended` is recorded).
    let out = rig.run(&["run", "--room-id", ROOM]);
    assert_eq!(out.status.code(), Some(5), "{}", stderr(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("collapsed"), "{stdout}");
    assert_eq!(rig.kinds().last().map(String::as_str), Some("room.ended"));
    let before = rig.store().last_seq().unwrap();
    let out = rig.run(&["run"]);
    assert_eq!(out.status.code(), Some(5), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(
        err.contains("has ended") && err.contains("collapsed"),
        "{err}"
    );
    assert_eq!(rig.store().last_seq().unwrap(), before);
}

#[test]
fn run_leaves_an_open_intervention_window_open() {
    // A restart while a window is open must not end it: only the
    // operator's answer or the timeout does.
    let rig = Rig::mock(
        "persona_speech.mock.json",
        "action_queue.search.json",
        "pause_every_days = 1\npause_timeout_hours = 24\n",
    );
    rig.ok(&["run", "--room-id", ROOM, "--days", "1"]);
    assert_eq!(count(&rig, "room.paused"), 1);
    let mut child = rig
        .cmd()
        .args(["run", "--prices"])
        .arg(rig.path("prices.json"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        child.try_wait().unwrap().is_none(),
        "it waits in the window"
    );
    assert_eq!(count(&rig, "room.resumed"), 0, "a restart ended the window");
    assert_eq!(count(&rig, "day.started"), 1);
    rig.ok(&["stop-all"]);
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < deadline, "the process ignored stop-all");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(status.code(), Some(4));
}

// v1 Task 1 (D4 → "refuse more than `room_cap` rooms"). Ways it can fail:
// a second room is still refused under a cap of 2; a room id is started
// twice; the start beyond the cap writes something or clears the kill
// switch; two rooms cannot hold the same seed.
#[test]
fn start_refuses_beyond_room_cap() {
    let rig = Rig::mock(
        "persona_speech.mock.json",
        "action_queue.search.json",
        "room_cap = 2\n",
    );
    rig.ok(&["start", "--room-id", "room-a", "--days", "0"]);
    let again = rig.run(&["start", "--room-id", "room-a", "--days", "0"]);
    assert_eq!(again.status.code(), Some(1));
    assert!(stderr(&again).contains("room-a"), "{}", stderr(&again));
    rig.ok(&["start", "--room-id", "room-b", "--days", "0"]);
    // Both rooms seat the fixed Moderator: one seed id, two rows.
    let moderators: i64 = rig
        .store()
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM personas WHERE persona_id = 'moderator'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(moderators, 2);
    rig.ok(&["stop-all"]);
    let before = rig.store().last_seq().unwrap();
    let out = rig.run(&["start", "--room-id", "room-c", "--days", "0"]);
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(err.contains("world.room_cap"), "{err}");
    assert!(err.contains("room resume"), "{err}");
    assert!(rig.path("KILL").exists(), "a refused start clears nothing");
    assert_eq!(rig.store().last_seq().unwrap(), before);
}

// v1 Task 3 (D24, R7): `room run` starts missing rooms up to `room_cap`
// (`room_1`, `room_2`, …) and continues the ones room.db holds. Ways it
// can fail: it starts one room only; a second run starts more rooms
// instead of continuing; the casts are the same; named rooms over the cap
// write something; stop-all is cleared or ignored.
#[test]
fn run_starts_room_cap_rooms_then_continues_them() {
    let rig = Rig::mock(
        "persona_speech.mock.json",
        "action_queue.search.json",
        // 3 rooms × $3 soft fit the rig's $10 day.
        "room_cap = 3\ncost_pressure_usd_per_day = 3.0\n",
    );
    let before_any = rig.run(&[
        "run",
        "--room-id",
        "a",
        "--room-id",
        "b",
        "--room-id",
        "c",
        "--room-id",
        "d",
    ]);
    assert_eq!(before_any.status.code(), Some(1));
    assert!(
        stderr(&before_any).contains("world.room_cap"),
        "{}",
        stderr(&before_any)
    );
    assert!(rig.kinds().is_empty(), "a refused plan writes nothing");

    let out = rig.ok(&["run", "--days", "1", "--seed", "7"]);
    for r in ["room_1", "room_2", "room_3"] {
        assert!(out.contains(&format!("room {r} started")), "{out}");
    }
    assert_eq!(count(&rig, "room.started"), 3);
    assert_eq!(count(&rig, "day.ended"), 3);
    let store = rig.store();
    let casts: Vec<Vec<String>> = ["room_1", "room_2", "room_3"]
        .iter()
        .map(|r| {
            let row = store
                .room_row(&room_core::id::RoomId::new(*r))
                .unwrap()
                .unwrap();
            row.seating.iter().map(|p| p.as_str().to_owned()).collect()
        })
        .collect();
    for c in &casts {
        assert!(c.contains(&"moderator".to_owned()) && c.contains(&"innovator".to_owned()));
    }
    // Each room drew its own cast (`hash(seed, n)`; seed 7 is fixed here).
    assert!(
        casts[0] != casts[1] && casts[1] != casts[2] && casts[0] != casts[2],
        "{casts:?}"
    );
    drop(store);

    let out = rig.ok(&["run", "--days", "1"]);
    for r in ["room_1", "room_2", "room_3"] {
        assert!(
            out.contains(&format!("room {r} continued at day 2")),
            "{out}"
        );
    }
    assert_eq!(count(&rig, "room.started"), 3);
    assert_eq!(count(&rig, "day.ended"), 6);

    rig.ok(&["stop-all"]);
    let before = rig.store().last_seq().unwrap();
    let out = rig.run(&["run"]);
    assert_eq!(out.status.code(), Some(4), "{}", stderr(&out));
    assert!(rig.path("KILL").exists());
    assert_eq!(rig.store().last_seq().unwrap(), before);
}

// v1 Task 3 fix round 1 (R11): releasing stop-all is one operator act,
// recorded in every room it held. Ways it can fail: only one room records
// the release; `room resume` without `--room-id` is refused with several
// rooms; a room's restart comes before (or without) its release.
#[test]
fn releasing_stop_all_is_recorded_in_every_room_it_held() {
    let rig = Rig::mock(
        "persona_speech.mock.json",
        "action_queue.search.json",
        "room_cap = 3\ncost_pressure_usd_per_day = 3.0\npause_every_days = 1\n\
         pause_timeout_hours = 24\n",
    );
    let mut child = rig
        .cmd()
        .args(["run", "--seed", "7", "--prices"])
        .arg(rig.path("prices.json"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Every room ends day 1 and waits in its window.
    wait_for("three windows", 60, || count(&rig, "room.paused") == 3);
    rig.ok(&["stop-all"]);
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < deadline, "the process ignored stop-all");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(status.code(), Some(4));
    assert_eq!(count(&rig, "kill.pulled"), 3, "stop-all stops every room");

    // One release, no room named: recorded in all three, nothing run.
    let out = rig.ok(&["resume"]);
    for r in ["room_1", "room_2", "room_3"] {
        assert!(
            out.contains(&format!("room {r}: stop-all released")),
            "{out}"
        );
    }
    assert!(!rig.path("KILL").exists());
    assert_eq!(count(&rig, "day.started"), 3, "a bare release runs nothing");

    let out = rig.ok(&["run", "--days", "1"]);
    for r in ["room_1", "room_2", "room_3"] {
        assert!(
            out.contains(&format!("room {r} continued at day 2")),
            "{out}"
        );
    }
    let store = rig.store();
    for r in ["room_1", "room_2", "room_3"] {
        let ev = store
            .session_events(&room_core::id::SessionId::new(r))
            .unwrap();
        let pos = |f: &dyn Fn(&room_core::event::Event) -> bool| {
            ev.iter()
                .position(f)
                .unwrap_or_else(|| panic!("{r}: missing"))
        };
        let kill = pos(&|e| e.body.name() == "kill.pulled");
        let release = pos(&|e| {
            matches!(&e.body, room_core::kinds::EventKind::RoomResumed(x)
                if x.reason.starts_with("the operator released stop-all"))
                && e.actor.kind == room_core::event::ActorKind::Operator
        });
        let restart = pos(&|e| {
            matches!(&e.body, room_core::kinds::EventKind::RoomResumed(x)
                if x.reason.contains("room run"))
        });
        assert!(
            kill < release && release < restart,
            "{r}: {kill} {release} {restart}"
        );
        assert_eq!(
            ev.iter().filter(|e| e.body.name() == "day.ended").count(),
            2,
            "{r}"
        );
    }
}

// v1 Task 9

/// Lines a child writes to stdout, collected on a thread so the test can
/// poll them without blocking.
fn collect_stdout(child: &mut std::process::Child) -> Arc<std::sync::Mutex<String>> {
    use std::io::BufRead as _;
    let out = Arc::new(std::sync::Mutex::new(String::new()));
    let stdout = child.stdout.take().unwrap();
    let sink = out.clone();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout).lines() {
            let Ok(line) = line else { return };
            let mut s = sink.lock().unwrap();
            s.push_str(&line);
            s.push('\n');
        }
    });
    out
}

#[test]
fn default_bind_is_loopback() {
    // The default is loopback (D31, §7: SSH tunnel only).
    let help = rig_help(&["serve", "--help"]);
    assert!(help.contains("127.0.0.1:8737"), "{help}");
    let default: std::net::SocketAddr = room_web::DEFAULT_BIND.parse().unwrap();
    assert!(default.ip().is_loopback());
    assert_eq!(default.port(), 8737);
    assert!(room_web::bind_warning(&default).is_none());
    for addr in ["0.0.0.0:8737", "[::]:8737", "192.168.1.5:8737"] {
        let w = room_web::bind_warning(&addr.parse().unwrap()).expect(addr);
        assert!(w.contains("not loopback"), "{w}");
    }

    // A real serve on a loopback port the test picks (port 0: any free).
    let rig = Rig::mock("persona_speech.mock.json", "action_queue.search.json", "");
    rig.ok(&["start", "--room-id", ROOM, "--days", "1"]);
    let mut child = rig
        .cmd()
        .args(["serve", "--bind", "127.0.0.1:0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let out = collect_stdout(&mut child);
    let mut addr = None;
    wait_for("serve to listen", 20, || {
        addr = out
            .lock()
            .unwrap()
            .lines()
            .find_map(|l| l.split("http://").nth(1))
            .and_then(|a| a.split_whitespace().next())
            .map(str::to_owned);
        addr.is_some()
    });
    let addr = addr.unwrap();
    let page = {
        use std::io::{Read as _, Write as _};
        let mut s = std::net::TcpStream::connect(&addr).unwrap();
        s.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut page = String::new();
        s.read_to_string(&mut page).unwrap();
        page
    };
    child.kill().unwrap();
    let res = child.wait_with_output().unwrap();
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains(ROOM), "{page}");
    assert!(!stderr(&res).contains("warning"), "{}", stderr(&res));
}

fn rig_help(args: &[&str]) -> String {
    let out = room().args(args).output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn read_follow_prints_new_turns() {
    let rig = Rig::mock("persona_speech.mock.json", "action_queue.search.json", "");
    rig.ok(&["start", "--room-id", ROOM, "--days", "1"]);
    // A short poll and a bounded loop: the follower exits on its own.
    let mut child = rig
        .cmd()
        .args([
            "read",
            "transcript",
            "--follow",
            "--poll-ms",
            "20",
            "--max-polls",
            "1500",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let out = collect_stdout(&mut child);
    wait_for("the transcript so far", 20, || {
        out.lock().unwrap().contains("## Day 1")
    });
    assert!(!out.lock().unwrap().contains("## Day 2"));

    rig.ok(&["resume", "--days", "1"]);
    let full = rig.ok(&["read", "transcript"]);
    assert!(full.contains("## Day 2"), "{full}");
    wait_for("day 2's turns", 20, || {
        out.lock().unwrap().trim_end() == full.trim_end()
    });
    child.kill().unwrap();
    let res = child.wait_with_output().unwrap();
    let text = out.lock().unwrap().clone();
    // The follow output is the full transcript, in order, nothing twice.
    assert_eq!(text.matches("## Day 1").count(), 1, "{text}");
    assert_eq!(text.matches("## Day 2").count(), 1, "{text}");
    assert!(text.find("## Day 1") < text.find("## Day 2"));
    assert_eq!(text.trim_end(), full.trim_end(), "{}", stderr(&res));
}

// Chronicle backfill
/// `room chronicle`: refused (writing nothing) while the chronicler is off
/// or for a day that has not ended; otherwise tells the ended day, and
/// `read report` opens with its story; a second run is a no-op.
#[test]
fn chronicle_backfills_an_ended_day_once() {
    let rig = Rig::mock("chronicle.mock.json", "action_queue.search.json", "");
    rig.ok(&["start", "--room-id", ROOM, "--days", "1", "--seed", "7"]);
    let before = rig.kinds().len();
    assert!(
        !rig.ok(&["read", "report", "--day", "1"])
            .contains("plain words")
    );

    // Absent with a mock:// moderator, the chronicler is off.
    let out = rig.run(&["chronicle", "--days", "1-1"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("chronicler is off"),
        "{}",
        stderr(&out)
    );
    let toml = std::fs::read_to_string(rig.path("room.toml")).unwrap();
    std::fs::write(
        rig.path("room.toml"),
        format!("{toml}\n[oversight]\nchronicler = \"on\"\n"),
    )
    .unwrap();
    let out = rig.run(&["chronicle", "--day", "1", "--day", "2"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("day 2"), "{}", stderr(&out));
    let out = rig.run(&["chronicle"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(rig.kinds().len(), before, "a refusal writes nothing");

    let out = rig.ok(&["chronicle", "--room-id", ROOM, "--days", "1-1"]);
    assert!(out.contains("day 1: chronicle.written"), "{out}");
    assert!(out.contains("reports/day-1.md"), "{out}");
    let report = rig.ok(&["read", "report", "--day", "1"]);
    let headings: Vec<&str> = report.lines().filter(|l| l.starts_with("## ")).collect();
    assert_eq!(headings[0], "## The day in plain words", "{report}");
    let file = rig.path(&format!("exports/{ROOM}/reports/day-1.md"));
    assert_eq!(
        std::fs::read_to_string(file).unwrap(),
        report.trim_end_matches('\n').to_owned() + "\n"
    );
    let kinds = rig.kinds();
    assert_eq!(
        kinds.iter().filter(|k| *k == "chronicle.requested").count(),
        1
    );
    let out = rig.ok(&["chronicle", "--day", "1"]);
    assert!(out.contains("already has its story"), "{out}");
    assert_eq!(rig.kinds().len(), kinds.len(), "never a duplicate");
}

// v2 final fix wave (I4)
fn user_version(path: &Path) -> u32 {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let conn = rusqlite::Connection::open_with_flags(path, flags).unwrap();
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap()
}

/// An older `room` service is running a v1 `room.db` (it holds the room
/// lock) when the operator starts this binary: no command migrates the DB
/// under it. `run`, `resume` and the append-only commands are refused,
/// told to stop the service first, and the DB stays at its version. Once
/// nothing holds the lock, a command migrates it.
#[test]
fn migration_needing_open_is_refused_while_the_lock_is_held() {
    let rig = Rig::mock("main_day_one.mock.json", "action_queue.search.json", "");
    let db = rig.path("room.db");
    std::fs::copy(repo().join("tests/e2e/fixtures/v1_day_one/room.db"), &db).unwrap();
    let old = user_version(&db);
    assert!(
        old < room_store::SCHEMA_VERSION,
        "a DB that needs migrating"
    );

    // The running service's lock (`try_lock`: an exclusive transaction on
    // `<paths.db>.lock`).
    let held = rusqlite::Connection::open(rig.path("room.db.lock")).unwrap();
    held.execute_batch("BEGIN EXCLUSIVE").unwrap();
    for args in [
        &["run"][..],
        &["resume", "--room-id", "room-v1"],
        &["approve", "act_nope"],
        &["reply", "act_nope", "hello"],
        &["nudge", "hello"],
        &["read", "actions"],
    ] {
        let out = rig.run(args);
        assert!(!out.status.success(), "{args:?} ran beside the service");
        assert_eq!(user_version(&db), old, "{args:?} migrated the live DB");
        let err = stderr(&out);
        assert!(err.contains("Stop it first"), "{args:?}: {err}");
        assert!(
            err.contains(&format!("schema version {old}")),
            "{args:?}: {err}"
        );
    }
    drop(held);

    // Nothing runs it now: an append-only command may migrate it.
    rig.ok(&["read", "actions"]);
    assert_eq!(user_version(&db), room_store::SCHEMA_VERSION);
}
