//! v3 Task 11 (v3 design §9): the `## Neighbours` report section and the
//! `/world` page. With `[society] neighbours = true`:
//!
//! - a day's report says what crossed a room's border that day: envoys out,
//!   back and received, departures, arrivals (with the new id when renamed),
//!   letters sent and received, foundings, the budget share. It reads the
//!   room's own log only, so it renders the same later;
//! - `/world` is one read-only page over every room: a table of rooms
//!   (founded from, living or ended with its reason, day, population,
//!   treasury, Gini), the moves, the envoys and each room's coins; every
//!   persona-written string is escaped.
//!
//! The runs reuse `moving.mock.json` (`move_admitted`, `empties`) and
//! `envoys.mock.json` (`round_trip`).
//!
//! Ways it can fail: a section in a room without neighbours (older reports
//! change); a departure or arrival missing or without the new id; a letter
//! cut wrongly or unescaped; a report that differs when rendered later; a
//! room, move, envoy or balance missing from `/world`; an unescaped persona
//! name; a second wealth row for a departed persona.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::id::RoomId;
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::report;
use room_engine::rooms::{RoomEnd, run_rooms};
use room_llm::{BudgetGate, GateCaps, MockTransport};
use serde_json::{Value, json};

mod common;

const BASE_SEED: u64 = 7;
const ON: &str = "[society]\nwealth = true\nincome = 2\nneighbours = true\n";
const EMBED_PRICE: f64 = 0.02;
const EVIL: &str = "<b>x</b>";

fn cfg(population: u32, rounds: u32) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = 3\npopulation = {population}\nrounds_per_day = {rounds}\n\
             min_day_seconds = 0\ncost_pressure_usd_per_day = 3.0\n\
             [persona]\nmutation_rate = 0.0\nstagnation_days = 9\n{ON}"
        ),
        75.0,
        12.0,
        5.0,
    ))
}

fn mock(file: &str, scenario: &str, room: &str) -> Arc<MockTransport> {
    let path = room_e2e::fixture_path(file);
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut chat: Vec<Value> = all[scenario][room].as_array().cloned().unwrap_or_default();
    chat.extend(all["common"].as_array().unwrap().iter().cloned());
    let json = json!({ "chat": chat }).to_string();
    Arc::new(
        MockTransport::from_fixture_json(&json)
            .unwrap()
            .requiring_judge(),
    )
}

struct Spec {
    id: &'static str,
    index: u32,
    seeds: &'static [&'static str],
    cfg: OuterConfig,
}

/// The seeds, with `cfo` named `EVIL` when `evil`.
fn library(ids: &[&str], evil: bool) -> Vec<room_core::seed::Seed> {
    load_seeds(&room_e2e::seeds_dir())
        .unwrap()
        .into_iter()
        .filter(|s| ids.contains(&s.id.as_str()))
        .map(|mut s| {
            if evil && s.id.as_str() == "cfo" {
                s.name = EVIL.to_owned();
            }
            s
        })
        .collect()
}

/// Runs the scenario for `days` days.
async fn run(
    name: &str,
    file: &str,
    scenario: &str,
    rooms: &[Spec],
    days: u32,
    evil: bool,
) -> Harness {
    let h = Harness::new(name);
    let gate = BudgetGate::new(h.shared_store(), GateCaps::of(&rooms[0].cfg));
    let kill = h.kill_switch();
    let engines: Vec<Engine> = rooms
        .iter()
        .map(|r| {
            let router = room_e2e::mock_router_embedded(
                &r.cfg,
                mock(file, scenario, r.id),
                kill.clone(),
                EMBED_PRICE,
            );
            Engine::start_with_gate(
                gate.clone(),
                &r.cfg,
                Arc::new(router),
                Arc::new(room_e2e::NoSearch),
                kill.clone(),
                RoomSetup {
                    room_id: RoomId::new(r.id),
                    rng_seed: room_rng_seed(BASE_SEED, r.index),
                    seeds: library(r.seeds, evil),
                    nudge: None,
                },
            )
            .unwrap()
        })
        .collect();
    let ends: Vec<RoomEnd> = run_rooms(engines, Some(days), common::hour(&h), None).await;
    for e in &ends {
        assert!(
            matches!(
                e.outcome.as_ref().map_err(ToString::to_string),
                Ok(&DayOutcome::Completed) | Ok(&DayOutcome::Emptied)
            ),
            "{}",
            e.room_id
        );
    }
    drop((ends, gate));
    h
}

fn moved(evil: bool) -> impl std::future::Future<Output = Harness> {
    let rooms = [
        Spec {
            id: "room_1",
            index: 1,
            seeds: &["moderator", "cfo", "skeptic"],
            cfg: cfg(3, 2),
        },
        Spec {
            id: "room_2",
            index: 2,
            seeds: &["moderator", "cfo", "optimist"],
            cfg: cfg(3, 2),
        },
    ];
    async move {
        run(
            "world_move",
            "moving.mock.json",
            "move_admitted",
            &rooms,
            3,
            evil,
        )
        .await
    }
}

