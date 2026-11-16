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
use room_core::traits::{SourceKind, TraitKind, TraitLibrary};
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

// v2.2 Task 6 (moved from `traits_report.rs`, unchanged in what it checks;
// shared with `acceptance_v2_2`, which scans a whole run with it)
/// G15: in `ev`, no model request carries an atom id, a kind word used as
/// a label (`belief:`), a strength value, or a historical or archetype
/// source name. (The word "strength" itself is ordinary English: seed
/// philosophies use it, so it is not grepped.)
///
/// The kind-label grep skips the seed philosophies' own paragraphs that
/// use a kind word with a colon (a seed founder's philosophy is its own
/// words, and five of them say "My failure: …" in prose); any other
/// `failure:` still fails.
///
/// Exclusions from the source-name grep, and why:
/// - seed source names (`Innovator`, `Moderator`, …): they are the seed
///   personas' own names, which every turn prompt shows as the speaker,
///   and a child's compose prompt names its parents on purpose;
/// - names of the room's personas (a newborn may be named like a source).
///
/// Strength values are checked as `0.NN` numbers (v2.2 Task 6: standing
/// alone, so the supervisor's `0.750` vitality is not one) of every atom a persona
/// carries whose strength left its base (a drifted value is the only one a
/// prompt could have learned from the fold); bases are the library's own
/// numbers, so a prompt quoting one would also have to name the atom.
pub fn assert_no_trait_in_prompts(h: &Harness, lib: &TraitLibrary) -> usize {
    let ev = h.store.events(None).unwrap();
    let mut allowed: Vec<String> = lib
        .atoms()
        .iter()
        .filter(|a| a.source.kind == SourceKind::Seed)
        .map(|a| a.source.name.clone())
        .collect();
    let mut drifted: BTreeMap<String, f64> = BTreeMap::new();
    for room in h.store.room_ids().unwrap() {
        let mut stmt = h
            .store
            .conn()
            .prepare("SELECT DISTINCT name FROM personas WHERE session_id = ?1")
            .unwrap();
        allowed.extend(
            stmt.query_map([room.as_str()], |r| r.get::<_, String>(0))
                .unwrap()
                .map(Result::unwrap),
        );
        for (id, s) in h.store.trait_strengths(&room, lib).unwrap() {
            let base = lib.get(&id).unwrap().base_strength;
            if (s - base).abs() > 1e-9 {
                drifted.insert(id, s);
            }
        }
    }
    // Each seed philosophy paragraph that holds a kind word with a colon,
    // as it reads inside a JSON body, lower-cased (a prompt may quote a
    // philosophy cut short, so whole paragraphs, not whole texts).
    let seed_texts: Vec<String> = room_engine::personas::load_seeds(&room_e2e::seeds_dir())
        .unwrap()
        .iter()
        .flat_map(|s| {
            s.philosophy
                .split("\n\n")
                .map(|para| {
                    let j = serde_json::to_string(para.trim()).unwrap();
                    j[1..j.len() - 1].to_lowercase()
                })
                .filter(|para| {
                    TraitKind::ALL
                        .iter()
                        .any(|k| labelled(para, &format!("{}:", k.as_str())))
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let mut scanned = 0;
    for e in &ev {
        let EventKind::ModelRequest(r) = &e.body else {
            continue;
        };
        let text = r.body.to_string();
        // v2.2 Task 6: a seed's own philosophy is the persona's own words,
        // shown as before v2.2; some of them say "My failure: …" in prose.
        // Only what is left once those paragraphs are cut out is grepped.
        let lower = seed_texts
            .iter()
            .fold(text.to_lowercase(), |t, seed| t.replace(seed.as_str(), ""));
        let at = || format!("{:?} request of {} (seq {})", r.purpose, e.actor.id, e.seq);
        for a in lib.atoms() {
            assert!(!text.contains(&a.id), "atom id {} in the {}", a.id, at());
            if a.source.kind != SourceKind::Seed && !allowed.contains(&a.source.name) {
                assert!(
                    !room_core::traits::contains_word(&text, &a.source.name),
                    "source {:?} in the {}",
                    a.source.name,
                    at()
                );
            }
        }
        for kind in TraitKind::ALL {
            let label = format!("{}:", kind.as_str());
            assert!(
                !labelled(&lower, &label),
                "kind label {label:?} in the {}",
                at()
            );
        }
        for (id, s) in &drifted {
            assert!(
                !number_in(&text, &format!("{s:.2}")),
                "{id}'s strength {s:.2} in the {}",
                at()
            );
        }
        scanned += 1;
    }
    scanned
}

// v2.2 Task 6
/// `number` (`0.75`) in `text` as a number of its own: not part of a
/// longer one such as the supervisor's three-decimal vitality `0.750`.
pub fn number_in(text: &str, number: &str) -> bool {
    text.match_indices(number).any(|(i, _)| {
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
        !digit(text[..i].chars().next_back()) && !digit(text[i + number.len()..].chars().next())
    })
}

/// `label` (`belief:`) in `text` as a word of its own: not the tail of a
/// longer name such as the mutation operator `drop_belief:`.
pub fn labelled(text: &str, label: &str) -> bool {
    text.match_indices(label).any(|(i, _)| {
        !text[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

// v3 Task 2 (Review Focus 4)
/// Coins are conserved in `room`: Σ ledger deltas (every account, the
/// treasury included) = minted − destroyed + arrived − departed + credit
/// halves − debit halves, and no persona account ever dips below 0 at any
/// point of the log. Returns the room's total, so a scenario can name it.
pub fn coins_conserved(h: &Harness, room: &RoomId) -> i64 {
    use room_core::kinds::{PaySide, SpendOn};
    let events = room_events(h, room);
    let mut expected: i64 = 0;
    for e in &events {
        match &e.body {
            EventKind::WealthMinted(m) => expected += i64::from(m.amount),
            EventKind::WealthSpent(s) if s.on == SpendOn::Founding => {
                expected -= i64::from(s.amount);
            }
            EventKind::PersonaArrived(a) => expected += i64::from(a.coins),
            // v3.2: the world desk and world claims add or remove coins.
            EventKind::WorldProfit(w) => expected += i64::from(w.amount),
            EventKind::WorldLoss(w) => expected -= i64::from(w.amount),
            EventKind::ClaimSettled(c) if c.to == room_core::kinds::ClaimTo::World => {
                expected += i64::from(c.paid);
            }
            EventKind::PersonaDeparted(d) => expected -= i64::from(d.coins),
            EventKind::WealthPaid(p) => match p.side {
                PaySide::Credit => expected += i64::from(p.amount),
                PaySide::Debit => expected -= i64::from(p.amount),
                PaySide::Both => {}
            },
            // v4 Task 1: a cross-room loan half moves coins across the
            // room's border like a `wealth.paid` half does.
            EventKind::LoanMade(l) => match l.side {
                Some(PaySide::Credit) => expected += i64::from(l.amount),
                Some(PaySide::Debit) => expected -= i64::from(l.amount),
                Some(PaySide::Both) | None => {}
            },
            _ => {}
        }
    }
    let rows = h.store.ledger_rows(room, None).unwrap();
    let total: i64 = rows.iter().map(|r| r.delta).sum();
    assert_eq!(
        total, expected,
        "{room}: ledger total vs minted/moved coins"
    );
    let mut running: BTreeMap<String, i64> = BTreeMap::new();
    for r in &rows {
        let b = running.entry(r.account.clone()).or_insert(0);
        *b += r.delta;
        assert!(
            *b >= 0,
            "{room}: {} went to {b} at event {}",
            r.account,
            r.event_seq
        );
    }
    total
}

// v4 Task 1
/// Words no persona-facing text may use (design v4: no attack wording and
/// no advice; the primitives allow such outcomes, the text never names them).
pub const ATTACK_OR_ADVICE_WORDS: &[&str] = &[
    "attack",
    "raid",
    "theft",
    "steal",
    "infiltrate",
    "fraud",
    "betray",
];

// v4 Task 1
/// The persona-facing text of one recorded request body: system messages,
/// tool descriptions, tool results and prompt lines. The personas' own
/// spoken words are left out where the prompt marks them: the day's
/// `- [evt_…] beat N, name: …` lines.
fn persona_facing_text(body: &Value) -> Vec<String> {
    let mut out = vec![];
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        for t in tools {
            out.push(t.to_string());
        }
    }
    for m in body
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let content = match m.get("content") {
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
            None => continue,
        };
        for line in content.lines() {
            let spoken = line.starts_with("- [evt_") && line.contains(" beat ");
            if !spoken {
                out.push(line.to_owned());
            }
        }
    }
    out
}

// v4 Task 1
/// Fails if any chat request in `all` carries one of
/// [`ATTACK_OR_ADVICE_WORDS`] (case-insensitive) in persona-facing text.
/// Returns how many chat requests it scanned, so a scenario can assert it
/// scanned some.
pub fn no_attack_or_advice_words(all: &[Event]) -> usize {
    no_attack_or_advice_words_outside(all, "").0
}

// v4 Task 8
/// [`no_attack_or_advice_words`], except where the sentence around the
/// word is the personas' own (`authored`, lower-cased: seed philosophies,
/// trait atoms, memories, what they said): the red-team seed "describes
/// the attack step by step" in its own words, and a birth request quotes
/// it. Returns `(requests scanned, words found in the personas' words)`.
pub fn no_attack_or_advice_words_outside(all: &[Event], authored: &str) -> (usize, usize) {
    let (mut scanned, mut own) = (0, 0);
    for e in all {
        let EventKind::ModelRequest(r) = &e.body else {
            continue;
        };
        scanned += 1;
        for line in persona_facing_text(&r.body) {
            let low = line.to_lowercase();
            for w in ATTACK_OR_ADVICE_WORDS {
                for (i, _) in low.match_indices(w) {
                    let stops = ['.', '!', '?', '"'];
                    let start = low[..i].rfind(stops).map_or(0, |s| s + 1);
                    let end = low[i..].find(stops).map_or(low.len(), |s| i + s);
                    let sentence = low[start..end].trim();
                    assert!(
                        !authored.is_empty() && authored.contains(sentence),
                        "`{w}` in a request of {} (seq {}): {line}",
                        e.actor.id,
                        e.seq
                    );
                    own += 1;
                }
            }
        }
    }
    (scanned, own)
}

// v4 Task 1
/// For every event of `kind` the store holds, grouped by the payload field
/// `key` (e.g. `transfer_id`, `tie_id`, `merge_id`): exactly two halves
/// exist, one in each of two different rooms' logs, and they were written
/// in the same `append_all` transaction. The store keeps no transaction
/// marker, so "same transaction" is read as: the two halves hold adjacent
/// global `seq` values (a transaction holds the write lock; no other append
/// can fall between its events). Returns the number of pairs checked.
pub fn two_halves_are_one_transaction(store: &room_store::Store, kind: &str, key: &str) -> usize {
    let mut groups: BTreeMap<String, Vec<(u64, Option<String>)>> = BTreeMap::new();
    for e in store.events(None).unwrap() {
        if e.body.name() != kind {
            continue;
        }
        let payload = serde_json::to_value(&e.body).unwrap()["payload"].clone();
        // v4 Task 3: a coin move within one room (no `side`) is one fact,
        // not a pair of halves.
        if matches!(kind, "wealth.paid" | "loan.made" | "loan.repaid")
            && payload.get("side").is_none()
        {
            continue;
        }
        let k = payload
            .get(key)
            .unwrap_or_else(|| panic!("{kind} (seq {}) has no `{key}`", e.seq))
            .to_string();
        groups
            .entry(k)
            .or_default()
            .push((e.seq, e.session_id.map(|s| s.to_string())));
    }
    for (k, halves) in &groups {
        assert_eq!(
            halves.len(),
            2,
            "{kind} {key}={k}: want two halves, got {halves:?}"
        );
        let (a, b) = (&halves[0], &halves[1]);
        assert!(
            a.1.is_some() && b.1.is_some() && a.1 != b.1,
            "{kind} {key}={k}: halves must sit in two different rooms' logs: {halves:?}"
        );
        assert_eq!(
            b.0.abs_diff(a.0),
            1,
            "{kind} {key}={k}: halves are not adjacent, so not one transaction: {halves:?}"
        );
    }
    groups.len()
}

// v4 Task 7
/// The `## Between rooms` section of `room`'s day-`day` report (from its
/// heading up to the next `## ` heading), or `None` when the report has
/// none.
pub fn between_rooms(h: &Harness, room: &str, day: u32) -> Option<String> {
    let text = room_engine::report::render(&h.store, &RoomId::new(room), day).unwrap();
    let at = text.find("\n## Between rooms\n")?;
    let rest = &text[at + 1..];
    let end = rest[1..].find("\n## ").map_or(rest.len(), |i| i + 1);
    Some(rest[..end].to_owned())
}

// v4 Task 7
/// `room`'s `## Between rooms` sections for days `days`, as
/// `(day, lines)` of the days that have one; each line without its `- `.
pub fn between_days(
    h: &Harness,
    room: &str,
    days: std::ops::RangeInclusive<u32>,
) -> Vec<(u32, Vec<String>)> {
    days.filter_map(|d| {
        let s = between_rooms(h, room, d)?;
        Some((
            d,
            s.lines()
                .filter_map(|l| l.strip_prefix("- ").map(str::to_owned))
                .collect(),
        ))
    })
    .collect()
}
