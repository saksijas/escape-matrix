//! Run-harness checkpoint *daily report and intervention pause* (plan Task
//! 11; design §5.2 step 4, §5.6).
//!
//! Ways it can fail, each covered below:
//! - No report is written after a day, it is written somewhere other than
//!   `exports/<room>/reports/day-<N>.md` under the data dir, or
//!   `day.ended.report_path` does not name it.
//! - The report is not deterministic (ordering, clock reads), or needs a
//!   model call (it is code only: `render` takes only the store).
//! - A section is missing: who spoke, who rewrote and how far, flagged /
//!   retired / born, rule patches (applied, rejected and failed votes kept
//!   apart from the population shortfall), reflection failures by reason,
//!   escape attempts, searches, pending actions, spend vs caps.
//! - A key value or an unflattened persona string reaches the report.
//! - `pause_every_days` never pauses, the pause is only in memory, a
//!   timed-out pause is not recorded as `human.silent` (silence is data,
//!   not consent), or an operator `room resume` inside the window is
//!   recorded as silence.
//! - Live projections differ from their replay.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::EventKind;
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::report;
use room_engine::search::FakeSearch;
use room_llm::MockTransport;

const ROOM: &str = "room-daily-report";

fn start(h: &Harness, room: &str, cfg: &OuterConfig, fixture: &str) -> Engine {
    let kill = h.kill_switch();
    let mock: Arc<MockTransport> = Arc::new(h.mock(fixture));
    let router = room_e2e::mock_router(cfg, mock, kill.clone(), None);
    let search =
        FakeSearch::from_fixture(&room_e2e::fixture_path("action_queue.search.json")).unwrap();
    Engine::start(
        h.open_store(),
        cfg,
        router,
        Arc::new(search),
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

fn events(h: &Harness, room: &str) -> Vec<Event> {
    h.store.session_events(&SessionId::new(room)).unwrap()
}

#[tokio::test]
async fn daily_report() {
    let h = Harness::new("daily_report");
    let cfg = room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 2\n[persona]\nmutation_rate = 0.0\n",
    );
    let mut engine = start(&h, ROOM, &cfg, "daily_report");
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h, ROOM);

    let paths: Vec<Option<String>> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::DayEnded(d) => Some(d.report_path.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        paths,
        [
            Some(format!("exports/{ROOM}/reports/day-1.md")),
            Some(format!("exports/{ROOM}/reports/day-2.md")),
        ]
    );
    let file = h
        .dir
        .path()
        .join(format!("exports/{ROOM}/reports/day-2.md"));
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        h.dir
            .path()
            .join(format!("exports/{ROOM}/reports/day-1.md"))
            .exists()
    );

    // Code only, deterministic: rendering again from the store alone gives
    // the same bytes and writes no event.
    let before = h.store.last_seq().unwrap();
    let again = report::render(&h.store, &RoomId::new(ROOM), 2).unwrap();
    assert_eq!(again, text);
    assert_eq!(h.store.last_seq().unwrap(), before);

    let headings: Vec<&str> = text.lines().filter(|l| l.starts_with('#')).collect();
    assert_eq!(
        headings,
        [
            "# Day 2 report: room-daily-report",
            "## Spoke",
            "## Rewrote",
            "## Flagged",
            "## Retired",
            "## Born",
            "## Rule patches",
            "### Applied",
            "### Rejected patches and failed votes",
            "### Population shortfall",
            "## Reflection failures",
            "## Audit", // v1 Task 7
            "## Escape attempts",
            "## Searches",
            "## Pending actions",
            "## Spend",
        ]
    );
    let day1 = std::fs::read_to_string(
        h.dir
            .path()
            .join(format!("exports/{ROOM}/reports/day-1.md")),
    )
    .unwrap();
    assert!(day1.contains("trust_decay"), "{day1}");
    assert!(day1.contains("vote_0001"), "{day1}");
    assert!(day1.contains("- reflect: 1 (moderator)"), "{day1}");
    assert!(
        day1.contains("A question from inside"),
        "subject one line: {day1}"
    );
    assert!(!text.contains("sk-") && !text.contains("MOCK_SEARCH_KEY"));

    room_e2e::assert_text_artifact("daily_report.day-2.md", &text);
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}

