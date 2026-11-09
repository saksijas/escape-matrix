//! v3.2 Task 5 (Mustafa 2026-11-09): loans with interest.
//!
//! Innovator lends moderator 10 at 10 % (owed 11, due day 3); a lend at
//! 101 % (asked first) is refused. Both see the owed amount. Moderator pays 10 on day 2
//! (not repaid) and 1 on day 3: `loan.repaid` with principal 10 and
//! interest 1. `loan.due` on day 3 says 11.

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

const ROOM: &str = "room-loans";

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
async fn loan_interest() {
    let h = Harness::new("loan_interest");
    let mut engine = start(&h, "loan_interest");
    assert_eq!(engine.run(Some(3)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let r = results(&ev, "innovator", "lend");
    assert_eq!(r[0].0, "failed", "{r:?}");
    assert!(r[0].1.contains("`interest`"), "{r:?}");
    assert_eq!(r[1].0, "ok", "{r:?}");
    assert!(r[1].1.contains("11 owed"), "{r:?}");
    let made = of(&ev, "loan.made");
    assert_eq!(made.len(), 1);
    let borrower = prompts(&ev, "moderator", 2, 1).join("\n");
    assert!(
        borrower.contains("you owe Innovator 11 (10 lent + 1 interest) by day 3."),
        "{borrower}"
    );
    let lender = prompts(&ev, "innovator", 2, 1).join("\n");
    assert!(
        lender.contains("Moderator owes you 11 (10 lent + 1 interest) by day 3."),
        "{lender}"
    );
    let repaid: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::LoanRepaid(r) => Some((r.clone(), e.day)),
            _ => None,
        })
        .collect();
    assert_eq!(repaid.len(), 1, "{repaid:?}");
    assert_eq!(repaid[0].1, Some(3), "not repaid by the 10 alone");
    assert_eq!(
        (repaid[0].0.principal, repaid[0].0.interest),
        (Some(10), Some(1))
    );
    let due: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::LoanDue(d) => Some(d.owed),
            _ => None,
        })
        .collect();
    assert_eq!(due, vec![11]);
    assert_eq!(coins(&h, "innovator"), 11);
    assert_eq!(coins(&h, "moderator"), 9);
    // `room serve` renders every page over these events.
    common::web_pages(&h, &[room()], 1..=3, 1).await;
    finish(&h);
}
