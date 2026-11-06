//! Ruling D22 (v0 Task 14): the long-running process waits out a budget
//! pause on a rolling cap window (day soft cap, day cap, week cap) instead
//! of exiting. `Engine::run_attended` re-checks, every poll (the CLI sleeps
//! 60 s of real time; here a poll advances the `FakeClock` an hour),
//! whether the window has room for the clamped call's estimate, then goes
//! on.
//!
//! Ways it can fail, each covered below:
//! - The process exits at a day soft clamp instead of waiting.
//! - A call goes out while the window is still over the cap (a model
//!   request between the pause and its release), or a poll writes events.
//! - The release is not recorded, is not `system/engine`, is not caused by
//!   the pause, or does not name the cap window.
//! - `room stop-all` during the wait is not honoured, or the wait records a
//!   release after the kill.
//! - The live projections and their replay differ.

use std::sync::Arc;

use room_core::event::ActorKind;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{BudgetScope, EventKind};
use room_e2e::Harness;
use room_engine::day::{DayOutcome, Wait};
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_llm::MockTransport;

const ROOM: &str = "room-budget-wait";
const HOUR: i64 = 3_600_000;
/// A daily soft cap a few mock calls cross (each estimate ≈ $0.006, each
/// call costs ≈ $0.001); the hard caps stay at the mock config's.
const KNOBS: &str = "[world]\npopulation = 2\nrounds_per_day = 1\n\
                     cost_pressure_usd_per_day = 0.012\n[persona]\nmutation_rate = 0.0\n";

fn start(h: &Harness) -> Engine {
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(KNOBS));
    let kill = h.kill_switch();
    let mock: Arc<MockTransport> = Arc::new(h.mock("persona_speech"));
    let router = room_e2e::mock_router(&cfg, mock, kill.clone(), None);
    Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(room_e2e::NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

#[tokio::test]
async fn a_day_soft_clamp_is_waited_out_and_the_room_continues() {
    let h = Harness::new("budget_wait");
    let mut engine = start(&h);
    let clock = h.clock.clone();
    let store = &h.store;
    let mut polls = 0u32;
    let mut seqs = vec![];
    let outcome = engine
        .run_attended(Some(2), |w| {
            assert_eq!(w, Wait::Budget, "only a budget pause here");
            polls += 1;
            seqs.push(store.last_seq().unwrap());
            clock.advance_millis(HOUR);
            std::future::ready(())
        })
        .await
        .unwrap();
    assert_eq!(outcome, DayOutcome::Completed);
    drop(engine);
    assert!(polls > 0, "the clamp was never waited on");
    // Polls between two releases write nothing.
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let kinds: Vec<&str> = ev.iter().map(|e| e.body.name()).collect();
    assert_eq!(kinds.iter().filter(|k| **k == "day.ended").count(), 2);
    assert!(!kinds.contains(&"room.ended"));

    let clamps: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::BudgetClamped(c) => Some(c.scope),
            _ => None,
        })
        .collect();
    assert!(!clamps.is_empty());
    assert!(
        clamps.iter().all(|s| *s == BudgetScope::DaySoft),
        "{clamps:?}"
    );

    // Every budget pause is followed by its release before any further
    // model request, and the release names the window it waited on.
    let mut releases = 0;
    for (i, e) in ev.iter().enumerate() {
        let EventKind::RoomPaused(p) = &e.body else {
            continue;
        };
        assert!(p.reason.contains("day_soft"), "{}", p.reason);
        let rest = &ev[i + 1..];
        let r = rest
            .iter()
            .position(|x| matches!(x.body, EventKind::RoomResumed(_)))
            .expect("the pause is released");
        assert!(
            !rest[..r]
                .iter()
                .any(|x| matches!(x.body, EventKind::ModelRequest(_))),
            "a call went out while over the cap"
        );
        let release = &rest[r];
        assert_eq!(release.actor.kind, ActorKind::System);
        assert_eq!(release.actor.id, "engine");
        assert_eq!(release.caused_by.as_ref(), Some(&e.id));
        let EventKind::RoomResumed(rr) = &release.body else {
            unreachable!()
        };
        assert!(
            rr.reason.contains("day_soft") && rr.reason.contains("rolling 24 h"),
            "{}",
            rr.reason
        );
        // The window freed only once earlier spend left the last 24 h.
        let waited = release.ts.unix_millis() - e.ts.unix_millis();
        assert!(waited >= 20 * HOUR, "released after {waited} ms");
        releases += 1;
    }
    assert!(releases > 0);
    // A poll that does not release writes nothing.
    let silent_polls = seqs.windows(2).filter(|w| w[0] == w[1]).count();
    assert!(silent_polls + releases >= seqs.len() - 1, "{seqs:?}");
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}

#[tokio::test]
async fn stop_all_during_a_budget_wait_stops_the_process() {
    let h = Harness::new("budget_wait_kill");
    let mut engine = start(&h);
    let kill = h.kill_switch();
    let clock = h.clock.clone();
    let mut polls = 0u32;
    let outcome = engine
        .run_attended(None, |w| {
            assert_eq!(w, Wait::Budget);
            polls += 1;
            kill.pull().unwrap();
            clock.advance_millis(HOUR);
            std::future::ready(())
        })
        .await
        .unwrap();
    assert_eq!(outcome, DayOutcome::Killed);
    assert_eq!(polls, 1);
    drop(engine);
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let kinds: Vec<&str> = ev.iter().map(|e| e.body.name()).collect();
    assert_eq!(kinds.last().copied(), Some("kill.pulled"));
    assert!(!kinds.contains(&"room.resumed"), "{kinds:?}");
    assert!(kinds.contains(&"budget.clamped"));
    h.assert_replay_equal();
}
