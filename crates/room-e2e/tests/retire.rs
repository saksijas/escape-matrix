//! retire-room: `room retire`, the operator ends one room for good. The
//! operator appends `room.ended {reason: retired, days, note}` to that
//! room's log (actor `operator`) and nothing else; history is never
//! rewritten.
//!
//! Scenario (rng seed 7; fixture `neighbours.mock.json`): two rooms with
//! neighbours on run day 1; room_2 is retired; the next `room run` plans it
//! `Ended`, continues only room_1, and calls the model for room_1 alone.
//!
//! Ways it can fail: the retired room still planned or called; its slot
//! still counted against `room_cap`; room_1's neighbours block (or budget
//! share) still counting the retired room; anything written to room_2 but
//! the one `room.ended`; the reason lost, or the event on the wrong log
//! (replay apart fails); a second retire, an unknown room or a blank reason
//! writing anything; an old `room.ended` re-serialising with a `note`;
//! replay differs.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{EventKind, RoomEnded, StopReason};
use room_e2e::Harness;
use room_engine::actions;
use room_engine::engine::{Engine, EngineError, Resumer, RoomSetup};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{Plan, RoomEnd, plan_rooms_for, run_rooms};
use room_llm::{BudgetGate, GateCaps, MockTransport, Router};
use room_tools::KillSwitch;
use serde_json::Value;

mod common;

const BASE_SEED: u64 = 7;
const ON: &str = "[society]\nwealth = true\nincome = 2\nneighbours = true\n";

fn cfg() -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = 2\npopulation = 3\nrounds_per_day = 1\n\
             min_day_seconds = 0\ncost_pressure_usd_per_day = 3.5\n\
             [persona]\nmutation_rate = 0.0\nstagnation_days = 9\n\
             [oversight]\nchronicler = \"on\"\n{ON}"
        ),
        75.0,
        12.0,
        5.0,
    ))
}

struct Shared {
    gate: BudgetGate,
    router: Arc<Router>,
    kill: Arc<KillSwitch>,
}

fn shared(h: &Harness, cfg: &OuterConfig) -> Shared {
    let kill = h.kill_switch();
    let mock: Arc<MockTransport> = Arc::new(h.mock("neighbours"));
    Shared {
        gate: BudgetGate::new(h.shared_store(), GateCaps::of(cfg)),
        router: Arc::new(room_e2e::mock_router(cfg, mock, kill.clone(), None)),
        kill,
    }
}

fn open(s: &Shared, cfg: &OuterConfig, plan: &[Plan]) -> Vec<Engine> {
    plan.iter()
        .filter_map(|p| match p {
            Plan::Start { room, index } => Some(
                Engine::start_with_gate(
                    s.gate.clone(),
                    cfg,
                    s.router.clone(),
                    Arc::new(room_e2e::NoSearch),
                    s.kill.clone(),
                    RoomSetup {
                        room_id: room.clone(),
                        rng_seed: room_rng_seed(BASE_SEED, *index),
                        seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
                        nudge: None,
                    },
                )
                .unwrap(),
            ),
            Plan::Continue(room) => Some(
                Engine::resume_with_gate(
                    s.gate.clone(),
                    cfg,
                    s.router.clone(),
                    Arc::new(room_e2e::NoSearch),
                    s.kill.clone(),
                    room.clone(),
                    Resumer::Restart,
                )
                .unwrap(),
            ),
            Plan::Ended { .. } | Plan::Found { .. } => None,
        })
        .collect()
}

fn completed(ends: &[RoomEnd]) {
    for e in ends {
        assert!(e.outcome.is_ok(), "{}: {:?}", e.room_id, e.outcome);
    }
}

fn log(h: &Harness, room: &str) -> Vec<Event> {
    h.store.session_events(&SessionId::new(room)).unwrap()
}

fn of_kind<'a>(ev: &'a [Event], kind: &str) -> Vec<&'a Event> {
    ev.iter().filter(|e| e.body.name() == kind).collect()
}

fn payload(e: &Event) -> Value {
    serde_json::to_value(&e.body).unwrap()["payload"].clone()
}

