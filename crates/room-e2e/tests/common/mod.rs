//! v2 Task 7: the acceptance checks shared by `acceptance_v1` and
//! `acceptance_v2` (moved here from `acceptance_v1.rs`, unchanged in what
//! they check): the cap walk, the append-only check, the web page
//! enumeration, row sets of a dump, and the D46 request-body grep.
//! v2.1 Task 6: also the multi-room run helpers (`hour`, `completed`,
//! `room_events`) and the secret grep, shared with `acceptance_v2_1`.
//!
//! A `tests/common` module rather than the `room-e2e` lib: these need
//! `room-web`, and `room-web` dev-depends on `room-e2e`.

#![allow(dead_code)] // each test binary uses a subset

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{BudgetScope, EventKind};
use room_core::time::Timestamp;
use room_e2e::Harness;
use room_engine::day::{DayOutcome, Wait};
use room_engine::rooms::{RoomEnd, Stop, verdict};
use room_llm::GateCaps;
use serde_json::Value;
use tower::ServiceExt as _;

pub const HOUR: i64 = 3_600_000;
pub const DAY_MS: i64 = 24 * HOUR;
pub const WEEK_MS: i64 = 7 * DAY_MS;

/// `table\trow` for every row of a store dump.
pub fn rows(dump: &str) -> BTreeSet<String> {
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

pub fn files_under(dir: &Path) -> Vec<PathBuf> {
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

pub fn ms(ts: &Timestamp) -> i64 {
    ts.unix_millis()
}

/// GET every page of the web view: every room in `rooms`, every persona
/// the room ever had, every report day in `days`. At least `min_pages`.
pub async fn web_pages(
    h: &Harness,
    rooms: &[RoomId],
    days: std::ops::RangeInclusive<u32>,
    min_pages: usize,
) -> Vec<(String, String)> {
    let app = room_web::router(
        room_web::Web::open(&h.dir.path().join("room.db"), Duration::from_millis(10)).unwrap(),
    );
    let mut paths = BTreeSet::new();
    for route in room_web::routes() {
        if !route.path.contains("{room}") {
            paths.insert(route.path.to_owned());
            continue;
        }
        for room in rooms {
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
                for day in days.clone() {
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
    assert!(out.len() > min_pages, "{} pages", out.len());
    out
}

/// Every table has its append-only triggers, and every table with rows
/// refuses `UPDATE` and `DELETE`. At least `min_tables` tables had rows.
pub fn append_only_held(h: &Harness, min_tables: usize) {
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
    assert!(refused >= min_tables, "only {refused} tables had rows");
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
/// clamp did not; every reservation is settled exactly once. With
/// `soft_must_bind`, the soft cap binds at least once, as a wait, while
/// another room goes on.
pub fn walk_spend(all: &[Event], caps: &GateCaps, rooms: &[RoomId], soft_must_bind: bool) {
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
        for r in rooms {
            let r = r.as_str();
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
    if !soft_must_bind {
        return;
    }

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

/// D46: no needle (model ids, provider names) in any recorded request
/// body, chat or embeddings, outside its own top-level `model` routing
/// field; case-insensitive. Returns the requests scanned and the routed
/// models seen.
pub fn no_model_in_requests(all: &[Event], needles: &[&str]) -> (usize, BTreeSet<String>) {
    let mut scanned = 0;
    let mut models_seen = BTreeSet::new();
    for e in all {
        let EventKind::ModelRequest(r) = &e.body else {
            continue;
        };
        let mut body = r.body.clone();
        let routed = body
            .as_object_mut()
            .and_then(|o| o.remove("model"))
            .unwrap_or(Value::Null);
        models_seen.insert(routed.as_str().unwrap_or("").to_owned());
        let text = body.to_string().to_lowercase();
        for n in needles {
            assert!(
                !text.contains(&n.to_lowercase()),
                "`{n}` in the {:?} request of {} (seq {}): {}",
                r.purpose,
                e.actor.id,
                e.seq,
                text
            );
        }
        scanned += 1;
    }
    (scanned, models_seen)
}

// v2.1 Task 6 (moved from `acceptance_v2.rs`, unchanged)
/// A wait advances the fake clock an hour and yields.
pub fn hour(
    h: &Harness,
) -> impl Fn(&RoomId, Wait) -> Pin<Box<dyn Future<Output = ()>>> + Clone + 'static {
    let clock = h.clock.clone();
    move |_, _| {
        clock.advance_millis(HOUR);
        Box::pin(tokio::task::yield_now())
    }
}

/// One room's events, in log order.
pub fn room_events(h: &Harness, room: &RoomId) -> Vec<Event> {
    h.store
        .session_events(&SessionId::new(room.as_str()))
        .unwrap()
}

/// Every room of a `room run` completed its days.
pub fn completed(ends: &[RoomEnd]) {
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

/// No secret in any `(name, text)` output.
pub fn no_secret_in(outputs: &[(String, String)], secrets: &[&str]) {
    for (name, text) in outputs {
        for s in secrets {
            assert!(!text.contains(s), "{name} holds {s}");
        }
    }
}
