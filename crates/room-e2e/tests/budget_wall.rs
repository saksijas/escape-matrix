//! Run-harness checkpoint *budget wall* (design §5.5, plan Task 3).
//!
//! Ways it can fail, each covered below:
//! - A call goes out once recorded spend plus the estimate crosses the
//!   weekly cap (the third fixture reply is served).
//! - The clamp is not recorded as `budget.clamped { paused: true }` from
//!   the router, or the event log of the room drifts from the golden file.
//! - The live projections and their replay differ.

use std::sync::Arc;

use room_core::config::{Caps, ModelRef};
use room_core::event::Actor;
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{BudgetScope, EventKind};
use room_e2e::Harness;
use room_llm::*;
use room_tools::KillSwitch;

const ROOM: &str = "room-budget-wall";

fn router(h: &Harness, mock: Arc<MockTransport>) -> Router {
    let prices = PriceTable::from_json(
        r#"{"models": [{"provider": "mock", "model": "mock-1", "input_per_mtok": 1.0,
            "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false}]}"#,
    )
    .unwrap();
    Router::new(
        RouterConfig {
            caps: Caps {
                weekly_usd_cap: 1.0,
                usd_per_day: 1.0,
                usd_per_room_day: 1.0,
                max_tokens_per_call: 256,
                search_calls_per_hour: 20,
                search_calls_per_month: None,
            },
            roles: [(
                "persona".to_owned(),
                ModelRef {
                    provider: "mock".into(),
                    model: "mock-1".into(),
                    reasoning: None,
                },
            )]
            .into(),
            embeddings: None,
            kill: Arc::new(KillSwitch::new(h.dir.path().join("KILL"))),
        },
        prices,
        [(
            "mock".to_owned(),
            Backend {
                adapter: Arc::new(OpenAiCompatible),
                transport: mock,
                base_url: "mock://budget_wall".into(),
                key: None,
            },
        )]
        .into(),
    )
}

fn ctx(round: u32) -> CallContext {
    CallContext {
        actor: Actor::persona("skeptic", 1),
        session_id: Some(SessionId::new(ROOM)),
        group_id: None,
        turn_id: None,
        caused_by: None,
        persona: Some(PersonaId::new("skeptic")),
        day: 1,
        round,
        slot: 0,
        kind: CallKind::Turn,
    }
}

fn request() -> ChatRequest {
    ChatRequest {
        system: "You are Skeptic.".into(),
        messages: vec![Message {
            role: Role::User,
            content: "Day 1. Speak.".into(),
        }],
        tools: vec![],
        max_tokens: 256,
        temperature: None,
        tool_choice: None,
    }
}

#[tokio::test]
async fn budget_wall() {
    let h = Harness::new("budget_wall");
    let mock = Arc::new(h.mock("budget_wall"));
    let router = router(&h, mock.clone());
    // v1 Task 2: the caps are the gate's, over a second connection.
    let gate = BudgetGate::new(
        h.shared_store(),
        GateCaps {
            weekly_usd_cap: 1.0,
            usd_per_day: 1.0,
            usd_per_room_day: 1.0,
            room_soft_usd_per_day: 1.0,
            split: false,
        },
    );

    for round in [1, 2] {
        router
            .chat(&gate, &ctx(round), "persona", request())
            .await
            .unwrap();
    }
    let err = router
        .chat(&gate, &ctx(3), "persona", request())
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            RouterError::Clamped {
                scope: BudgetScope::Week,
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(mock.calls(), 2, "the wall let a call out");
    let events = h.store.events(None).unwrap();
    let last = events.last().unwrap();
    assert_eq!(last.actor, Actor::system("router"));
    let EventKind::BudgetClamped(c) = &last.body else {
        panic!("{last:?}")
    };
    assert!(c.paused);
    assert!(c.attempted.get() > c.limit.get());

    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}
