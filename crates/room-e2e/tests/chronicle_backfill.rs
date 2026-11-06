//! Chronicle backfill: `room chronicle --day N` tells an ended day that
//! has no story (`room_engine::chronicle::backfill`).
//!
//! Ways it can fail, each covered below:
//! - A backfilled day gets no `chronicle.written`, or its report (file,
//!   `report::render`) does not open with the story because the story sits
//!   after the day's `day.ended`; or the sections below the story change.
//! - The call is not the chronicler's (actor, forced tool, moderator role),
//!   is not through the budget gate, or is not `caused_by` the operator's
//!   `chronicle.requested`.
//! - A second run tells the day again (a duplicate) instead of a no-op.
//! - A day that has not ended, the chronicler off, or the kill switch held
//!   is not refused, or the refusal writes anything (even `kill.pulled`).
//! - A failed backfill is not recorded as `chronicle.failed`, or the report
//!   does not say so.
//! - The story reaches a persona: a later day's persona request holds it.
//! - Live projections differ from their replay.
//! - Chronicler role: a backfill with `[models] chronicler` set asks the
//!   moderator's model instead of the chronicler's.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{ActorKind, Event};
use room_core::id::{RoomId, SessionId};
use room_core::kinds::EventKind;
use room_e2e::Harness;
use room_engine::chronicle::{Backfilled, Told, backfill, backfill_refusal};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, EngineError, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::report;
use room_engine::search::FakeSearch;
use room_llm::{BudgetGate, GateCaps, MockTransport};

const ROOM: &str = "room-backfill";
/// A phrase only the mock's chronicle contains.
const SENTINEL: &str = "Heron Ledger";
const KNOBS: &str = "[world]\npopulation = 3\nrounds_per_day = 2\n[persona]\nmutation_rate = 0.0\n";

fn cfg(oversight: &str) -> OuterConfig {
    // `Engine::resume` (day 2) reads the seed library.
    room_e2e::with_seeds(room_e2e::mock_config(&format!(
        "{KNOBS}[oversight]\n{oversight}\n"
    )))
}

fn search() -> Arc<FakeSearch> {
    Arc::new(FakeSearch::from_fixture(&room_e2e::fixture_path("action_queue.search.json")).unwrap())
}

/// An engine for `room chronicle`, beside nothing (the room's own engine
/// was dropped) but writing nothing on open.
fn attach(h: &Harness, cfg: &OuterConfig, mock: &Arc<MockTransport>) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, mock.clone(), kill.clone(), None);
    let gate = BudgetGate::new(h.open_store(), GateCaps::of(cfg));
    Engine::attach(gate, cfg, router, search(), kill, RoomId::new(ROOM)).unwrap()
}

