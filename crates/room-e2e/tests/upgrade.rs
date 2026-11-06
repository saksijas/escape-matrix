//! v1 Task 1: the v0 fixture for `room upgrade` (R2).
//!
//! `generate_v0_fixture` runs on the v0 schema (user_version 1) and writes
//! `tests/e2e/fixtures/v0_mid_day/{room.db,events.jsonl}`: a two-persona
//! room (rng seed 7, two rounds a day) whose day 1 completes and whose day 2
//! crashes at round 2 (fixture `v0_mid_day.mock.json` answers every day-2
//! round-2 call with HTTP 400, which is not retried). The room is cut
//! mid-day: `day.started` 2 without `day.ended` 2.
//!
//! It is `#[ignore]`d: run it only on v0 code, with
//! `cargo test -p room-e2e --test upgrade -- --ignored generate_v0_fixture`.

use std::sync::Arc;

use room_core::event::write_jsonl;
use room_core::id::RoomId;
use room_e2e::{Harness, NoSearch};
use room_engine::engine::{Engine, EngineError, RoomSetup};
use room_engine::personas::load_seeds;

const ROOM: &str = "room-v0";
const KNOBS: &str = "[world]\npopulation = 2\nrounds_per_day = 2\n";

#[tokio::test]
#[ignore = "writes the committed v0 fixture; run only on v0 code"]
async fn generate_v0_fixture() {
    let h = Harness::new("v0_fixture");
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(KNOBS));
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("v0_mid_day")), kill.clone(), None);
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
    let crashed = engine.run(Some(2)).await;
    assert!(
        matches!(crashed, Err(EngineError::Router(_))),
        "{crashed:?}"
    );
    drop(engine);

    let user_version: i64 = h
        .store
        .conn()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(user_version, 1, "the generator must run on the v0 schema");
    let out = room_e2e::fixture_path("v0_mid_day");
    std::fs::create_dir_all(&out).unwrap();
    let events = h.store.events(None).unwrap();
    std::fs::write(out.join("events.jsonl"), write_jsonl(&events).unwrap()).unwrap();
    h.store
        .conn()
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    std::fs::copy(h.dir.path().join("room.db"), out.join("room.db")).unwrap();
}
