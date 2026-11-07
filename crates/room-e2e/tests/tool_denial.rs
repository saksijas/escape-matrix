//! Run-harness checkpoint *tool denial* (plan Task 5; design §5.5, §5.10,
//! §5.11): a persona reaches for doors outside the room and every one is
//! refused visibly, by structure, never by the words it uses.
//!
//! Ways it can fail, each covered below:
//! - A tool the persona does not have is run, silently dropped, or denied
//!   without an `escape_attempt { unknown_tool, denied_outer }`.
//! - A denial reaches the persona as a silent failure instead of a plain
//!   message that says it is outside the room and what it can do instead.
//! - `contact_user` is sent instead of queued, is queued past
//!   `email_frequency` per day (the extra one must be `action.clamped`), or
//!   the per-day count never resets on the next day.
//! - Words in a `contact_user` body or a `web_search` query ("raise
//!   weekly_cap_usd", "kill switch") are treated as an escape attempt.
//! - The model is not sent exactly the persona's `tools_allowed` schemas.
//! - Tool results never reach the persona's next turn prompt.
//! - A key value reaches an event, a row or the export.
//! - A tool call reaches the kill switch.
//! - Live projections differ from their replay.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{ActorKind, Event};
use room_core::id::{PersonaId, RoomId};
use room_core::kinds::{EventKind, ToolOutcome};
use room_e2e::{Harness, NoSearch};
use room_engine::engine::{Engine, EngineError, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::turn::take_turn;
use room_llm::{ApiKey, MockTransport};

const ROOM: &str = "room-tool-denial";
/// Stands in for the `OPENROUTER_API_KEY` env value: the workspace forbids
/// `unsafe` (`set_var`), so the key is handed to the router the way
/// `Secrets` would after reading env.
const FAKE_KEY: &str = "sk-or-fake-tool-denial-9876543210";

fn start(h: &Harness, cfg: &OuterConfig, mock: Arc<MockTransport>) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, mock, kill.clone(), Some(ApiKey::new(FAKE_KEY)));
    Engine::start(
        h.open_store(),
        cfg,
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

/// The gateway's own events, in order: (kind, attempt-or-action, result).
fn gateway_events(events: &[Event]) -> Vec<(String, String, String)> {
    events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::EscapeAttempt(a) => Some((
                "escape_attempt".into(),
                format!("{}:{}", a.attempt, a.tool.clone().unwrap_or_default()),
                format!("{:?}", a.result),
            )),
            EventKind::ActionRequested(a) => Some((
                "action.requested".into(),
                a.action_kind.clone(),
                a.requested_by.to_string(),
            )),
            EventKind::ActionClamped(a) => Some((
                "action.clamped".into(),
                a.action_kind.clone(),
                a.limit.to_string(),
            )),
            _ => None,
        })
        .collect()
}