fn all(h: &Harness) -> Vec<Event> {
    h.store.events(None).unwrap()
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn is_chronicler(e: &Event) -> bool {
    e.actor.kind == ActorKind::System && e.actor.id == "chronicler"
}

fn refused(r: Result<Backfilled, EngineError>, needle: &str) {
    match r {
        Err(EngineError::Chronicle(m)) => assert!(m.contains(needle), "{m}"),
        other => panic!("not refused ({needle}): {other:?}"),
    }
}

#[tokio::test]
async fn an_old_day_is_told_once_and_its_report_opens_with_it() {
    let h = Harness::new("chronicle_backfill");
    let room = RoomId::new(ROOM);
    let off = cfg("chronicler = \"off\"");
    let on = cfg("chronicler = \"on\"");
    let mock: Arc<MockTransport> = Arc::new(h.mock("chronicle"));

    // Day 1 runs without the chronicler.
    let mut engine = Engine::start(
        h.open_store(),
        &off,
        room_e2e::mock_router(&off, mock.clone(), h.kill_switch(), None),
        search(),
        h.kill_switch(),
        RoomSetup {
            room_id: room.clone(),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let before = report::render(&h.store, &room, 1).unwrap();
    assert!(!before.contains("plain words"));
    let n = all(&h).len();

    // Refusals write nothing.
    let mut b = attach(&h, &on, &mock);
    refused(
        backfill(&mut b, 2).await,
        "day 2 of room room-backfill has not ended",
    );
    refused(backfill(&mut b, 0).await, "has not ended");
    assert!(
        backfill_refusal(&b, &[1, 2]).is_err(),
        "every day is checked first"
    );
    let mut o = attach(&h, &off, &mock);
    refused(backfill(&mut o, 1).await, "chronicler is off");
    h.kill_switch().pull().unwrap();
    refused(backfill(&mut b, 1).await, "kill switch is held");
    h.kill_switch().clear_for_start().unwrap();
    assert_eq!(all(&h).len(), n, "a refusal writes nothing");

    // Day 1 told: the operator asked, the chronicler answered.
    let done = backfill(&mut b, 1).await.unwrap();
    let path = format!("exports/{ROOM}/reports/day-1.md");
    assert_eq!(
        done,
        Backfilled::Told {
            told: Told::Written,
            report: Some(path.clone()),
        }
    );
    let new: Vec<Event> = all(&h).into_iter().skip(n).collect();
    let request = &new[0];
    assert!(matches!(&request.body, EventKind::ChronicleRequested(r) if r.day == 1));
    assert_eq!(request.actor.kind, ActorKind::Operator);
    assert_eq!(request.day, Some(1));
    let reserved = new
        .iter()
        .find(|e| matches!(e.body, EventKind::BudgetReserved(_)))
        .expect("through the gate");
    assert_eq!(reserved.caused_by.as_ref(), Some(&request.id));
    let call = new
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r) if is_chronicler(e) => Some((e, r)),
            _ => None,
        })
        .expect("the chronicler's call");
    assert_eq!(call.0.caused_by.as_ref(), Some(&request.id));
    assert_eq!(call.1.body["tool_choice"]["function"]["name"], "chronicle");
    assert_eq!(call.0.day, Some(1));
    let input = call.1.body["messages"].to_string();
    assert!(input.contains("I will write out, look out, and try a locked door."));
    let written: Vec<&Event> = new
        .iter()
        .filter(|e| matches!(&e.body, EventKind::ChronicleWritten(c) if c.day == 1))
        .collect();
    assert_eq!(written.len(), 1);
    assert!(is_chronicler(written[0]));

    // The report (file and render) now opens with the story; the code-
    // written sections below it are unchanged.
    let after = report::render(&h.store, &room, 1).unwrap();
    assert_eq!(
        std::fs::read_to_string(h.dir.path().join(&path)).unwrap(),
        after
    );
    let headings: Vec<&str> = after.lines().filter(|l| l.starts_with("## ")).collect();
    assert_eq!(headings[0], "## The day in plain words");
    assert!(after.contains(SENTINEL));
    let counts = |t: &str| t[t.find("\n## Spoke").unwrap()..].to_owned();
    assert_eq!(counts(&after), counts(&before));

    // Again: a no-op.
    let n = all(&h).len();
    assert_eq!(
        backfill(&mut b, 1).await.unwrap(),
        Backfilled::AlreadyWritten
    );
    assert_eq!(all(&h).len(), n, "never a duplicate");
    drop((b, o));

    // The room goes on (still without the chronicler): day 2's personas
    // never see day 1's story.
    let mut engine = Engine::resume(
        h.open_store(),
        &off,
        room_e2e::mock_router(&off, mock.clone(), h.kill_switch(), None),
        search(),
        h.kill_switch(),
        room.clone(),
    )
    .unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    assert!(
        ev.iter()
            .any(|e| matches!(&e.body, EventKind::TurnSpoken(_)) && e.day == Some(2))
    );
    for e in &ev {
        if is_chronicler(e) || matches!(e.body, EventKind::ChronicleRequested(_)) {
            continue;
        }
        let line = serde_json::to_string(&e.body).unwrap();
        assert!(
            !line.contains(SENTINEL),
            "the story reached {} by {}",
            e.body.name(),
            e.actor.id
        );
    }

    // Day 2's replies are malformed twice: chronicle.failed, and the
    // report says so; a failed day may be asked again.
    let mut b = attach(&h, &on, &mock);
    match backfill(&mut b, 2).await.unwrap() {
        Backfilled::Told {
            told: Told::Failed(reason),
            report: Some(_),
        } => assert!(reason.contains("topics"), "{reason}"),
        other => panic!("{other:?}"),
    }
    backfill_refusal(&b, &[1, 2]).unwrap();
    drop(b);
    let text = report::render(&h.store, &room, 2).unwrap();
    assert!(text.contains("could not write"), "{text}");

    h.assert_artifact(&room);
    h.assert_replay_equal();
}

// Chronicler role
/// `room chronicle` asks the `[models] chronicler` model when it is set.
#[tokio::test]
async fn a_backfill_uses_the_chronicler_role() {
    const PRICES: &str = r#"{"models": [
        {"provider": "mock", "model": "mock-1", "input_per_mtok": 1.0, "cached_per_mtok": 0.1,
         "output_per_mtok": 5.0, "verified": false},
        {"provider": "mock", "model": "mock-kimi", "input_per_mtok": 2.0, "cached_per_mtok": 0.2,
         "output_per_mtok": 8.0, "verified": false}],
        "search": [{"provider": "brave", "usd_per_call": 0.005, "verified": false}]}"#;
    let h = Harness::new("chronicle_backfill_role");
    let off = cfg("chronicler = \"off\"");
    let mut on = cfg("chronicler = \"on\"");
    on.models.insert(
        "chronicler".to_owned(),
        room_core::config::ModelRef {
            provider: "mock".to_owned(),
            model: "mock-kimi".to_owned(),
            reasoning: None,
        },
    );
    let mock: Arc<MockTransport> = Arc::new(h.mock("chronicle"));
    let mut engine = Engine::start(
        h.open_store(),
        &off,
        room_e2e::mock_router(&off, mock.clone(), h.kill_switch(), None),
        search(),
        h.kill_switch(),
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);

    let kill = h.kill_switch();
    let router = room_e2e::mock_router_priced(&on, mock, kill.clone(), None, PRICES);
    let gate = BudgetGate::new(h.open_store(), GateCaps::of(&on));
    let mut b = Engine::attach(gate, &on, router, search(), kill, RoomId::new(ROOM)).unwrap();
    assert_eq!(b.chronicler_role, "chronicler");
    let n = all(&h).len();
    assert!(matches!(
        backfill(&mut b, 1).await.unwrap(),
        Backfilled::Told {
            told: Told::Written,
            ..
        }
    ));
    let models: Vec<String> = all(&h)
        .into_iter()
        .skip(n)
        .filter_map(|e| match e.body {
            EventKind::ModelRequest(r) if is_chronicler(&e) => Some(r.model),
            _ => None,
        })
        .collect();
    assert_eq!(models, ["mock-kimi"]);
}