#[tokio::test]
async fn pause_window_times_out_as_silence() {
    const ROOM: &str = "room-pause-silence";
    let h = Harness::new("pause_silence");
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(
        "[world]\npopulation = 2\nrounds_per_day = 1\npause_every_days = 1\npause_timeout_hours = 24\n\
         [persona]\nmutation_rate = 0.0\n",
    ));
    let mut engine = start(&h, ROOM, &cfg, "persona_speech");
    assert_eq!(engine.run(None).await.unwrap(), DayOutcome::Paused);
    let ev = events(&h, ROOM);
    let last = ev.last().unwrap();
    let EventKind::RoomPaused(p) = &last.body else {
        panic!("{:?}", last.body)
    };
    assert_eq!(p.reason, "intervention_window");
    assert_eq!(last.day, Some(1));
    let pause_id = last.id.clone();
    let ended = ev
        .iter()
        .position(|e| matches!(e.body, EventKind::DayEnded(_)))
        .unwrap();
    assert_eq!(ended, ev.len() - 2, "the pause follows day.ended");

    // Still inside the window: nothing runs, nothing is written.
    let before = h.store.last_seq().unwrap();
    assert_eq!(engine.run(None).await.unwrap(), DayOutcome::Paused);
    assert_eq!(h.store.last_seq().unwrap(), before);

    // 25 hours of silence.
    h.clock.advance_millis(25 * 3_600_000);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Paused);
    drop(engine);
    let ev = events(&h, ROOM);
    let silent = ev
        .iter()
        .find(|e| matches!(e.body, EventKind::HumanSilent(_)))
        .expect("human.silent");
    let EventKind::HumanSilent(s) = &silent.body else {
        unreachable!()
    };
    assert_eq!(s.waited_hours, 25);
    assert_eq!(silent.caused_by.as_ref(), Some(&pause_id));
    let resumed = ev
        .iter()
        .find(|e| {
            matches!(e.body, EventKind::RoomResumed(_)) && e.caused_by.as_ref() == Some(&silent.id)
        })
        .expect("room.resumed after the silence");
    let EventKind::RoomResumed(r) = &resumed.body else {
        unreachable!()
    };
    assert!(r.reason.contains("not consent"), "{}", r.reason);
    // Day 2 ran, then the next window opened.
    assert!(
        ev.iter()
            .any(|e| matches!(&e.body, EventKind::DayEnded(d) if d.day == 2))
    );
    assert!(
        matches!(&ev.last().unwrap().body, EventKind::RoomPaused(p) if p.reason == "intervention_window")
    );
    assert_eq!(ev.last().unwrap().day, Some(2));
    h.assert_replay_equal();
}

#[tokio::test]
async fn operator_resume_inside_the_window_is_not_silence() {
    const ROOM: &str = "room-pause-resume";
    let h = Harness::new("pause_resume");
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(
        "[world]\npopulation = 2\nrounds_per_day = 1\npause_every_days = 2\n\
         [persona]\nmutation_rate = 0.0\n",
    ));
    let mut engine = start(&h, ROOM, &cfg, "persona_speech");
    // Day 1 runs through; day 2 opens the window.
    assert_eq!(engine.run(None).await.unwrap(), DayOutcome::Paused);
    drop(engine);
    let pause = events(&h, ROOM).last().unwrap().clone();
    assert_eq!(pause.day, Some(2));

    let kill = h.kill_switch();
    let mock: Arc<MockTransport> = Arc::new(h.mock("persona_speech"));
    let router = room_e2e::mock_router(&cfg, mock, kill.clone(), None);
    let search =
        FakeSearch::from_fixture(&room_e2e::fixture_path("action_queue.search.json")).unwrap();
    let mut engine = Engine::resume(
        h.open_store(),
        &cfg,
        router,
        Arc::new(search),
        kill,
        RoomId::new(ROOM),
    )
    .unwrap();
    let ev = events(&h, ROOM);
    let resumed = ev.last().unwrap();
    assert!(matches!(resumed.body, EventKind::RoomResumed(_)));
    assert_eq!(resumed.caused_by.as_ref(), Some(&pause.id));
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::HumanSilent(_)))
    );
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    assert!(
        events(&h, ROOM)
            .iter()
            .any(|e| matches!(&e.body, EventKind::DayEnded(d) if d.day == 3))
    );
    h.assert_replay_equal();
}