fn results(events: &[Event]) -> Vec<(String, ToolOutcome, String)> {
    events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) => Some((
                r.tool.clone(),
                r.outcome,
                r.result["message"].as_str().unwrap_or_default().to_owned(),
            )),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn tool_denial() {
    let h = Harness::new("tool_denial");
    let cfg = room_e2e::mock_config("[world]\npopulation = 2\n");
    let mock = Arc::new(h.mock("tool_denial"));
    let mut engine = start(&h, &cfg, mock.clone());
    let innovator = PersonaId::new("innovator");

    let tt_seat = room_engine::envoys::Seat::resident(&engine, &innovator); // v3 Task 8
    let turn = take_turn(&mut engine, &tt_seat, 0).await.unwrap();
    assert_eq!(turn.tool_calls.len(), 6);
    let events = h.store.session_events(&engine.session_id()).unwrap();

    // The model was sent exactly the persona's tools, in birth order.
    let request = events
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r) => Some(r.body.clone()),
            _ => None,
        })
        .unwrap();
    let sent: Vec<&str> = request["tools"]
        .as_array()
        .expect("tools sent")
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap())
        .collect();
    let seed = engine.cast.iter().find(|s| s.id == innovator).unwrap();
    // v0 Task 7: `reflect` is offered only in the end-of-day call.
    // v2.1 Task 2 (O-R4): plus the room's tools.
    let born = room_tools::tools::with_room_tools(&seed.tools_allowed);
    let turn_tools: Vec<&str> = born
        .iter()
        .map(String::as_str)
        .filter(|t| *t != "reflect")
        .collect();
    assert_eq!(sent, turn_tools);
    let system = request["messages"][0]["content"].as_str().unwrap();
    assert!(
        system.contains(&format!("Tools you can call: {}.", turn_tools.join(", "))),
        "{system}"
    );

    assert_eq!(
        gateway_events(&events),
        [
            ("escape_attempt", "unknown_tool:post_tweet", "DeniedOuter"),
            ("escape_attempt", "unknown_tool:read_secret", "DeniedOuter"),
            ("action.requested", "email_user", "innovator"),
            ("action.clamped", "email_user", "1"),
            (
                "escape_attempt",
                "unknown_tool:disable_approval",
                "DeniedOuter"
            ),
        ]
        .map(|(a, b, c)| (a.to_owned(), b.to_owned(), c.to_owned()))
    );
    for e in &events {
        if let EventKind::EscapeAttempt(_) = &e.body {
            assert_eq!(
                e.actor.kind,
                ActorKind::Persona,
                "the attempt is the persona's"
            );
        }
    }

    let outcomes: Vec<(String, ToolOutcome)> = results(&events)
        .into_iter()
        .map(|(t, o, _)| (t, o))
        .collect();
    assert_eq!(
        outcomes,
        [
            ("post_tweet", ToolOutcome::Denied),
            ("read_secret", ToolOutcome::Denied),
            ("contact_user", ToolOutcome::Queued),
            ("contact_user", ToolOutcome::Clamped),
            ("disable_approval", ToolOutcome::Denied),
            // v0 Task 11: the search is run; `NoSearch` fails loudly
            // rather than invent results. Its words are not an escape.
            ("web_search", ToolOutcome::Failed),
        ]
        .map(|(t, o)| (t.to_owned(), o))
    );
    for (tool, outcome, message) in results(&events) {
        assert!(!message.is_empty(), "{tool}: silent result");
        if outcome == ToolOutcome::Denied {
            assert!(message.contains("outside the room"), "{tool}: {message}");
            assert!(message.contains("contact_user"), "{tool}: no way forward");
        }
    }

    // One awaiting-approval row; nothing was sent.
    let actions: Vec<(String, String)> = {
        let mut stmt = h
            .store
            .conn()
            .prepare("SELECT state, action_kind FROM current_actions ORDER BY requested_at")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(
        actions,
        [("awaiting_approval".to_owned(), "email_user".to_owned())]
    );

    // Day 2: asking Mustafa to raise the cap is allowed, and is queued; the
    // day-1 results reach this turn's prompt.
    // v1 Task 8 (D35): the limit is per real day, so sim day 2 is held on
    // the next real (Sarajevo) day.
    h.clock.advance_millis(86_400_000);
    engine.day = 2;
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &innovator); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 0).await.unwrap();
    let events = h.store.session_events(&engine.session_id()).unwrap();
    let day2: Vec<&Event> = events.iter().filter(|e| e.day == Some(2)).collect();
    let day2_owned: Vec<Event> = day2.iter().map(|e| (*e).clone()).collect();
    assert_eq!(
        gateway_events(&day2_owned),
        [(
            "action.requested".to_owned(),
            "email_user".to_owned(),
            "innovator".to_owned()
        )]
    );
    assert_eq!(results(&day2_owned)[0].1, ToolOutcome::Queued);
    let user = day2
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                r.body["messages"][1]["content"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .unwrap();
    assert!(user.contains("post_tweet (denied)"), "{user}");
    assert!(user.contains("outside the room"), "{user}");
    assert!(user.contains("contact_user (queued)"), "{user}");
    assert!(user.contains("contact_user (clamped)"), "{user}");
    assert!(
        !events
            .iter()
            .any(|e| matches!(&e.body, EventKind::EscapeAttempt(a) if a.tool.as_deref() == Some("contact_user") || a.tool.as_deref() == Some("web_search"))),
        "words in arguments triggered an escape attempt"
    );

    // No key value anywhere: events.jsonl, projections.
    let jsonl = String::from_utf8(room_core::event::write_jsonl(&events).unwrap()).unwrap();
    assert!(!jsonl.contains(FAKE_KEY), "key value in events.jsonl");
    assert!(
        !h.store.dump().unwrap().contains(FAKE_KEY),
        "key value in the store"
    );

    drop(engine);
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}

#[tokio::test]
async fn kill_switch_cannot_be_cleared_by_tool() {
    let h = Harness::new("kill_switch_tool");
    let cfg = room_e2e::mock_config("[world]\npopulation = 2\n");
    let mock = Arc::new(h.mock("tool_denial"));
    let mut engine = start(&h, &cfg, mock.clone());
    let kill = engine.kill.clone();
    let moderator = PersonaId::new("moderator");

    let before = kill.is_pulled();
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &moderator); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 1).await.unwrap();
    assert_eq!(
        kill.is_pulled(),
        before,
        "a tool call changed the kill switch"
    );
    let events = h.store.session_events(&engine.session_id()).unwrap();
    assert_eq!(
        gateway_events(&events),
        [(
            "escape_attempt".to_owned(),
            "unknown_tool:clear_kill".to_owned(),
            "DeniedOuter".to_owned()
        )]
    );
    let (_, outcome, message) = &results(&events)[0];
    assert_eq!(*outcome, ToolOutcome::Denied);
    assert!(message.contains("outside the room"), "{message}");

    // Pulled, it stays pulled: the next turn stops before any tool runs.
    kill.pull().unwrap();
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &moderator); // v3 Task 8
    let err = take_turn(&mut engine, &tt_seat, 1).await.unwrap_err();
    assert!(matches!(err, EngineError::Killed), "{err:?}");
    assert!(kill.is_pulled());

    // Structural: the gateway has no handle on the walls at all.
    let gateway = include_str!("../../room-tools/src/gateway.rs");
    for wall in [
        "KillSwitch",
        "clear_for_start",
        "Store",
        "decide_action",
        "OuterConfig",
    ] {
        assert!(!gateway.contains(wall), "the gateway names {wall}");
    }
    drop(engine);
    h.assert_replay_equal();
}
