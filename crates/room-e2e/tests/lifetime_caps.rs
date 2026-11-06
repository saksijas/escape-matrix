//! Final review C1 (ruling D38): in v0 a "session" is the room's whole
//! life, so lifetime caps on it would stop a 24/7 room for good. v1 Task 2
//! (D34) drops them (`usd_per_session`, `max_tokens_per_session`); the
//! walls of a running room are the rolling week and day (shared) and its
//! rolling per-room day caps. A permanent wall (an estimate over a cap by
//! itself) is covered by `two_rooms_budget.rs`.
//!
//! Ways it can fail, each covered below:
//! - A room is still clamped on its lifetime spend or tokens
//!   (`budget.clamped { scope: session }`), so a 24/7 room stops for good
//!   after a few real minutes.
//! - The live projections and their replay differ.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::EventKind;
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_llm::MockTransport;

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
