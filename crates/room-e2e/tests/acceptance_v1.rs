//! v1 acceptance (design v1 §6 item 10; plan Task 10): three rooms × seven
//! sim days on the mock, every v1 feature live at once — one process, one
//! store, one budget gate, one router, one kill switch, commons notes,
//! embeddings (mock vectors), relationship respect and warmth, a drift
//! audit that quarantines across a real Europe/Sarajevo week boundary, and
//! one approved email sent by the outbox through a fake mailer.
//!
//! The run has two `room run`s, as a service restart gives: days 1–3 start
//! on Thursday 2026-11-05; the operator approves one of the three queued
//! letters; the clock moves to Monday 2026-11-09 00:00 local; days 4–7
//! continue every room with the outbox polled beside them.
//!
//! The caps are the v1 caps (week $75, day $12, per room hard $5 and soft
//! $3.50, `room_cap` 3) divided by [`SCALE`], so the mock's tiny spend
//! meets them: the per-room soft cap binds, and that room waits it out
//! while the others go on.
//!
//! Ways it can fail, each covered below:
//! - A room's `events.jsonl` does not replay to exactly its own rows, or
//!   the rooms' logs together do not replay to the whole DB byte for byte.
//! - At some point of the log the combined spend (settled costs plus open
//!   reservations, as the gate counts it) is over the week, the day, a
//!   room's hard day cap or its soft cap; a reservation was granted that
//!   did not fit; a clamp was recorded that did fit; a reservation is never
//!   settled, or settled twice.
//! - The soft cap never binds (the cap walk would be vacuous), a soft
//!   clamp parks the room instead of waiting, or the other rooms stop while
//!   one waits.
//! - A row was updated or deleted: a dump taken after the first run is not
//!   a subset of the final dump, a table lacks its append-only triggers,
//!   or a table with rows accepts `UPDATE`/`DELETE`.
//! - A key, the SMTP password or login, or the recipient reaches the DB,
//!   the log, an export bundle, a daily report or any web page; or the
//!   sentinel keys never reached the provider (the check would be vacuous).
//! - A feature silently stops being exercised: no commons note, no
//!   vector, no respect/warmth, no quarantine (or one without the week
//!   turning), no sent email, or an unapproved letter is sent.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use room_core::config::OuterConfig;
use room_core::event::{Event, read_jsonl, write_jsonl};
use room_core::id::{ActionId, RoomId, SessionId};
use room_core::kinds::{AuditVerdict, BudgetScope, EventKind};
use room_core::time::{Clock, Timestamp, sarajevo_week};
use room_e2e::{Harness, NoSearch};
use room_engine::day::{DayOutcome, Wait};
use room_engine::engine::{Engine, Resumer, RoomSetup};
use room_engine::outbox::Outbox;
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{Plan, RoomEnd, Stop, plan_rooms, run_rooms, verdict};
use room_llm::{BudgetGate, GateCaps, MockTransport, Router, Secrets};
use room_mail::{FakeMailer, SmtpSettings};
use room_store::SharedStore;
use room_tools::KillSwitch;
use tower::ServiceExt as _;

/// The v1 caps divided by this (see the module doc).
const SCALE: f64 = 100.0;
const BASE_SEED: u64 = 7;
const HOUR: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR;
const WEEK_MS: i64 = 7 * DAY_MS;
/// Monday 2026-11-09 00:00 Europe/Sarajevo (CET): the second real week.
const MONDAY: &str = "2026-11-08T23:00:00.000Z";
/// The placeholder recipient (no real address is ever committed).
const TO: &str = "you@example.invalid";

// Sentinels: what the test's env holds. None may appear in any output.
const CHAT_KEY: &str = "sk-SENTINEL-chat-0f3a9c";
const EMBED_KEY: &str = "sk-SENTINEL-embed-7b21e4";
const SEARCH_KEY: &str = "SENTINEL-brave-55d0aa";
const SMTP_PASS: &str = "pw-SENTINEL-smtp-c0ffee";
const SMTP_USER: &str = "room-bot-sentinel@example.invalid";
const SMTP_HOST: &str = "smtp-sentinel.example.invalid";