#[tokio::test]
async fn retired_room_never_runs_again() {
    let mut h = Harness::new("retire_room");
    let cfg = cfg();
    let s = shared(&h, &cfg);
    let plan = plan_rooms_for(&h.store, 2, &[], true).unwrap();
    let ends = run_rooms(open(&s, &cfg, &plan), Some(1), common::hour(&h), None).await;
    completed(&ends);
    drop((ends, s));
    assert_eq!(h.store.slot_rooms().unwrap(), 2);
    let (r1_before, r2_before) = (log(&h, "room_1").len(), log(&h, "room_2").len());
    let all_before = h.store.events(None).unwrap().len();

    // Refusals write nothing.
    let room_2 = RoomId::new("room_2");
    let no_room = actions::retire(&mut h.store, &RoomId::new("room_9"), "x");
    assert!(
        matches!(no_room, Err(EngineError::NoRoom(_))),
        "{no_room:?}"
    );
    let blank = actions::retire(&mut h.store, &room_2, "  ").unwrap_err();
    assert!(blank.to_string().contains("--reason"), "{blank}");
    assert_eq!(h.store.events(None).unwrap().len(), all_before);

    // Retire room_2.
    let ev = actions::retire(&mut h.store, &room_2, " no living future ").unwrap();
    assert_eq!(ev.actor.id, "operator");
    assert_eq!(
        ev.session_id.as_ref().map(SessionId::as_str),
        Some("room_2")
    );
    assert_eq!(
        ev.body,
        EventKind::RoomEnded(RoomEnded {
            reason: StopReason::Retired,
            days: 1,
            note: Some("no living future".into()),
        })
    );
    assert_eq!(
        payload(&ev),
        serde_json::json!({"reason": "retired", "days": 1, "note": "no living future"})
    );
    assert_eq!(log(&h, "room_2").len(), r2_before + 1);
    assert_eq!(log(&h, "room_1").len(), r1_before);
    assert_eq!(h.store.events(None).unwrap().len(), all_before + 1);
    assert!(h.store.room_ended(&room_2).unwrap());
    assert_eq!(h.store.slot_rooms().unwrap(), 1, "it freed its slot");

    // A second retire is refused and writes nothing.
    let again = actions::retire(&mut h.store, &room_2, "again").unwrap_err();
    assert!(again.to_string().contains("already ended"), "{again}");
    assert_eq!(h.store.events(None).unwrap().len(), all_before + 1);

    // The next run continues room_1 only.
    let s = shared(&h, &cfg);
    let plan = plan_rooms_for(&h.store, 2, &[], true).unwrap();
    assert_eq!(
        plan,
        [
            Plan::Continue(RoomId::new("room_1")),
            Plan::Ended {
                room: room_2.clone()
            },
        ]
    );
    let engines = open(&s, &cfg, &plan);
    assert_eq!(engines.len(), 1);
    let ends = run_rooms(engines, Some(1), common::hour(&h), None).await;
    completed(&ends);
    drop((ends, s));

    // room_2's log gained nothing after `room.ended`; it was never called.
    let r2 = log(&h, "room_2");
    assert_eq!(r2.len(), r2_before + 1);
    assert_eq!(r2.last().map(|e| e.body.name()), Some("room.ended"));
    // room_1 went on, and its day-2 neighbours block lists nobody.
    let r1 = log(&h, "room_1");
    assert_eq!(of_kind(&r1, "day.started").len(), 2);
    for e in of_kind(&r1, "neighbours.shown") {
        let p = payload(e);
        let day = p["day"].as_u64().unwrap();
        let rooms = p["rooms"].as_array().cloned().unwrap_or_default();
        if day == 1 {
            assert_eq!(rooms.len(), 1);
        } else {
            assert!(rooms.is_empty(), "retired room still a neighbour: {p}");
        }
    }
    for e in of_kind(&r1, "budget.share") {
        let p = payload(e);
        if p["day"] == 2 {
            assert_eq!(p["living_rooms"], 1, "{p}");
        }
    }
    assert_eq!(h.store.slot_rooms().unwrap(), 1);

    h.assert_replay_equal();
    h.assert_rooms_replay_apart(&[r1, r2]);
    h.assert_db_artifact();
}

#[test]
fn old_room_ended_serialises_without_a_note() {
    let ev = EventKind::RoomEnded(RoomEnded {
        reason: StopReason::Empty,
        days: 2,
        note: None,
    });
    let v = serde_json::to_value(&ev).unwrap();
    assert_eq!(
        v["payload"],
        serde_json::json!({"reason": "empty", "days": 2})
    );
    let back: EventKind = serde_json::from_value(v).unwrap();
    assert_eq!(back, ev);
}