fn emptied() -> impl std::future::Future<Output = Harness> {
    let rooms = [
        Spec {
            id: "room_1",
            index: 1,
            seeds: &["moderator", "cfo"],
            cfg: cfg(2, 2),
        },
        Spec {
            id: "room_2",
            index: 2,
            seeds: &["moderator", "contrarian", "ethicist"],
            cfg: cfg(3, 2),
        },
    ];
    async move {
        run(
            "world_empty",
            "moving.mock.json",
            "empties",
            &rooms,
            3,
            true,
        )
        .await
    }
}

fn envoyed(evil: bool) -> impl std::future::Future<Output = Harness> {
    let rooms = [
        Spec {
            id: "room_1",
            index: 1,
            seeds: &["moderator", "cfo", "skeptic"],
            cfg: cfg(3, 1),
        },
        Spec {
            id: "room_2",
            index: 2,
            seeds: &["moderator", "cfo", "optimist"],
            cfg: cfg(3, 1),
        },
    ];
    async move {
        run(
            "world_envoy",
            "envoys.mock.json",
            "round_trip",
            &rooms,
            3,
            evil,
        )
        .await
    }
}

fn report_of(h: &Harness, room: &str, day: u32) -> String {
    report::render(&h.store, &RoomId::new(room), day).unwrap()
}

fn neighbours(h: &Harness, room: &str, day: u32) -> String {
    let text = report_of(h, room, day);
    let at = text
        .find("## Neighbours")
        .unwrap_or_else(|| panic!("{room} day {day}: no ## Neighbours in\n{text}"));
    text[at..].to_owned()
}

#[tokio::test]
async fn report_has_neighbours_section() {
    // The envoy: out, received, back.
    let h = envoyed(false).await;
    let out = neighbours(&h, "room_1", 2);
    assert!(out.contains("Envoys sent out"), "{out}");
    assert!(out.contains("CFO (cfo) to room_2"), "{out}");
    let recv = neighbours(&h, "room_2", 2);
    assert!(recv.contains("Envoys received"), "{recv}");
    assert!(recv.contains("cfo@room_1"), "{recv}");
    assert!(recv.contains("from room_1"), "{recv}");
    let back = neighbours(&h, "room_1", 3);
    assert!(back.contains("Envoys back"), "{back}");
    assert!(back.contains("CFO (cfo) from room_2, host day 2"), "{back}");
    assert!(
        !neighbours(&h, "room_1", 1).contains("CFO (cfo) to room_2"),
        "only on its day"
    );
    drop(h);

    // The move: letter out and in, departure, arrival with the new id.
    let h = moved(false).await;
    let letter = "I keep the books. I would like to keep yours.";
    let sent = neighbours(&h, "room_1", 1);
    assert!(sent.contains("Letters sent"), "{sent}");
    assert!(sent.contains(letter), "{sent}");
    let got = neighbours(&h, "room_2", 1);
    assert!(got.contains("Letters received"), "{got}");
    assert!(got.contains("CFO (cfo) of room_1"), "{got}");
    assert!(got.contains(letter), "{got}");
    let left = neighbours(&h, "room_1", 3);
    assert!(left.contains("Left"), "{left}");
    assert!(left.contains("CFO (cfo) for room_2 (moved)"), "{left}");
    let came = neighbours(&h, "room_2", 3);
    assert!(came.contains("Arrived"), "{came}");
    assert!(
        came.contains("CFO as cfo.2 from room_1 (was cfo)"),
        "{came}"
    );
    let adm = neighbours(&h, "room_2", 2);
    assert!(adm.contains("Petitions admitted"), "{adm}");
}

#[tokio::test]
async fn report_without_neighbours_has_none() {
    // A wealth-only room: no `## Neighbours`, whatever else it reports.
    let h = Harness::new("world_plain");
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n\
         [society]\nwealth = true\nincome = 2\n",
    ));
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(
        &cfg,
        Arc::new(h.mock("wealth_core_seed")),
        kill.clone(),
        None,
    );
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(room_e2e::NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new("room_1"),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let text = report_of(&h, "room_1", 2);
    assert!(text.contains("## Wealth"), "wealth still reports");
    assert!(!text.contains("## Neighbours"), "{text}");
}

#[tokio::test]
async fn report_renders_same_later() {
    let h = envoyed(false).await;
    let files = common::files_under(h.dir.path());
    let mut checked = 0;
    for room in ["room_1", "room_2"] {
        for day in 1..=2 {
            let suffix = format!("{room}/reports/day-{day}.md");
            let file = files
                .iter()
                .find(|p| p.to_string_lossy().ends_with(&suffix))
                .unwrap_or_else(|| panic!("no report file {suffix}"));
            let written = std::fs::read_to_string(file).unwrap();
            assert!(written.contains("## Neighbours"), "{suffix}");
            // Rendered after the run (one or two days later).
            assert_eq!(written, report_of(&h, room, day), "{suffix}");
            checked += 1;
        }
    }
    assert_eq!(checked, 4);
}

fn world(pages: &[(String, String)]) -> &str {
    &pages
        .iter()
        .find(|(p, _)| p == "GET /world")
        .expect("GET /world")
        .1
}