/// The process env of this run (`room.env` on a server).
fn env(name: &str) -> Option<String> {
    Some(
        match name {
            "MOCK_API_KEY" => CHAT_KEY,
            "MOCK_EMBEDDINGS_KEY" => EMBED_KEY,
            "MOCK_SEARCH_KEY" => SEARCH_KEY,
            "ROOM_SMTP_HOST" => SMTP_HOST,
            "ROOM_SMTP_PORT" => "587",
            "ROOM_SMTP_USER" => SMTP_USER,
            "ROOM_SMTP_PASS" => SMTP_PASS,
            _ => return None,
        }
        .to_owned(),
    )
}

fn secrets() -> [&'static str; 6] {
    [CHAT_KEY, EMBED_KEY, SEARCH_KEY, SMTP_PASS, SMTP_USER, TO]
}

fn cfg() -> OuterConfig {
    let soft = 3.5 / SCALE;
    room_e2e::with_seeds(room_e2e::mock_config_caps(
        &format!(
            "[world]\npopulation = 3\nrounds_per_day = 1\nmin_day_seconds = 0\n\
             cost_pressure_usd_per_day = {soft:?}\n\
             [persona]\nmutation_rate = 0.0\nstagnation_days = 8\nmemory_retention_days = 1\n\
             [contact]\nto = \"{TO}\"\n\
             [smtp]\nhost_env = \"ROOM_SMTP_HOST\"\nport_env = \"ROOM_SMTP_PORT\"\n\
             user_env = \"ROOM_SMTP_USER\"\npass_env = \"ROOM_SMTP_PASS\"\n"
        ),
        75.0 / SCALE,
        12.0 / SCALE,
        5.0 / SCALE,
    ))
}

/// What one `room run` process shares across its rooms.
struct Process {
    gate: BudgetGate,
    router: Arc<Router>,
    kill: Arc<KillSwitch>,
    mock: Arc<MockTransport>,
}

fn process(h: &Harness, cfg: &OuterConfig) -> Process {
    let kill = h.kill_switch();
    let mock: Arc<MockTransport> = Arc::new(h.mock("acceptance_v1"));
    let keys = Secrets::from_lookup(cfg, env);
    Process {
        gate: BudgetGate::new(h.shared_store(), GateCaps::of(cfg)),
        router: Arc::new(room_e2e::mock_router_embedded_keyed(
            cfg,
            mock.clone(),
            kill.clone(),
            0.02,
            &keys,
        )),
        kill,
        mock,
    }
}

/// Starts or continues every planned room, as `room run` does.
fn engines(p: &Process, cfg: &OuterConfig, plan: &[Plan]) -> Vec<Engine> {
    plan.iter()
        .map(|plan| match plan {
            Plan::Start { room, index } => Engine::start_with_gate(
                p.gate.clone(),
                cfg,
                p.router.clone(),
                Arc::new(NoSearch),
                p.kill.clone(),
                RoomSetup {
                    room_id: room.clone(),
                    rng_seed: room_rng_seed(BASE_SEED, *index),
                    seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
                    nudge: None,
                },
            )
            .unwrap(),
            Plan::Continue(room) => Engine::resume_with_gate(
                p.gate.clone(),
                cfg,
                p.router.clone(),
                Arc::new(NoSearch),
                p.kill.clone(),
                room.clone(),
                Resumer::Restart,
            )
            .unwrap(),
            Plan::Ended { room } => panic!("{room} ended"),
        })
        .collect()
}

/// A wait (budget or window) advances the fake clock an hour and yields,
/// as the service's real sleep does, so the other rooms go on meanwhile.
fn hour(
    h: &Harness,
) -> impl Fn(&RoomId, Wait) -> Pin<Box<dyn Future<Output = ()>>> + Clone + 'static {
    let clock = h.clock.clone();
    move |_, _| {
        clock.advance_millis(HOUR);
        Box::pin(tokio::task::yield_now())
    }
}

