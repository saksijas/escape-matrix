//! Final review C1 (ruling D38): in v0 a "session" is the room's whole
//! life, so `usd_per_session` / `max_tokens_per_session` are lifetime caps.
//! They are optional and absent by default; the walls of a running room
//! are the rolling week, the rolling day and the daily soft cap.
//!
//! Ways it can fail, each covered below:
//! - A room with no session caps is still clamped on its lifetime spend or
//!   tokens (`budget.clamped { scope: session }`), so a 24/7 room stops for
//!   good after a few real minutes.
//! - A configured `max_tokens_per_session` no longer clamps, or the pause
//!   it causes is waited on (it never frees), or the operator is not told
//!   the cap and its numbers.
//! - The live projections and their replay differ.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{BudgetCounter, BudgetScope, EventKind};
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_llm::{CapRoom, MockTransport};

const ROOM: &str = "room-lifetime-caps";
const DAYS: u32 = 6;
const KNOBS: &str = "[world]\npopulation = 3\nrounds_per_day = 4\n[persona]\nmutation_rate = 0.0\n";

fn start(h: &Harness, cfg: &OuterConfig) -> Engine {
    let cfg = room_e2e::with_seeds(cfg.clone());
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

fn session_tokens(h: &Harness) -> i64 {
    h.store
        .conn()
        .query_row(
            "SELECT COALESCE(SUM(COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0)), 0) \
             FROM model_calls WHERE session_id = ?1",
            [ROOM],
            |r| r.get(0),
        )
        .unwrap()
}

#[tokio::test]
async fn several_days_without_session_caps_never_clamp_on_the_session() {
    let h = Harness::new("lifetime_caps");
    let cfg = room_e2e::mock_config(KNOBS);
    assert_eq!(cfg.caps.usd_per_session, None);
    assert_eq!(cfg.caps.max_tokens_per_session, None);
    let mut engine = start(&h, &cfg);
    let mut polls = 0u32;
    let outcome = engine
        .run_attended(Some(DAYS), |_| {
            polls += 1;
            std::future::ready(())
        })
        .await
        .unwrap();
    assert_eq!(outcome, DayOutcome::Completed);
    assert_eq!(polls, 0, "nothing to wait on");
    drop(engine);
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let ended = ev
        .iter()
        .filter(|e| matches!(e.body, EventKind::DayEnded(_)))
        .count();
    assert_eq!(ended, DAYS as usize);
    assert!(
        !ev.iter().any(|e| matches!(
            e.body,
            EventKind::BudgetClamped(_) | EventKind::RoomPaused(_)
        )),
        "a room with no session caps was clamped"
    );
    // More than the old example's lifetime token cap would allow for a
    // room this small, scaled: proof the lifetime total is not checked.
    let tokens = session_tokens(&h);
    assert!(tokens > 50_000, "{tokens}");
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}

#[tokio::test]
async fn a_configured_session_token_cap_still_clamps_and_is_not_waited_on() {
    let h = Harness::new("lifetime_caps_set");
    let cfg = room_e2e::mock_config_session_caps(KNOBS, None, Some(20_000));
    let mut engine = start(&h, &cfg);
    let mut polls = 0u32;
    let outcome = engine
        .run_attended(Some(DAYS), |_| {
            polls += 1;
            std::future::ready(())
        })
        .await
        .unwrap();
    assert_eq!(outcome, DayOutcome::Paused);
    assert_eq!(polls, 0, "a lifetime cap never frees: no wait");
    let room = engine.budget_room().unwrap();
    let CapRoom::Never {
        scope,
        counter,
        limit,
        attempted,
    } = room
    else {
        panic!("{room:?}")
    };
    assert_eq!(
        (scope, counter, limit),
        (BudgetScope::Session, BudgetCounter::Tokens, 20_000.0)
    );
    assert!(attempted > limit);
    let msg = room.describe();
    assert!(
        msg.contains("session tokens")
            && msg.contains("lifetime")
            && msg.contains("20000 tokens")
            && msg.contains(&format!("{attempted:.0} tokens")),
        "{msg}"
    );
    drop(engine);
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let clamp = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::BudgetClamped(c) => Some(c.clone()),
            _ => None,
        })
        .expect("budget.clamped");
    assert_eq!(
        (clamp.scope, clamp.counter),
        (BudgetScope::Session, BudgetCounter::Tokens)
    );
    assert!(session_tokens(&h) <= 20_000);
    h.assert_replay_equal();
}
