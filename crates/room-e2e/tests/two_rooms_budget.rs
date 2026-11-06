//! v1 Task 2 (design v1 §5.1, D25, D34): two rooms on one `room.db` and one
//! shared budget gate. Rooms run one after the other here (several rooms
//! in one process is Task 3); they share one store handle, one clock and
//! the shared caps, and each has its own per-room caps.
//!
//! Ways it can fail, each covered below:
//! - Room A's daily soft cap (`day_soft`) is counted over every room, so
//!   room A's spend clamps room B early (B's day differs from A's).
//! - A clamp no wait can free (an estimate over the cap by itself) is
//!   waited on, stops the other rooms, or is not recorded as
//!   `room.paused {reason: "parked: <scope>"}`.
//! - A call reserved before a crash is never settled on resume, settled
//!   at another amount, not flagged estimated, or drops out of the spend.
//! - The live projections and their replay differ.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::id::{RoomId, SessionId};
use room_core::json::Finite;
use room_core::kinds::{BudgetScope, EventKind};
use room_e2e::Harness;
use room_engine::day::{DayOutcome, run_day};
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_llm::{CallContext, CallKind, MockTransport};
use room_store::SharedStore;

const A: &str = "room-a";
const B: &str = "room-b";

/// Two rooms of two personas, one round a day; `soft` is each room's daily
/// soft cap. The shared caps are the mock config's ($75 week, $12 day).
fn cfg(soft: f64) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config(&format!(
        "[world]\nroom_cap = 2\npopulation = 2\nrounds_per_day = 1\n\
         cost_pressure_usd_per_day = {soft:?}\n[persona]\nmutation_rate = 0.0\n"
    )))
}