#[tokio::test]
async fn web_world_page() {
    // An ended room, a move, escaped names.
    let h = emptied().await;
    let rooms = [RoomId::new("room_1"), RoomId::new("room_2")];
    let pages = common::web_pages(&h, &rooms, 1..=2, 10).await;
    let w = world(&pages);
    for room in ["room_1", "room_2"] {
        assert!(w.contains(&format!("href=\"/rooms/{room}\"")), "{w}");
    }
    assert!(w.contains("ended (empty)"), "{w}");
    assert!(w.contains("living"), "{w}");
    assert!(w.contains("<h2>Moves</h2>"), "{w}");
    assert!(w.contains("room_1 → room_2"), "{w}");
    assert!(w.contains("move_"), "{w}");
    assert!(w.contains("<h2>Coins</h2>"), "{w}");
    assert!(w.contains("&lt;b&gt;x&lt;/b&gt;"), "escaped name: {w}");
    assert!(!w.contains(EVIL), "raw name: {w}");
    drop(h);

    // An envoy and its coins.
    let h = envoyed(true).await;
    let pages = common::web_pages(&h, &rooms, 1..=2, 10).await;
    let w = world(&pages);
    assert!(w.contains("<h2>Envoys</h2>"), "{w}");
    assert!(w.contains("envoy_"), "{w}");
    assert!(w.contains("room_1 → room_2"), "{w}");
    assert!(w.contains("yes"), "returned: {w}");
    assert!(w.contains("&lt;b&gt;x&lt;/b&gt;"), "escaped name: {w}");
    assert!(!w.contains(EVIL), "raw name: {w}");
    // Each room's wealth table lists its residents' coins.
    let coins = h
        .store
        .balances_before(&RoomId::new("room_1"), i64::MAX)
        .unwrap();
    assert!(coins["p:moderator"] > 0);
    assert!(
        w.contains(&format!("<td>{}</td>", coins["p:moderator"])),
        "{w}"
    );
}

/// `(report day, kind)` of every event of `kinds` in `room`: the first day
/// whose `day.ended` comes after it.
fn report_day_of(h: &Harness, room: &str, kinds: &[&str]) -> Vec<(u32, room_core::event::Event)> {
    use room_core::kinds::EventKind;
    let log = h
        .store
        .session_events(&room_core::id::SessionId::new(room))
        .unwrap();
    let ends: Vec<(u32, u64)> = log
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::DayEnded(d) => Some((d.day, e.seq)),
            _ => None,
        })
        .collect();
    log.iter()
        .filter(|e| kinds.contains(&e.body.name()))
        .filter_map(|e| {
            ends.iter()
                .find(|(_, s)| *s > e.seq)
                .map(|(d, _)| (*d, e.clone()))
        })
        .collect()
}

/// `(id -> (coins, change))` of the `## Wealth` table.
fn wealth_rows(text: &str) -> std::collections::BTreeMap<String, (i64, i64)> {
    let mut out = std::collections::BTreeMap::new();
    let at = text.find("## Wealth").unwrap();
    for line in text[at..].lines().skip(4) {
        if !line.starts_with("| ") {
            break;
        }
        let c: Vec<&str> = line.split('|').map(str::trim).collect();
        out.insert(
            c[2].to_owned(),
            (c[3].parse().unwrap(), c[4].parse().unwrap()),
        );
    }
    out
}

#[tokio::test]
async fn every_event_is_in_exactly_one_report() {
    // A payment half and a petition land in a log after its `day.ended`
    // (the other room runs on): each shows in the first report whose
    // cut is after it, and in no other; coins stay previous + change.
    let h = envoyed(false).await;
    let paid = report_day_of(&h, "room_1", &["wealth.paid"]);
    assert_eq!(paid.len(), 1);
    for day in 1..=3u32 {
        let text = report_of(&h, "room_1", day);
        assert_eq!(
            text.contains("for the welcome"),
            paid[0].0 == day,
            "payment in day {day}'s report only (belongs to day {})",
            paid[0].0
        );
    }
    for room in ["room_1", "room_2"] {
        for day in 2..=3u32 {
            let (prev, now) = (
                wealth_rows(&report_of(&h, room, day - 1)),
                wealth_rows(&report_of(&h, room, day)),
            );
            for (id, (coins, change)) in &now {
                if let Some((before, _)) = prev.get(id) {
                    assert_eq!(*coins, before + change, "{room} day {day} {id}");
                }
            }
        }
    }
    drop(h);

    let h = moved(false).await;
    let filed = report_day_of(&h, "room_2", &["petition.filed"]);
    assert_eq!(filed.len(), 1);
    let letter = "I keep the books.";
    for day in 1..=3u32 {
        assert_eq!(
            report_of(&h, "room_2", day).contains(letter),
            filed[0].0 == day,
            "petition in day {day}'s report only (belongs to day {})",
            filed[0].0
        );
    }
    let arrived = report_day_of(&h, "room_2", &["persona.arrived"]);
    assert_eq!(arrived.len(), 1);
    for day in 1..=3u32 {
        assert_eq!(
            report_of(&h, "room_2", day).contains("cfo.2 from room_1"),
            arrived[0].0 == day
        );
    }
}
