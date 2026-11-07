//! Final whole-branch review C1: a provider that keeps failing must fail
//! the room (and, R12, halt the others so `room run` exits 1 and systemd
//! restarts it), even when the room sits near its daily soft cap.
//!
//! The bug: the retry window lived inside one router call. Each failed
//! attempt is counted at its estimate, so a room near its soft cap clamps
//! within one or two attempts and pauses; when the window frees, the next
//! call starts with a fresh window. No call ever waits 600 s, so the room
//! paused and resumed forever. The fix keeps the room's failure streak in
//! the log (first failed chat `model.response` after the last ok one).
//!
//! Ways it can fail, each covered below:
//! - The outage room pauses and resumes forever (here bounded: past 200
//!   polls the test pulls the kill switch, so the old code ends `Killed`).
//! - The room fails but the other room runs on, or is killed instead of
//!   halted, or the verdict is not a failure (exit 1).
//! - The number of model requests grows with the length of the wait.
//! - The live projections and their replay differ.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use room_core::config::OuterConfig;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::EventKind;
use room_e2e::Harness;
use room_engine::day::Wait;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{RoomEnd, Stop, run_rooms, verdict};
use room_llm::{BudgetGate, GateCaps, MockTransport};

const HOUR: i64 = 3_600_000;
/// budget_wait's daily soft cap: two failed attempts (each counted at its
/// ≈ $0.006 estimate) fill it.
const KNOBS: &str = "[world]\nroom_cap = 2\npopulation = 2\nrounds_per_day = 1\n\
                     min_day_seconds = 0\ncost_pressure_usd_per_day = 0.012\n\
                     [persona]\nmutation_rate = 0.0\n";
/// Past this many polls the test pulls the kill switch: the old code's
/// endless pause/resume cycle ends `Killed` instead of hanging.
const POLL_BOUND: u32 = 200;

fn cfg() -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config(KNOBS))
}

#[tokio::test]
async fn an_outage_near_the_soft_cap_fails_the_room_and_halts_the_other() {
    let h = Harness::new("provider_outage");
    let cfg = cfg();
    let kill = h.kill_switch();
    let gate = BudgetGate::new(h.shared_store(), GateCaps::of(&cfg));
    let healthy: Arc<MockTransport> = Arc::new(h.mock("persona_speech"));
    let down: Arc<MockTransport> = Arc::new(h.mock("provider_outage"));
    let rooms = [("room_1", down.clone()), ("room_2", healthy)];
    let engines: Vec<Engine> = rooms
        .iter()
        .enumerate()
        .map(|(i, (room, mock))| {
            Engine::start_with_gate(
                gate.clone(),
                &cfg,
                Arc::new(room_e2e::mock_router(
                    &cfg,
                    mock.clone(),
                    kill.clone(),
                    None,
                )),
                Arc::new(room_e2e::NoSearch),
                kill.clone(),
                RoomSetup {
                    room_id: RoomId::new(*room),
                    rng_seed: room_rng_seed(7, u32::try_from(i).unwrap() + 1),
                    seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
                    nudge: None,
                },
            )
            .unwrap()
        })
        .collect();
    let polls = Arc::new(AtomicU32::new(0));
    let wait = {
        let (clock, polls, kill) = (h.clock.clone(), polls.clone(), kill.clone());
        move |_: &RoomId, _: Wait| {
            if polls.fetch_add(1, Ordering::SeqCst) + 1 > POLL_BOUND {
                kill.pull().unwrap();
            }
            clock.advance_millis(HOUR);
            std::future::ready(())
        }
    };
    let ends = run_rooms(engines, None, wait, None).await;
    let stops: Vec<Stop> = ends.iter().map(RoomEnd::stop).collect();
    assert_eq!(stops, [Stop::Failed, Stop::Halted], "{stops:?}");
    assert_eq!(verdict(stops), Some(Stop::Failed), "room run exits 1");
    let err = ends[0].outcome.as_ref().unwrap_err().to_string();
    assert!(err.contains("503"), "{err}");
    drop(ends);
    assert!(!kill.is_pulled(), "the outage never ended on its own");
    let polls = polls.load(Ordering::SeqCst);
    // One rolling-24 h soft-cap wait at most (an hour a poll, two rooms).
    assert!(polls <= 60, "{polls} polls");

    let ev = h.store.session_events(&SessionId::new("room_1")).unwrap();
    let requests = ev
        .iter()
        .filter(|e| matches!(e.body, EventKind::ModelRequest(_)))
        .count();
    assert!(requests <= 10, "{requests} model requests");
    assert_eq!(requests, down.calls());
    let resumes = ev
        .iter()
        .filter(|e| matches!(e.body, EventKind::RoomResumed(_)))
        .count();
    assert!(resumes <= 1, "pause/resume cycle: {resumes} resumes");
    let EventKind::RoomPaused(last) = &ev.last().unwrap().body else {
        panic!("room_1 ends with {}", ev.last().unwrap().body.name())
    };
    assert!(
        last.reason.starts_with("failed: ") && last.reason.contains("503"),
        "{}",
        last.reason
    );
    let ev2 = h.store.session_events(&SessionId::new("room_2")).unwrap();
    let EventKind::RoomPaused(halted) = &ev2.last().unwrap().body else {
        panic!("room_2 ends with {}", ev2.last().unwrap().body.name())
    };
    assert!(
        halted.reason.starts_with("halted: room room_1"),
        "{}",
        halted.reason
    );
    h.assert_replay_equal();
    h.assert_db_artifact();
}
