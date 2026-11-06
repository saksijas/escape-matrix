//! Ruling D18 (plan Task 12): the long-running process waits through an
//! intervention pause instead of exiting. `Engine::run_attended` polls
//! (the CLI sleeps a few seconds of real time between polls; here the poll
//! advances the `FakeClock`) until the operator's `room resume` is in the
//! log, the timeout passes (`human.silent` at the deadline), or the kill
//! switch is pulled.
//!
//! Ways it can fail, each covered below:
//! - The process returns `Paused` and exits instead of waiting.
//! - Silence is recorded late (long after the deadline) or not at all, or
//!   more than once.
//! - An operator resume recorded by another connection (the CLI) is not
//!   seen, or is also recorded as silence.
//! - `room stop-all` during the wait is not honoured.
//! - The wait writes events while it waits (a poll must be read-only).
//! - A budget pause is mistaken for an intervention window and waited out.

use std::sync::Arc;

use room_core::id::{RoomId, SessionId};
use room_core::kinds::EventKind;
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::human;
use room_engine::personas::load_seeds;
use room_llm::MockTransport;

const ROOM: &str = "room-wait";
const HOUR: i64 = 3_600_000;
const KNOBS: &str = "[world]\npopulation = 2\nrounds_per_day = 1\npause_every_days = 1\n\
                     pause_timeout_hours = 2\n[persona]\nmutation_rate = 0.0\n";

fn start(h: &Harness, knobs: &str, usd: Option<f64>) -> Engine {
    let cfg = room_e2e::with_seeds(match usd {
        Some(u) => room_e2e::mock_config_capped(knobs, u),
        None => room_e2e::mock_config(knobs),
    });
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

fn kinds(h: &Harness) -> Vec<String> {
    h.store
        .session_events(&SessionId::new(ROOM))
        .unwrap()
        .iter()
        .map(|e| e.body.name().to_owned())
        .collect()
}

#[tokio::test]
async fn waiting_process_records_silence_at_the_deadline() {
    let h = Harness::new("wait_silence");
    let mut engine = start(&h, KNOBS, None);
    let clock = h.clock.clone();
    let mut polls = 0u32;
    let mut seqs = vec![];
    let store = &h.store;
    let outcome = engine
        .run_attended(Some(2), || {
            polls += 1;
            seqs.push(store.last_seq().unwrap());
            clock.advance_millis(10 * 60 * 1000); // ten minutes per poll
            std::future::ready(())
        })
        .await
        .unwrap();
    assert_eq!(outcome, DayOutcome::Completed);
    drop(engine);

    // Two hours of ten-minute polls (the fake clock also steps 1 s per
    // read): about 12 polls, all read-only.
    assert!((11..=13).contains(&polls), "{polls} polls");
    assert!(seqs.windows(2).all(|w| w[0] == w[1]), "a poll wrote events");

    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let silent: Vec<_> = ev
        .iter()
        .filter(|e| matches!(e.body, EventKind::HumanSilent(_)))
        .collect();
    assert_eq!(silent.len(), 1, "one silence for the day-1 window");
    let pause = ev
        .iter()
        .find(|e| matches!(&e.body, EventKind::RoomPaused(p) if p.reason == human::INTERVENTION_REASON))
        .unwrap();
    assert_eq!(silent[0].caused_by.as_ref(), Some(&pause.id));
    let waited = silent[0].ts.unix_millis() - pause.ts.unix_millis();
    assert!(
        (2 * HOUR..2 * HOUR + 11 * 60 * 1000).contains(&waited),
        "silence recorded {waited} ms after the pause, deadline 2 h"
    );
    let EventKind::HumanSilent(s) = &silent[0].body else {
        unreachable!()
    };
    assert_eq!(s.waited_hours, 2);
    // Day 2 ran after the silence; its own window opened and, the run
    // being over, was left open (no wait after the last day).
    let k = kinds(&h);
    assert_eq!(k.iter().filter(|k| *k == "day.ended").count(), 2);
    assert_eq!(k.last().map(String::as_str), Some("room.paused"));
    h.assert_replay_equal();
}

#[tokio::test]
async fn operator_resume_from_another_connection_ends_the_wait() {
    let mut h = Harness::new("wait_operator");
    let mut engine = start(&h, KNOBS, None);
    let clock = h.clock.clone();
    let store = &mut h.store;
    let mut polls = 0u32;
    let outcome = engine
        .run_attended(Some(2), || {
            polls += 1;
            if polls == 2 {
                // `room resume` from the CLI while this process waits.
                human::end_window(store, &RoomId::new(ROOM)).unwrap();
            }
            clock.advance_millis(60 * 1000);
            std::future::ready(())
        })
        .await
        .unwrap();
    assert_eq!(outcome, DayOutcome::Completed);
    drop(engine);
    assert_eq!(polls, 2, "the next poll after the resume goes on");
    let k = kinds(&h);
    assert!(!k.iter().any(|k| k == "human.silent"), "{k:?}");
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let (resumed, actor) = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::RoomResumed(r) => Some((r.reason.clone(), e.actor.kind)),
            _ => None,
        })
        .unwrap();
    // Fix round 1: the operator's resume is recorded as the operator's.
    assert_eq!(actor, room_core::event::ActorKind::Operator);
    assert!(
        resumed.contains("operator ended the intervention window after day 1"),
        "{resumed}"
    );
    assert_eq!(k.iter().filter(|k| *k == "day.ended").count(), 2);
    // No window open → `room resume` while the process runs is refused.
    let again = human::end_window(&mut h.store, &RoomId::new(ROOM));
    assert!(again.is_ok(), "day 2's window is open: {again:?}");
    let none = human::end_window(&mut h.store, &RoomId::new(ROOM));
    assert!(none.is_err(), "no window open now");
    h.assert_replay_equal();
}

#[tokio::test]
async fn stop_all_during_the_wait_stops_the_process() {
    let h = Harness::new("wait_kill");
    let mut engine = start(&h, KNOBS, None);
    let kill = h.kill_switch();
    let clock = h.clock.clone();
    let mut polls = 0u32;
    let outcome = engine
        .run_attended(None, || {
            polls += 1;
            kill.pull().unwrap();
            clock.advance_millis(1000);
            std::future::ready(())
        })
        .await
        .unwrap();
    assert_eq!(outcome, DayOutcome::Killed);
    assert_eq!(polls, 1);
    drop(engine);
    let k = kinds(&h);
    assert_eq!(k.last().map(String::as_str), Some("kill.pulled"));
    assert_eq!(k.iter().filter(|k| *k == "day.ended").count(), 1);
    h.assert_replay_equal();
}

#[tokio::test]
async fn a_budget_pause_is_not_waited_out() {
    let h = Harness::new("wait_budget");
    // A cap so small the first call clamps.
    let knobs = "[world]\npopulation = 2\nrounds_per_day = 1\npause_every_days = 1\n\
                 cost_pressure_usd_per_day = 0.0001\n[persona]\nmutation_rate = 0.0\n";
    let mut engine = start(&h, knobs, Some(0.0001));
    let mut polls = 0u32;
    let outcome = engine
        .run_attended(None, || {
            polls += 1;
            std::future::ready(())
        })
        .await
        .unwrap();
    assert_eq!(outcome, DayOutcome::Paused);
    assert_eq!(polls, 0, "a budget pause returns at once");
    assert!(engine.is_paused());
}
