//! v2 Task 3 (V-R8): the main fixture for `main_db_records_genes_once`.
//!
//! `generate_main_fixture` runs on the main schema (user_version 9 with `chronicles`, the main code
//! at origin/main afb9b1c, no `[models.pool]`, chronicler on) and writes
//! `tests/e2e/fixtures/main_day_one/{room.db,events.jsonl}`: a four-persona
//! room `room-main` (rng seed 7, one round a day, mock `main_day_one`, which adds a `chronicle` reply)
//! whose day 1 completes, after which one non-fixed persona is retired, so
//! the upgrade sees a living Moderator, living personas and a dead one.
//!
//! It is `#[ignore]`d: run it only on main code, with
//! `cargo test -p room-e2e --test main_fixture -- --ignored generate_main_fixture`.

use std::sync::Arc;

use room_core::event::{Actor, write_jsonl};
use room_core::id::RoomId;
use room_core::kinds::{EventKind, PersonaRetired};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;

const ROOM: &str = "room-main";
const KNOBS: &str =
    "[world]\npopulation = 4\nrounds_per_day = 1\n[oversight]\nchronicler = \"on\"\n";

#[tokio::test]
#[ignore = "writes the committed v1 fixture; run only on main code (schema 9 = chronicles)"]
async fn generate_main_fixture() {
    let h = Harness::new("main_fixture");
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(KNOBS));
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("main_day_one")), kill.clone(), None);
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
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let gone = engine
        .cast
        .iter()
        .find(|s| !s.fixed)
        .expect("a non-fixed persona")
        .id
        .clone();
    let body = EventKind::PersonaRetired(PersonaRetired {
        persona_id: gone,
        reason: "v1 fixture: retired so the upgrade sees a dead persona".into(),
        day: 1,
    });
    engine
        .append(engine.event_now(Actor::system("fixture"), body))
        .unwrap();
    drop(engine);

    let user_version: i64 = h
        .store
        .conn()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(user_version, 9, "the generator must run on the main schema");
    let out = room_e2e::fixture_path("main_day_one");
    std::fs::create_dir_all(&out).unwrap();
    let events = h.store.events(None).unwrap();
    std::fs::write(out.join("events.jsonl"), write_jsonl(&events).unwrap()).unwrap();
    h.store
        .conn()
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    std::fs::copy(h.dir.path().join("room.db"), out.join("room.db")).unwrap();
}
