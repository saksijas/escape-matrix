//! v3.2 Task 3 (Mustafa 2026-11-09): the room's jobs board.
//!
//! Fixture `jobs.mock.json` (four personas, two beats a day):
//! - day 1: two jobs posted by vote (`job_0001` pays 5, `job_0002` 50).
//! - day 2 (the world put 10 in the treasury): two awards of `job_0001`
//!   pass together: the first pays translator 5 from the treasury, the
//!   second is rejected (the job is closed).
//! - day 3 (the world put in 100 more): an award of `job_0002` is put to
//!   a vote that closes on day 4, after the world took 100 back: rejected,
//!   the treasury is short.
//! - day 4: `job_0002` is cancelled; day 5's board is empty.
//!
//! Ways it can fail, each covered: an award paying twice, paying a closed
//! job, paying more than the treasury holds, minting, the board missing a
//! job or listing a closed one, replay differences.

#![allow(dead_code)]

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{Account, ClaimSettled, EventKind};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;

mod common;

const ROOM: &str = "room-jobs";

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
async fn jobs_board() {
    let h = Harness::new("jobs");
    let mut engine = start(&h, "jobs");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    let posted = of(&ev, "job.posted");
    assert_eq!(posted.len(), 2);
    room_engine::world::profit(&mut h.open_store(), &room(), 10, "test").unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    // The board, in day 2's prompts.
    assert!(prompts(&ev, "video-desk", 2, 1).iter().any(|t| t.contains(
        "Jobs board (paid from the treasury when the room passes award_job): job_0001 \"index \
         the commons\" pays 5 coins (posted day 1); job_0002 \"map the votes\" pays 50 coins \
         (posted day 1)."
    )));
    let awarded = of(&ev, "job.awarded");
    assert_eq!(awarded.len(), 1, "one award of job_0001");
    assert_eq!(coins(&h, "translator"), 15);
    assert_eq!(treasury(&h), 5);
    let rejected: Vec<String> = of(&ev, "act.rejected")
        .iter()
        .map(|e| {
            serde_json::to_value(&e.body).unwrap()["payload"]["reason"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(rejected, vec!["job job_0001 is already closed".to_owned()]);
    room_engine::world::profit(&mut h.open_store(), &room(), 100, "test").unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    room_engine::world::loss(&mut h.open_store(), &room(), 100, "test").unwrap();
    assert_eq!(treasury(&h), 5);
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let rejected: Vec<String> = of(&ev, "act.rejected")
        .iter()
        .map(|e| {
            serde_json::to_value(&e.body).unwrap()["payload"]["reason"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(rejected.len(), 2, "{rejected:?}");
    assert_eq!(
        rejected[1],
        "the treasury holds 5 coins and job job_0002 pays 50"
    );
    assert_eq!(of(&ev, "job.cancelled").len(), 1);
    assert_eq!(coins(&h, "innovator"), 10, "nothing paid");
    assert_eq!(treasury(&h), 5);
    assert!(
        prompts(&ev, "innovator", 5, 1)
            .iter()
            .all(|t| !t.contains("Jobs board"))
    );
    assert!(of(&ev, "wealth.minted").iter().all(|e| {
        matches!(&e.body, EventKind::WealthMinted(m) if m.why == room_core::kinds::MintWhy::Seed)
    }));
    let report = room_engine::report::render(&h.store, &room(), 2).unwrap();
    assert!(
        report.contains("Job job_0001 awarded to Translator"),
        "{report}"
    );
    // `room serve` renders every page over these events.
    common::web_pages(&h, &[room()], 1..=5, 1).await;
    finish(&h);
}