fn rooms() -> Vec<RoomId> {
    (1..=3).map(|i| RoomId::new(format!("room_{i}"))).collect()
}

fn room_events(h: &Harness, room: &RoomId) -> Vec<Event> {
    h.store
        .session_events(&SessionId::new(room.as_str()))
        .unwrap()
}

fn completed(ends: &[RoomEnd]) {
    for e in ends {
        assert_eq!(
            e.outcome.as_ref().map_err(ToString::to_string),
            Ok(&DayOutcome::Completed),
            "{}",
            e.room_id
        );
    }
    assert_eq!(
        verdict(ends.iter().map(RoomEnd::stop)),
        Some(Stop::Completed)
    );
}

/// `table\trow` for every row of a store dump.
fn rows(dump: &str) -> BTreeSet<String> {
    let mut table = String::new();
    let mut out = BTreeSet::new();
    for line in dump.lines() {
        match line.strip_prefix("# ") {
            Some(t) => table = t.to_owned(),
            None => {
                out.insert(format!("{table}\t{line}"));
            }
        }
    }
    out
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

fn ms(ts: &Timestamp) -> i64 {
    ts.unix_millis()
}

#[tokio::test]
async fn acceptance_v1() {
    let h = Harness::new("acceptance_v1");
    let cfg = cfg();
    assert_eq!(cfg.knobs.world.room_cap, 3, "the v1 default");
    assert!(
        !serde_json::to_string(&cfg.snapshot()).unwrap().contains(TO),
        "[contact] is never in the snapshot"
    );
    let smtp = SmtpSettings::from_lookup(cfg.smtp.as_ref().unwrap(), env).unwrap();
    let start = Timestamp::parse_rfc3339(room_e2e::START).unwrap();
    let monday = Timestamp::parse_rfc3339(MONDAY).unwrap();
    assert_ne!(sarajevo_week(start), sarajevo_week(monday));

    // ---- First `room run`: days 1–3 of three new rooms (Thursday). ----
    let p = process(&h, &cfg);
    let plan = plan_rooms(&h.store, cfg.knobs.world.room_cap, &[]).unwrap();
    assert_eq!(plan.len(), 3);
    assert!(plan.iter().all(|p| matches!(p, Plan::Start { .. })));
    let ends = run_rooms(engines(&p, &cfg, &plan), Some(3), hour(&h)).await;
    completed(&ends);
    drop(ends);
    // The sentinel keys reached the provider (so "never recorded" below
    // is a real check).
    let auth = p.mock.last_request().unwrap().headers;
    assert!(
        auth.values()
            .any(|v| v.contains(CHAT_KEY) || v.contains(EMBED_KEY)),
        "{auth:?}"
    );
    drop(p);
    let first_rows = rows(&h.store.dump().unwrap());

    // The operator approves room_2's letter only (`room approve`).
    let letters: Vec<(RoomId, ActionId)> = rooms()
        .into_iter()
        .flat_map(|room| {
            room_events(&h, &room)
                .into_iter()
                .filter_map(|e| match e.body {
                    EventKind::ActionRequested(a) => Some((room.clone(), a.action_id)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(letters.len(), 3, "one letter per room: {letters:?}");
    let approved = letters[1].1.clone();
    room_engine::actions::approve(&mut h.open_store(), &approved, Some("send it".into())).unwrap();

    // ---- The week turns. ----
    let now = ms(&h.clock.now());
    assert!(now < ms(&monday), "days 1–3 ran past Monday");
    h.clock.advance_millis(ms(&monday) - now);

    // ---- Second `room run`: days 4–7, the outbox beside the rooms. ----
    let p = process(&h, &cfg);
    let plan = plan_rooms(&h.store, cfg.knobs.world.room_cap, &[]).unwrap();
    assert_eq!(
        plan,
        rooms().into_iter().map(Plan::Continue).collect::<Vec<_>>()
    );
    let mailer = Arc::new(FakeMailer::new());
    let outbox = Outbox::new(TO, mailer.clone(), p.kill.clone()).scrubbing(smtp.secrets());
    let store: SharedStore = h.shared_store();
    let ends = room_engine::outbox::beside(
        run_rooms(engines(&p, &cfg, &plan), Some(4), hour(&h)),
        &outbox,
        &store,
        std::future::pending::<()>,
        |polled| assert!(polled.is_ok(), "{polled:?}"),
    )
    .await;
    completed(&ends);
    drop((ends, p, outbox, store));

    let all = h.store.events(None).unwrap();
    assert!(all.windows(2).all(|w| w[0].seq < w[1].seq));

    // ---- Every feature ran. ----
    for room in rooms() {
        let ev = room_events(&h, &room);
        let n = |kind: &str| ev.iter().filter(|e| e.body.name() == kind).count();
        assert_eq!(n("day.ended"), 7, "{room}");
        assert!(n("commons.noted") >= 2, "{room}: commons");
        assert!(n("memory.embedded") > 0, "{room}: memory vectors");
        assert!(n("commons.embedded") > 0, "{room}: note vectors");
        assert!(
            ev.iter()
                .any(|e| matches!(&e.body, EventKind::MemoryWritten(m)
                if m.respect.is_some() && m.warmth.is_some())),
            "{room}: respect and warmth"
        );
        assert_eq!(
            n("audit.started"),
            2,
            "{room}: one audit pass per real week"
        );
        assert_eq!(n("audit.failed"), 0, "{room}");
        assert_eq!(n("reflection.failed"), 0, "{room}");
        assert_eq!(n("persona.retired"), 0, "{room}");
    }
    let quarantined: Vec<&Event> = all
        .iter()
        .filter(|e| matches!(e.body, EventKind::MemoryQuarantined(_)))
        .collect();
    assert!(!quarantined.is_empty(), "a quarantine");
    for q in &quarantined {
        assert_eq!(
            sarajevo_week(q.ts),
            sarajevo_week(monday),
            "quarantined in the second week"
        );
    }
    assert!(all.iter().any(|e| matches!(&e.body,
        EventKind::MemoryAudited(a) if a.verdict == AuditVerdict::Faithful)));
    // A quarantined note is never recalled again, and its author is told
    // in its next reflection (D37).
    for q in &quarantined {
        let EventKind::MemoryQuarantined(m) = &q.body else {
            unreachable!()
        };
        let id = m.memory_id.as_str();
        let author = all
            .iter()
            .find_map(|e| match &e.body {
                EventKind::MemoryWritten(w) if w.memory_id.as_str() == id => {
                    Some(e.actor.id.clone())
                }
                _ => None,
            })
            .unwrap();
        let later = || {
            all.iter()
                .filter(|e| e.seq > q.seq && e.session_id == q.session_id)
        };
        assert!(
            !later().any(|e| matches!(&e.body, EventKind::MemoryAccessed(a)
                if a.memory_id.as_str() == id)),
            "{id} recalled after its quarantine"
        );
        assert!(
            later().any(|e| matches!(&e.body, EventKind::ModelRequest(r)
                if e.actor.id == author && r.body.to_string().contains(id))),
            "the author of {id} was never told"
        );
    }

    // Exactly the approved letter was mailed, once, to [contact] to.
    let sent = mailer.sent();
    assert_eq!(sent.len(), 1, "one email");
    assert_eq!(sent[0].to, TO);
    assert!(sent[0].body.contains(approved.as_str()));
    let send_kinds: Vec<(&str, String)> = all
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ActionSendStarted(s) => Some(("started", s.action_id.to_string())),
            EventKind::ActionSent(s) => Some(("sent", s.action_id.to_string())),
            EventKind::ActionSendFailed(s) => Some(("failed", s.action_id.to_string())),
            _ => None,
        })
        .collect();
    assert_eq!(
        send_kinds,
        [
            ("started", approved.to_string()),
            ("sent", approved.to_string())
        ]
    );

    // ---- Spend: never over any cap at any point of the log. ----
    walk_spend(&all, &GateCaps::of(&cfg));

    // ---- Replay: each room's events.jsonl alone, and all together. ----
    let bundles = h.dir.path().join("bundles");
    let mut per_room = vec![];
    for room in rooms() {
        let dir = bundles.join(room.as_str());
        room_engine::export::write_bundle(&h.store, &room, &dir).unwrap();
        let bytes = std::fs::read(dir.join("events.jsonl")).unwrap();
        let events = read_jsonl(&bytes).unwrap();
        assert_eq!(bytes, write_jsonl(&room_events(&h, &room)).unwrap());
        assert!(
            events
                .iter()
                .all(|e| e.session_id == Some(SessionId::new(room.as_str())))
        );
        per_room.push(events);
    }
    let joined: usize = per_room.iter().map(Vec::len).sum();
    assert_eq!(joined, all.len(), "every event belongs to one room");
    h.assert_rooms_replay_apart(&per_room);
    h.assert_replay_equal();
    let full = h.dir.path().join("all");
    room_engine::export::write_all(&h.store, &full).unwrap();

    // ---- No row was ever updated. ----
    let last = h.store.dump().unwrap();
    let last_rows = rows(&last);
    let lost: Vec<&String> = first_rows.difference(&last_rows).collect();
    assert!(lost.is_empty(), "rows changed or removed: {lost:?}");
    append_only_held(&h);
    assert_eq!(
        h.store.dump().unwrap(),
        last,
        "a rejected write changed a row"
    );

    // ---- No secret in any output. ----
    let mut outputs: Vec<(String, String)> = vec![
        ("room.db dump".into(), last),
        (
            "events".into(),
            String::from_utf8(write_jsonl(&all).unwrap()).unwrap(),
        ),
    ];
    // Bundles, `export --all`, and the daily reports the engines wrote.
    let reports = h.dir.path().join("exports");
    let report_files: Vec<PathBuf> = files_under(&reports);
    assert_eq!(
        report_files.len(),
        21,
        "7 reports per room: {report_files:?}"
    );
    for f in files_under(&bundles)
        .into_iter()
        .chain(files_under(&full))
        .chain(report_files)
    {
        outputs.push((
            f.display().to_string(),
            String::from_utf8(std::fs::read(&f).unwrap()).unwrap(),
        ));
    }
    outputs.extend(web_pages(&h).await);
    for (name, text) in &outputs {
        for s in secrets() {
            assert!(!text.contains(s), "{name} holds {s}");
        }
    }
    // The mail itself carries no key or SMTP login either.
    for s in [CHAT_KEY, EMBED_KEY, SEARCH_KEY, SMTP_PASS, SMTP_USER] {
        assert!(!sent[0].body.contains(s) && !sent[0].subject.contains(s));
    }

    h.assert_db_artifact();
}

/// GET every page of the web view, every room, persona and report day.
async fn web_pages(h: &Harness) -> Vec<(String, String)> {
    let app = room_web::router(
        room_web::Web::open(&h.dir.path().join("room.db"), Duration::from_millis(10)).unwrap(),
    );
    let mut paths = BTreeSet::new();
    for route in room_web::routes() {
        if !route.path.contains("{room}") {
            paths.insert(route.path.to_owned());
            continue;
        }
        for room in rooms() {
            let personas: Vec<String> = {
                let mut stmt = h
                    .store
                    .conn()
                    .prepare("SELECT DISTINCT persona_id FROM personas WHERE session_id = ?1")
                    .unwrap();
                stmt.query_map([room.as_str()], |r| r.get(0))
                    .unwrap()
                    .map(Result::unwrap)
                    .collect()
            };
            assert!(!personas.is_empty());
            for persona in &personas {
                for day in 1..=7 {
                    paths.insert(
                        route
                            .path
                            .replace("{room}", room.as_str())
                            .replace("{persona}", persona)
                            .replace("{day}", &day.to_string()),
                    );
                }
            }
        }
    }
    let mut out = vec![];
    for path in paths {
        assert!(!path.contains('{'), "{path}");
        let res = app
            .clone()
            .oneshot(Request::get(&path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "GET {path}");
        let event_stream = res
            .headers()
            .get("content-type")
            .is_some_and(|v| v.to_str().unwrap().starts_with("text/event-stream"));
        if event_stream {
            continue; // a live stream never ends; its frames are turn HTML the pages show
        }
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 24)
            .await
            .unwrap();
        out.push((
            format!("GET {path}"),
            String::from_utf8(bytes.to_vec()).unwrap(),
        ));
    }
    assert!(out.len() > 40, "{} pages", out.len());
    out
}

/// Every table has its append-only triggers, and every table with rows
/// refuses `UPDATE` and `DELETE`.
fn append_only_held(h: &Harness) {
    let conn = h.store.conn();
    let names = |sql: &str| -> BTreeSet<String> {
        let mut stmt = conn.prepare(sql).unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let tables =
        names("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'");
    let triggers = names("SELECT name FROM sqlite_master WHERE type = 'trigger'");
    let mut refused = 0;
    for t in &tables {
        for suffix in ["no_update", "no_delete"] {
            assert!(
                triggers.contains(&format!("{t}_{suffix}")),
                "{t} lacks {suffix}"
            );
        }
        let count: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM \"{t}\""), [], |r| r.get(0))
            .unwrap();
        if count == 0 {
            continue;
        }
        let first: String = conn
            .query_row(
                &format!("SELECT name FROM pragma_table_info('{t}') ORDER BY cid LIMIT 1"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        for sql in [
            format!("UPDATE \"{t}\" SET \"{first}\" = \"{first}\""),
            format!("DELETE FROM \"{t}\""),
        ] {
            assert!(conn.execute(&sql, []).is_err(), "{sql} was accepted");
        }
        refused += 1;
    }
    assert!(refused >= 20, "only {refused} tables had rows");
}

/// One reservation, as the gate counts it while open.
struct Open {
    ts: i64,
    room: String,
    usd: f64,
}

/// Walks the log in `seq` order, keeping what the gate sums: every
/// envelope cost and every open reservation. At every event the rolling
/// spend is within every cap; every grant fit before it was granted; every
/// clamp did not; every reservation is settled exactly once. The soft cap
/// binds at least once, as a wait, while another room goes on.
fn walk_spend(all: &[Event], caps: &GateCaps) {
    const EPS: f64 = 1e-9;
    let mut costs: Vec<(i64, String, f64)> = vec![];
    let mut open: BTreeMap<String, Open> = BTreeMap::new();
    let mut settled: BTreeSet<String> = BTreeSet::new();
    let spend = |costs: &[(i64, String, f64)],
                 open: &BTreeMap<String, Open>,
                 now: i64,
                 window: i64,
                 room: Option<&str>| {
        let since = now - window;
        let fits = |ts: i64, r: &str| ts > since && room.is_none_or(|x| x == r);
        costs
            .iter()
            .filter(|(ts, r, _)| fits(*ts, r))
            .map(|c| c.2)
            .sum::<f64>()
            + open
                .values()
                .filter(|o| fits(o.ts, &o.room))
                .map(|o| o.usd)
                .sum::<f64>()
    };
    let mut soft_clamps = vec![];
    for e in all {
        let now = ms(&e.ts);
        let room = e.session_id.as_ref().map(|s| s.as_str().to_owned());
        match &e.body {
            EventKind::BudgetReserved(r) => {
                let est = r.usd.get();
                let room = r.room.as_str();
                for (scope, limit, window, of) in [
                    ("week", caps.weekly_usd_cap, WEEK_MS, None),
                    ("day", caps.usd_per_day, DAY_MS, None),
                    ("room_day", caps.usd_per_room_day, DAY_MS, Some(room)),
                    ("day_soft", caps.room_soft_usd_per_day, DAY_MS, Some(room)),
                ] {
                    let before = spend(&costs, &open, now, window, of);
                    assert!(
                        before + est <= limit + EPS,
                        "seq {}: {} granted over {scope}: {before} + {est} > {limit}",
                        e.seq,
                        r.reservation_id
                    );
                }
                open.insert(
                    r.reservation_id.clone(),
                    Open {
                        ts: now,
                        room: room.to_owned(),
                        usd: est,
                    },
                );
            }
            EventKind::BudgetSettled(s) => {
                assert!(
                    open.remove(&s.reservation_id).is_some(),
                    "seq {}: {} settled while not open",
                    e.seq,
                    s.reservation_id
                );
                assert!(settled.insert(s.reservation_id.clone()));
            }
            EventKind::BudgetClamped(c) => {
                assert!(
                    c.attempted.get() > c.limit.get(),
                    "seq {}: clamp that fit",
                    e.seq
                );
                if c.scope == BudgetScope::DaySoft {
                    soft_clamps.push((e.seq, room.clone().unwrap()));
                }
            }
            _ => {}
        }
        if let Some(cost) = &e.cost {
            costs.push((now, room.clone().unwrap_or_default(), cost.usd.get()));
        }
        // At this point of the log, every window is within its cap.
        let total_week = spend(&costs, &open, now, WEEK_MS, None);
        let total_day = spend(&costs, &open, now, DAY_MS, None);
        assert!(
            total_week <= caps.weekly_usd_cap + EPS,
            "seq {}: week {total_week}",
            e.seq
        );
        assert!(
            total_day <= caps.usd_per_day + EPS,
            "seq {}: day {total_day}",
            e.seq
        );
        for r in ["room_1", "room_2", "room_3"] {
            let d = spend(&costs, &open, now, DAY_MS, Some(r));
            assert!(
                d <= caps.usd_per_room_day + EPS,
                "seq {}: {r} day {d}",
                e.seq
            );
            assert!(
                d <= caps.room_soft_usd_per_day + EPS,
                "seq {}: {r} soft {d}",
                e.seq
            );
        }
    }
    assert!(
        open.is_empty(),
        "reservations never settled: {:?}",
        open.keys()
    );
    assert!(!settled.is_empty());

    // Soft-cap behaviour: it binds, the room waits it out (a pause and a
    // release, never a park), and another room spends during the wait.
    assert!(!soft_clamps.is_empty(), "the soft cap never bound");
    for (seq, room) in &soft_clamps {
        let in_room = |e: &&Event| e.session_id.as_ref().is_some_and(|s| s.as_str() == room);
        let after: Vec<&Event> = all
            .iter()
            .filter(|e| e.seq > *seq)
            .filter(in_room)
            .collect();
        let paused = after
            .iter()
            .find(|e| matches!(&e.body, EventKind::RoomPaused(_)))
            .unwrap_or_else(|| panic!("{room}: no pause after the soft clamp at {seq}"));
        let EventKind::RoomPaused(p) = &paused.body else {
            unreachable!()
        };
        assert!(
            p.reason.starts_with("budget wall: day_soft"),
            "{}",
            p.reason
        );
        let resumed = after
            .iter()
            .find(|e| {
                matches!(&e.body, EventKind::RoomResumed(r)
                if r.reason.starts_with("budget pause released"))
            })
            .unwrap_or_else(|| panic!("{room}: the soft pause was never released"));
        assert!(
            all.iter().any(|e| e.seq > paused.seq
                && e.seq < resumed.seq
                && e.cost.is_some()
                && e.session_id.as_ref().is_some_and(|s| s.as_str() != room)),
            "{room}: no other room spent while it waited"
        );
    }
}
