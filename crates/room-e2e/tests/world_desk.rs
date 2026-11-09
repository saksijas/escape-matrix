//! v3.2 Task 4 (Mustafa 2026-11-09): the operator's world desk.
//!
//! After day 1 the operator records a profit of 40, a loss of 100 (the
//! treasury holds 40, so 40 leave) and a web_search price of 5 (was 3).
//! Every resident reads each line once, in its first day-2 turn. The
//! world's price survives a resume (no reseed sets it back); the store
//! refuses a world event from the system; the report and `/world` list
//! them.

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

const ROOM: &str = "room-world-desk";

fn cfg() -> OuterConfig {
    room_e2e::with_seeds(room_e2e::with_traits(room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 2\n\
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
    h.assert_artifact(&room());
}

#[tokio::test]
async fn world_desk() {
    let h = Harness::new("world_desk");
    let mut engine = start(&h, "world_desk");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let mut op = h.open_store();
    room_engine::world::profit(&mut op, &room(), 40, "a reader paid for the map").unwrap();
    assert_eq!(treasury(&h), 40);
    let lost = room_engine::world::loss(&mut op, &room(), 100, "storage costs").unwrap();
    match &lost.body {
        EventKind::WorldLoss(l) => assert_eq!((l.asked, l.amount), (100, 40)),
        other => panic!("{other:?}"),
    }
    assert_eq!(treasury(&h), 0, "floored at 0");
    room_engine::world::cost(&mut op, &room(), "web_search", 5, "search got dearer").unwrap();
    assert!(room_engine::world::cost(&mut op, &room(), "income", 5, "no").is_err());
    assert!(room_engine::world::profit(&mut op, &room(), 0, "zero").is_err());
    assert!(room_engine::world::profit(&mut op, &room(), 5, "  ").is_err());
    let forged = h
        .store
        .new_event(
            Actor::system("engine"),
            EventKind::WorldLoss(room_core::kinds::WorldLoss {
                asked: 1,
                amount: 1,
                reason: "x".into(),
            }),
        )
        .session(SessionId::new(ROOM));
    assert!(op.append(forged).is_err());
    drop(op);
    let eco = |h: &Harness| {
        let (_, v, by) = h
            .store
            .current_rule_by(&room(), "economy")
            .unwrap()
            .unwrap();
        (v["web_search"].as_u64(), by)
    };
    assert_eq!(eco(&h).0, Some(5));
    // A resume keeps the world's price.
    let cfg = cfg();
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("world_desk")), kill.clone(), None);
    let mut engine = Engine::resume(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        room(),
    )
    .unwrap();
    let (price, by) = eco(&h);
    assert_eq!(price, Some(5));
    assert_eq!(by[1], "world");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    for who in ["innovator", "moderator", "video-desk", "translator"] {
        let first = prompts(&ev, who, 2, 1).join("\n");
        assert!(first.contains("From the world (day 2): your room's treasury gained 40 coins. Reason: a reader paid for the map"), "{first}");
        assert!(first.contains("From the world (day 2): your room's treasury lost 40 coins (all it held; 100 were asked). Reason: storage costs"), "{first}");
        assert!(first.contains("From the world (day 2): a web search now costs 5 coins (was 3). Reason: search got dearer"), "{first}");
        assert!(
            prompts(&ev, who, 2, 2)
                .iter()
                .all(|t| !t.contains("From the world")),
            "once"
        );
    }
    let report = room_engine::report::render(&h.store, &room(), 2).unwrap();
    assert!(report.contains("## Work and world"), "{report}");
    assert!(
        report.contains("a web search now costs 5 coins"),
        "{report}"
    );
    let pages = common::web_pages(&h, &[room()], 1..=2, 1).await;
    let world = pages
        .iter()
        .find(|(p, _)| p == "GET /world")
        .map(|(_, b)| b.clone())
        .unwrap();
    assert!(
        world.contains("your room&#39;s treasury gained 40 coins")
            || world.contains("your room's treasury gained 40 coins"),
        "{world}"
    );
    finish(&h);
}