fn start(h: &Harness, store: &SharedStore, room: &str, cfg: &OuterConfig) -> Engine {
    let kill = h.kill_switch();
    let mock: Arc<MockTransport> = Arc::new(h.mock("persona_speech"));
    let router = room_e2e::mock_router(cfg, mock, kill.clone(), None);
    Engine::start(
        store.clone(),
        cfg,
        router,
        Arc::new(room_e2e::NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(room),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

/// Runs whole days until the room pauses (at most `days`).
async fn until_paused(engine: &mut Engine, days: u32) -> DayOutcome {
    for _ in 0..days {
        let outcome = run_day(engine).await.unwrap();
        if outcome != DayOutcome::Completed {
            return outcome;
        }
    }
    DayOutcome::Completed
}

fn room_kinds(h: &Harness, room: &str) -> Vec<&'static str> {
    h.store
        .session_events(&SessionId::new(room))
        .unwrap()
        .iter()
        .map(|e| e.body.name())
        .collect()
}

#[tokio::test]
async fn room_soft_cap_is_per_room() {
    let h = Harness::new("two_rooms_soft_cap");
    let store = h.shared_store();
    // budget_wait's soft cap: a few mock calls cross it, none alone does.
    let cfg = cfg(0.012);
    let mut a = start(&h, &store, A, &cfg);
    let mut b = start(&h, &store, B, &cfg);
    assert_eq!(until_paused(&mut a, 3).await, DayOutcome::Paused);
    let hold = a.budget_hold().cloned().expect("A paused at its soft cap");
    assert_eq!(hold.scope, BudgetScope::DaySoft);
    assert_eq!(a.parked(), None, "a soft clamp is waited out, not parked");

    // A sits at its soft cap. B, the same cast on the same fixture, makes
    // exactly A's calls before its own soft cap binds: A's spend never
    // counted against B's soft cap.
    assert_eq!(until_paused(&mut b, 3).await, DayOutcome::Paused);
    assert_eq!(b.budget_hold().map(|h| h.scope), Some(BudgetScope::DaySoft));
    drop((a, b));
    let (ka, kb) = (room_kinds(&h, A), room_kinds(&h, B));
    assert!(ka.contains(&"model.response"));
    assert_eq!(ka, kb, "room B's day differs from room A's");
    h.assert_replay_equal();
    h.assert_db_artifact();
}

#[tokio::test]
async fn permanent_wall_parks_one_room() {
    let h = Harness::new("two_rooms_permanent_wall");
    let store = h.shared_store();
    // Room A's soft cap is below any single call's estimate: no wait frees
    // it. Room B has the default soft cap.
    let mut a = start(&h, &store, A, &cfg(0.000_1));
    let mut b = start(&h, &store, B, &cfg(3.5));
    let outcome = a
        .run_attended(None, |w| -> std::future::Ready<()> {
            panic!("a parked room is not waited on ({w:?})")
        })
        .await
        .unwrap();
    assert_eq!(outcome, DayOutcome::Paused);
    assert_eq!(a.parked(), Some(BudgetScope::DaySoft));

    let outcome = b
        .run_attended(Some(1), |w| -> std::future::Ready<()> {
            panic!("room B never waits ({w:?})")
        })
        .await
        .unwrap();
    assert_eq!(outcome, DayOutcome::Completed);
    drop((a, b));

    let ev_a = h.store.session_events(&SessionId::new(A)).unwrap();
    assert!(
        !ev_a
            .iter()
            .any(|e| matches!(e.body, EventKind::ModelRequest(_))),
        "a call went out over the wall"
    );
    let reasons: Vec<&str> = ev_a
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::RoomPaused(p) => Some(p.reason.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(reasons, ["parked: day_soft"]);
    let kb = room_kinds(&h, B);
    assert!(kb.contains(&"day.ended"));
    assert!(!kb.contains(&"room.paused"), "{kb:?}");
    h.assert_replay_equal();
    h.assert_db_artifact();
}

#[tokio::test]
async fn open_reservation_is_settled_at_its_estimate_on_resume() {
    let h = Harness::new("two_rooms_open_reservation");
    let store = h.shared_store();
    let cfg = cfg(3.5);
    let mut a = start(&h, &store, A, &cfg);
    assert_eq!(run_day(&mut a).await.unwrap(), DayOutcome::Completed);
    // A call is in flight when the process dies: reserved, never settled.
    let ctx = CallContext {
        actor: room_core::event::Actor::persona("moderator", 1),
        session_id: Some(a.session_id()),
        group_id: None,
        turn_id: None,
        caused_by: None,
        persona: None,
        day: a.day,
        round: 1,
        slot: 0,
        kind: CallKind::Turn,
    };
    let in_flight = a
        .gate
        .reserve(&ctx, Finite::new(0.25).unwrap())
        .expect("fits");
    let reserved = in_flight.event().clone();
    drop((a, store));

    let kill = h.kill_switch();
    let mock: Arc<MockTransport> = Arc::new(h.mock("persona_speech"));
    let router = room_e2e::mock_router(&cfg, mock, kill.clone(), None);
    let a = Engine::resume(
        h.open_store(),
        &cfg,
        router,
        Arc::new(room_e2e::NoSearch),
        kill,
        RoomId::new(A),
    )
    .unwrap();
    drop(a);

    let ev = h.store.session_events(&SessionId::new(A)).unwrap();
    let at = ev.iter().position(|e| e.id == reserved).unwrap();
    let rest = &ev[at + 1..];
    let names: Vec<&str> = rest.iter().map(|e| e.body.name()).collect();
    assert_eq!(names, ["budget.settled", "room.resumed"]);
    let settled = &rest[0];
    let EventKind::BudgetSettled(s) = &settled.body else {
        unreachable!()
    };
    assert_eq!(s.usd.get(), 0.25);
    assert!(s.estimated);
    assert_eq!(settled.caused_by.as_ref(), Some(&reserved));
    let cost = settled.cost.as_ref().expect("the estimate stays spent");
    assert_eq!((cost.usd.get(), cost.estimated), (0.25, true));
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(A));
}
