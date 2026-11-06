//! Token budget (first paid run): a reasoning model spent its whole
//! 2048-token reflect budget thinking, never called `reflect`, and the
//! Moderator's reflection failed. The router now escalates a cut-off
//! reply once, at double the budget (capped at `max_tokens_per_call`).
//!
//! Ways it can fail, each covered below:
//! - A cut-off reflection is sent the "you did not call reflect"
//!   correction at the same small budget instead of a larger budget, so it
//!   fails again.
//! - The escalated attempt is not recorded, not caused by the cut-off
//!   reply, or does not say why it was sent.
//! - A reply still cut off at the larger budget is retried again (more
//!   paid attempts), or the correction is sent anyway at the small budget.
//! - The daily report does not show that a model is running out of tokens.
//! - (review of PR #12) An escalation the caps refuse pauses the room and
//!   drops the paid cut-off reply (a resume would pay the base call again).
//! - The live projections and their replay differ.

use std::sync::Arc;

use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{EventKind, ModelRequest};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::report;

const KNOBS: &str = "[world]\npopulation = 3\nrounds_per_day = 1\n";

async fn run_day(h: &Harness, room: &str, fixture: &str) -> Vec<Event> {
    let cfg = room_e2e::mock_config(KNOBS);
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock(fixture)), kill.clone(), None);
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(room),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    h.store.session_events(&SessionId::new(room)).unwrap()
}

/// The Moderator's reflect requests, in order.
fn moderator_reflects(ev: &[Event]) -> Vec<(&Event, &ModelRequest)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r)
                if e.actor.id == "moderator"
                    && r.body["tool_choice"]["function"]["name"] == "reflect" =>
            {
                Some((e, r))
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_cut_off_reflection_is_retried_at_a_larger_budget_and_succeeds() {
    const ROOM: &str = "room-token-budget";
    let h = Harness::new("token_budget");
    let ev = run_day(&h, ROOM, "token_budget").await;

    let reflects = moderator_reflects(&ev);
    assert_eq!(reflects.len(), 2, "one escalation, no correction");
    assert_eq!(reflects[0].1.body["max_tokens"], 2048);
    assert_eq!(reflects[0].1.retry_reason, None);
    assert_eq!(reflects[1].1.body["max_tokens"], 4096);
    assert_eq!(reflects[1].1.retry_reason.as_deref(), Some("truncated"));
    // Same conversation: no correction message was added.
    assert_eq!(
        reflects[0].1.body["messages"],
        reflects[1].1.body["messages"]
    );
    let cut_off = ev
        .iter()
        .find(|e| {
            matches!(&e.body, EventKind::ModelResponse(_))
                && e.caused_by.as_ref() == Some(&reflects[0].0.id)
        })
        .unwrap();
    assert_eq!(reflects[1].0.caused_by.as_ref(), Some(&cut_off.id));
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::ReflectionFailed(_))),
        "the reflection must not fail"
    );

    let md = report::render(&h.store, &RoomId::new(ROOM), 1).unwrap();
    assert!(
        md.contains("- token budget escalations: 1 (mock/mock-1 1, still cut off 0)"),
        "{md}"
    );

    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn a_reflection_still_cut_off_at_the_larger_budget_fails_without_more_attempts() {
    const ROOM: &str = "room-token-budget-cut-off";
    let h = Harness::new("token_budget_cut_off");
    let ev = run_day(&h, ROOM, "token_budget_cut_off").await;

    let reflects = moderator_reflects(&ev);
    let budgets: Vec<_> = reflects
        .iter()
        .map(|(_, r)| r.body["max_tokens"].clone())
        .collect();
    assert_eq!(
        budgets,
        [serde_json::json!(2048), serde_json::json!(4096)],
        "no correction at the small budget after a cut-off reply"
    );
    let failed: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ReflectionFailed(f) => Some(f),
            _ => None,
        })
        .collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].persona_id.as_str(), "moderator");
    assert!(failed[0].reason.contains("cut off"), "{}", failed[0].reason);

    let md = report::render(&h.store, &RoomId::new(ROOM), 1).unwrap();
    assert!(md.contains("- reflect: 1 (moderator)"), "{md}");
    assert!(
        md.contains("- token budget escalations: 1 (mock/mock-1 1, still cut off 1)"),
        "{md}"
    );
    h.assert_replay_equal();
}

// Review of PR #12: output priced so the reservations are about
// max_tokens × $1/k. The cut-off 2048-token reflect fits the $5 room day
// and bills ≈ $2.05; its 4096-token escalation (≈ $4.10 on top) does not.
const PRICEY_OUTPUT: &str = r#"{"models": [{"provider": "mock", "model": "mock-1",
    "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 1000.0, "verified": false}],
    "search": [{"provider": "brave", "usd_per_call": 0.005, "verified": false}]}"#;

#[tokio::test]
async fn an_escalation_over_the_cap_fails_the_reflection_without_pausing_the_room() {
    const ROOM: &str = "room-token-budget-clamped";
    let h = Harness::new("token_budget_clamped");
    let cfg = room_e2e::mock_config_caps(
        "[world]\npopulation = 3\nrounds_per_day = 1\nroom_cap = 1\n\
         cost_pressure_usd_per_day = 5.0\n",
        75.0,
        12.0,
        5.0,
    );
    let kill = h.kill_switch();
    let router = room_e2e::mock_router_priced(
        &cfg,
        Arc::new(h.mock("token_budget_cut_off")),
        kill.clone(),
        None,
        PRICEY_OUTPUT,
    );
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    let outcome = engine.run(Some(1)).await.unwrap();
    drop(engine);
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    assert_eq!(outcome, DayOutcome::Completed);

    let reflects = moderator_reflects(&ev);
    assert_eq!(reflects.len(), 1, "the escalation was sent past the cap");
    assert!(
        ev.iter()
            .any(|e| matches!(e.body, EventKind::BudgetClamped(_))),
        "the refused escalation is recorded"
    );
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::RoomPaused(_))),
        "the room must not pause"
    );
    let failed: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ReflectionFailed(f) => Some(f),
            _ => None,
        })
        .collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].persona_id.as_str(), "moderator");
    assert!(failed[0].reason.contains("cut off"), "{}", failed[0].reason);
    h.assert_replay_equal();
}
