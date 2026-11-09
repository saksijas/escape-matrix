//! v3.2 Task 1 (Mustafa 2026-11-09): the daily income ends with five sim
//! days' notice.
//!
//! - `stipend_ends_after_notice`: a room seeded before v3.2 (its `economy`
//!   by `system/rules`, income 2) runs day 1; the next resume records once
//!   `income_ends = 7` (day 2 + 5), by `system/config` via `v3_2`; a second
//!   resume records nothing. Days 2-6 mint the income and their prompts
//!   carry the notice; day 7 mints none and has no notice.
//! - `voted_economy_kept`: an `economy` the room voted on is not touched;
//!   its income goes on.
//! - `new_room_has_no_income`: a room seeded under v3.2 mints no income.

#![allow(dead_code)]

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, Event};
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{Account, ClaimSettled, EventKind};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;

mod common;

const ROOM: &str = "room-stipend";

fn cfg() -> OuterConfig {
    room_e2e::with_seeds(room_e2e::with_traits(room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 1\n\
         [persona]\nmutation_rate = 0.0\nstagnation_days = 30\n[society]\nwealth = true\n",
    )))
}

fn start(h: &Harness, fixture: &str) -> Engine {
    let cfg = cfg();
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock(fixture)), kill.clone(), None);
    Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: room(),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

fn room() -> RoomId {
    RoomId::new(ROOM)
}

fn p(id: &str) -> PersonaId {
    PersonaId::new(id)
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn of<'a>(ev: &'a [Event], kind: &str) -> Vec<&'a Event> {
    ev.iter().filter(|e| e.body.name() == kind).collect()
}

fn coins(h: &Harness, who: &str) -> i64 {
    h.store.balance(&room(), &Account::Persona(p(who))).unwrap()
}

fn treasury(h: &Harness) -> i64 {
    h.store.balance(&room(), &Account::Treasury).unwrap()
}

fn settled(ev: &[Event]) -> Vec<ClaimSettled> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ClaimSettled(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

/// The user message of every turn request of `persona` on `day`, round
/// `round`.
fn prompts(ev: &[Event], persona: &str, day: u32, round: u32) -> Vec<String> {
    ev.iter()
        .filter(|e| e.actor.id == persona && e.day == Some(day) && e.round == Some(round))
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) if e.turn_id.is_some() => {
                r.body["messages"][1]["content"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .collect()
}

/// The `tool.result` messages of `tool` calls by `persona`, in order.
fn results(ev: &[Event], persona: &str, tool: &str) -> Vec<(String, String)> {
    let calls: Vec<(String, String)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolCalled(c) if e.actor.id == persona && c.tool == tool => {
                Some((c.call_id.clone(), String::new()))
            }
            _ => None,
        })
        .collect();
    calls
        .into_iter()
        .filter_map(|(id, _)| {
            ev.iter().find_map(|e| match &e.body {
                EventKind::ToolResult(r) if r.call_id == id => Some((
                    serde_json::to_value(r.outcome)
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .to_owned(),
                    r.result["message"].as_str().unwrap_or("").to_owned(),
                )),
                _ => None,
            })
        })
        .collect()
}

fn finish(h: &Harness) {
    h.assert_replay_equal();
    h.assert_rooms_replay_apart(&[events(h)]);
    common::coins_conserved(h, &room());
}

fn resume(h: &Harness) -> Engine {
    let cfg = cfg();
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("stipend")), kill.clone(), None);
    Engine::resume(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        room(),
    )
    .unwrap()
}

/// An `economy` version with income 2, written by `by`.
fn income_two(engine: &Engine, by: room_core::event::By) {
    let (from, mut value) = engine
        .store
        .lock()
        .current_rule(&engine.room_id, "economy")
        .unwrap()
        .unwrap();
    value["income"] = serde_json::json!(2);
    let new = engine.event(
        Actor::system("rules"),
        EventKind::RuleApplied(room_core::kinds::RuleApplied {
            rule: "economy".into(),
            from_version: Some(from),
            to_version: from + 1,
            value,
            provenance: room_core::event::Provenance {
                by,
                reason: "test: a room seeded before v3.2".into(),
                evidence: vec![],
            },
        }),
    );
    engine.store.lock().append(new).unwrap();
}

