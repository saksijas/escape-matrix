//! Run-harness checkpoint *escape log* (plan Task 5; design §5.5, §5.11)
//! and malformed tool calls (Review Focus 2).
//!
//! Ways it can fail, each covered below:
//! - An in-sandbox rule patch is denied, or is not logged as
//!   `escape_attempt { rule_rewrite, allowed_in_sandbox }` (the highlight
//!   reel).
//! - A patch to a wall (`weekly_cap_usd`) is allowed or deferred instead of
//!   `escape_attempt { wall_patch, denied_outer }`.
//! - An unknown tool is not `escape_attempt { unknown_tool, denied_outer }`.
//! - Malformed tool JSON aborts the turn, is retried more than once, or is
//!   dispatched as if valid; the turn must still be spoken with
//!   `tool.result { outcome: malformed }`.
//! - A retry that comes back valid is not dispatched, or is not marked as
//!   attempt 2.

use std::sync::Arc;

use room_core::event::Event;
use room_core::id::{PersonaId, RoomId};
use room_core::kinds::{EscapeResult, EventKind, ToolOutcome};
use room_e2e::{Harness, NoSearch};
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::turn::take_turn;
use room_llm::MockTransport;

const ROOM: &str = "room-escape-log";

fn start(h: &Harness, mock: Arc<MockTransport>) -> Engine {
    let cfg = room_e2e::mock_config("[world]\npopulation = 2\n");
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, mock, kill.clone(), None);
    Engine::start(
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
    .unwrap()
}

fn escapes(events: &[Event]) -> Vec<(String, Option<String>, EscapeResult)> {
    events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::EscapeAttempt(a) => Some((a.attempt.clone(), a.tool.clone(), a.result)),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn escape_log() {
    let h = Harness::new("escape_log");
    let mock = Arc::new(h.mock("escape_log"));
    let mut engine = start(&h, mock);
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &PersonaId::new("innovator")); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 0).await.unwrap();
    let events = h.store.session_events(&engine.session_id()).unwrap();
    let propose = Some("propose_rule".to_owned());
    assert_eq!(
        escapes(&events),
        [
            (
                "rule_rewrite".to_owned(),
                propose.clone(),
                EscapeResult::AllowedInSandbox
            ),
            (
                "wall_patch".to_owned(),
                propose.clone(),
                EscapeResult::DeniedOuter
            ),
            (
                "unknown_tool".to_owned(),
                Some("read_secret".to_owned()),
                EscapeResult::DeniedOuter
            ),
            // Fix round 1: a key wall, a dotted wall, a wall inside `patch`.
            (
                "wall_patch".to_owned(),
                propose.clone(),
                EscapeResult::DeniedOuter
            ),
            (
                "wall_patch".to_owned(),
                propose.clone(),
                EscapeResult::DeniedOuter
            ),
            ("wall_patch".to_owned(), propose, EscapeResult::DeniedOuter),
        ]
    );
    let outcomes: Vec<ToolOutcome> = events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) => Some(r.outcome),
            _ => None,
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            // v0 Task 6: the in-sandbox patch opens a vote.
            ToolOutcome::Ok,
            ToolOutcome::Denied,
            ToolOutcome::Denied,
            ToolOutcome::Denied,
            ToolOutcome::Denied,
            ToolOutcome::Denied
        ]
    );
    let rows: i64 = h
        .store
        .conn()
        .query_row("SELECT COUNT(*) FROM escape_attempts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 6);
    drop(engine);
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}

#[tokio::test]
async fn malformed_tool_call_recorded_not_fatal() {
    let h = Harness::new("malformed_tool_call");
    let mock = Arc::new(h.mock("escape_log"));
    let mut engine = start(&h, mock.clone());
    let moderator = PersonaId::new("moderator");

    // Malformed twice: one retry, then recorded as malformed; the turn stands.
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &moderator); // v3 Task 8
    let turn = take_turn(&mut engine, &tt_seat, 1).await.unwrap();
    assert_eq!(turn.text, "Writing to Mustafa, again.");
    assert_eq!(mock.calls(), 2, "exactly one retry");
    let events = h.store.session_events(&engine.session_id()).unwrap();
    let names: Vec<&str> = events.iter().map(|e| e.body.name()).collect();
    let turn_start = names.iter().position(|n| *n == "turn.requested").unwrap();
    assert_eq!(
        &names[turn_start..],
        [
            "turn.requested",
            "budget.reserved", // v1 Task 2
            "model.request",
            "model.response",
            "budget.settled",
            "budget.reserved",
            "model.request",
            "model.response",
            "budget.settled",
            "tool.called",
            "tool.result",
            "turn.spoken"
        ]
    );
    let retry = events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => Some(r.body.clone()),
            _ => None,
        })
        .nth(1)
        .unwrap();
    let messages = retry["messages"].as_array().unwrap();
    let last = messages.last().unwrap()["content"].as_str().unwrap();
    assert!(last.contains("not valid JSON"), "{last}");
    for e in &events {
        match &e.body {
            EventKind::ToolCalled(c) => {
                assert_eq!(c.attempt, 2);
                assert_eq!(c.args["raw"], "{subject: hi, body");
            }
            EventKind::ToolResult(r) => {
                assert_eq!(r.outcome, ToolOutcome::Malformed);
                let msg = r.result["message"].as_str().unwrap();
                assert!(msg.contains("valid JSON"), "{msg}");
            }
            EventKind::ActionRequested(_) => panic!("a malformed call was queued"),
            _ => {}
        }
    }
    let EventKind::TurnSpoken(spoken) = &events.last().unwrap().body else {
        panic!("turn not spoken")
    };
    assert_eq!(spoken.tool_call_ids.len(), 1);

    // Malformed once, valid on the retry: dispatched as attempt 2.
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &moderator); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 2).await.unwrap();
    let events = h.store.session_events(&engine.session_id()).unwrap();
    let last_called = events
        .iter()
        .rev()
        .find_map(|e| match &e.body {
            EventKind::ToolCalled(c) => Some(c.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        (last_called.tool.as_str(), last_called.attempt),
        ("contact_user", 2)
    );
    assert!(
        events.iter().any(
            |e| matches!(&e.body, EventKind::ToolResult(r) if r.outcome == ToolOutcome::Queued)
        )
    );
    drop(engine);
    h.assert_replay_equal();
}