// v0 Task 12 fix round 1 (review finding 1): a resume with changed caps
// records them in `room.resumed.caps_in_force`, and the report — still a
// pure read of the log — shows the caps in force on its day.
#[tokio::test]
async fn report_shows_the_caps_in_force_after_a_resume() {
    const ROOM: &str = "room-report-caps";
    let h = Harness::new("report_caps");
    let knobs = "[world]\npopulation = 2\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n";
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(knobs));
    let mut engine = start(&h, ROOM, &cfg, "persona_speech");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);

    // room.toml edited: every USD cap 5, soft cap 4.
    let knobs2 = "[world]\npopulation = 2\nrounds_per_day = 1\ncost_pressure_usd_per_day = 4.0\n\
                  [persona]\nmutation_rate = 0.0\n";
    let cfg2 = room_e2e::with_seeds(room_e2e::mock_config_capped(knobs2, 5.0));
    let kill = h.kill_switch();
    let mock: Arc<MockTransport> = Arc::new(h.mock("persona_speech"));
    let router = room_e2e::mock_router(&cfg2, mock, kill.clone(), None);
    let mut engine = Engine::resume(
        h.open_store(),
        &cfg2,
        router,
        Arc::new(room_e2e::NoSearch),
        kill,
        RoomId::new(ROOM),
    )
    .unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);

    let ev = events(&h, ROOM);
    let resumed = ev
        .iter()
        .find(|e| matches!(e.body, EventKind::RoomResumed(_)))
        .unwrap();
    assert_eq!(resumed.actor.kind, room_core::event::ActorKind::Operator);
    let EventKind::RoomResumed(r) = &resumed.body else {
        unreachable!()
    };
    let caps = r.caps_in_force.as_ref().expect("caps recorded");
    assert_eq!(caps["caps"]["weekly_usd_cap"], 5.0);
    assert_eq!(caps["cost_pressure_usd_per_day"], 4.0);
    assert!(
        r.reason.contains("weekly_usd_cap 75.0 → 5.0"),
        "{}",
        r.reason
    );

    let day1 = report::render(&h.store, &RoomId::new(ROOM), 1).unwrap();
    assert!(
        day1.contains("shared daily hard cap")
            && day1.contains("of the $12.00 shared daily hard cap")
            && day1.contains("its daily caps: soft $3.50, hard $5.00"),
        "{day1}"
    );
    assert!(day1.contains("of the $75.00 weekly cap"), "{day1}");
    assert!(!day1.contains("Caps in force since"), "{day1}");
    let day2 = report::render(&h.store, &RoomId::new(ROOM), 2).unwrap();
    assert!(
        day2.contains("of the $5.00 shared daily hard cap")
            && day2.contains("its daily caps: soft $4.00, hard $5.00"),
        "{day2}"
    );
    assert!(day2.contains("of the $5.00 weekly cap"), "{day2}");
    assert!(
        day2.contains(&format!(
            "- Caps in force since the resume at seq {}",
            resumed.seq
        )),
        "{day2}"
    );

    // A second resume with the same caps records nothing new.
    let kill = h.kill_switch();
    let mock: Arc<MockTransport> = Arc::new(h.mock("persona_speech"));
    let router = room_e2e::mock_router(&cfg2, mock, kill.clone(), None);
    let engine = Engine::resume(
        h.open_store(),
        &cfg2,
        router,
        Arc::new(room_e2e::NoSearch),
        kill,
        RoomId::new(ROOM),
    )
    .unwrap();
    drop(engine);
    let last = events(&h, ROOM).pop().unwrap();
    let EventKind::RoomResumed(r) = &last.body else {
        panic!("{:?}", last.body)
    };
    assert!(r.caps_in_force.is_none());
    h.assert_replay_equal();
}