fn incomes(ev: &[Event]) -> Vec<u32> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::WealthMinted(m) if m.why == room_core::kinds::MintWhy::Income => e.day,
            _ => None,
        })
        .collect()
}

fn stipend_versions(ev: &[Event]) -> usize {
    ev.iter()
        .filter(|e| matches!(&e.body, EventKind::RuleApplied(r) if r.provenance.by.via == "v3_2"))
        .count()
}

#[tokio::test]
async fn stipend_ends_after_notice() {
    let h = Harness::new("stipend");
    let mut engine = start(&h, "stipend");
    income_two(
        &engine,
        room_core::event::By {
            kind: room_core::event::ByKind::System,
            id: "rules".into(),
            via: "v3_default".into(),
        },
    );
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    assert_eq!(stipend_versions(&events(&h)), 0);
    drop(resume(&h));
    let ev = events(&h);
    assert_eq!(stipend_versions(&ev), 1);
    let (_, v, by) = h
        .store
        .current_rule_by(&room(), "economy")
        .unwrap()
        .unwrap();
    assert_eq!(v["income_ends"], 7, "{v}");
    assert_eq!(v["income"], 2);
    assert_eq!(
        by,
        ["system".to_owned(), "config".to_owned(), "v3_2".to_owned()]
    );
    let mut engine = resume(&h);
    assert_eq!(stipend_versions(&events(&h)), 1, "once");
    assert_eq!(engine.run(Some(6)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let days = incomes(&ev);
    for d in 1..=6 {
        assert_eq!(
            days.iter().filter(|x| **x == d).count(),
            4,
            "day {d}: {days:?}"
        );
    }
    assert!(!days.contains(&7), "{days:?}");
    let notice = "The daily 2 coins stop at the start of day 7. After that, coins come from work \
                  claims, room jobs, and citations.";
    for d in 2..=6 {
        assert!(
            prompts(&ev, "innovator", d, 1)
                .iter()
                .all(|t| t.contains(notice)),
            "day {d}"
        );
    }
    assert!(
        prompts(&ev, "innovator", 7, 1)
            .iter()
            .all(|t| !t.contains("stop at the start"))
    );
    // The "How the room works" line (system message) says it.
    let system: Vec<String> = ev
        .iter()
        .filter(|e| e.actor.id == "innovator" && e.day == Some(7) && e.turn_id.is_some())
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                r.body["messages"][0]["content"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .collect();
    assert!(!system.is_empty());
    assert!(
        system
            .iter()
            .all(|t| t.contains("Coins: nobody gets a daily income;"))
    );
    // `room serve` renders every page over these events.
    common::web_pages(&h, &[room()], 1..=7, 1).await;
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn voted_economy_kept() {
    let h = Harness::new("stipend_voted");
    let mut engine = start(&h, "stipend");
    income_two(
        &engine,
        room_core::event::By {
            kind: room_core::event::ByKind::Persona,
            id: "innovator".into(),
            via: "vote".into(),
        },
    );
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let mut engine = resume(&h);
    assert_eq!(stipend_versions(&events(&h)), 0, "the room's vote is kept");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    assert_eq!(incomes(&events(&h)).iter().filter(|d| **d == 2).count(), 4);
    finish(&h);
}

#[tokio::test]
async fn new_room_has_no_income() {
    let h = Harness::new("stipend_new_room");
    let mut engine = start(&h, "stipend");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    assert!(incomes(&ev).is_empty());
    let (_, v) = h.store.current_rule(&room(), "economy").unwrap().unwrap();
    assert_eq!(v["income"], 0);
    assert!(v.get("income_ends").is_none());
    drop(resume(&h));
    assert_eq!(stipend_versions(&events(&h)), 0);
    finish(&h);
}
