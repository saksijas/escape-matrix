//! v1 Task 1: `room upgrade` of a v0 `room.db` by replay (D33, R2, R3;
//! Review Focus 3).
//!
//! The fixture `tests/e2e/fixtures/v0_mid_day/{room.db,events.jsonl}` was
//! written by the v0 code itself (schema user_version 1), at commit 085a85a,
//! by the ignored test `generate_v0_fixture` of this file as it stood there
//! (`git show 085a85a:crates/room-e2e/tests/upgrade.rs`): a two-persona
//! room `room-v0` (rng seed 7, two rounds a day, mock
//! `v0_mid_day.mock.json`) whose day 1 completes and whose day 2 crashes at
//! round 2 (HTTP 400, not retried). It cannot be regenerated on this code:
//! the store now creates the v1 schema.
//!
//! Ways it can fail, each covered below:
//! - The v1 store opens a v0 DB as if it were current (or migrates it in
//!   place, writing to the old file) instead of refusing with a message
//!   that names `room upgrade`.
//! - The upgrade writes to the old file, overwrites an existing target, or
//!   upgrades a DB that is not v0.
//! - The replayed log differs from the v0 log (a seq, id, ts or body
//!   changed), or a projection differs from the v0 one.
//! - No upgrade marker is recorded, it is not the operator's, or it does not
//!   survive a replay of the new DB.
//! - The upgraded room does not continue its open day where v0 stopped
//!   (day 2 restarted, round-1 turns spoken again, or a new day begun).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use room_core::event::{ActorKind, Event, read_jsonl, write_jsonl};
use room_core::id::{RoomId, SeqIdGen, SessionId};
use room_core::kinds::EventKind;
use room_core::time::{FakeClock, Timestamp};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::Engine;
use room_store::{Store, StoreError};

const ROOM: &str = "room-v0";
const KNOBS: &str = "[world]\npopulation = 2\nrounds_per_day = 2\n";

fn fixture_dir() -> PathBuf {
    room_e2e::fixture_path("v0_mid_day")
}

fn fixture_events() -> Vec<Event> {
    read_jsonl(&std::fs::read(fixture_dir().join("events.jsonl")).unwrap()).unwrap()
}

/// A private copy of the v0 fixture DB (opening the committed file, even
/// read-only, may leave WAL side files next to it).
fn v0_copy(dir: &Path) -> PathBuf {
    let path = dir.join("v0.db");
    std::fs::copy(fixture_dir().join("room.db"), &path).unwrap();
    path
}

fn test_clock_ids() -> (Arc<FakeClock>, Arc<SeqIdGen>) {
    let start = Timestamp::parse_rfc3339(room_e2e::START).unwrap();
    (
        Arc::new(FakeClock::new(start, room_e2e::STEP_MS)),
        Arc::new(SeqIdGen::new()),
    )
}

#[test]
fn v0_db_needs_upgrade() {
    let tmp = tempfile::tempdir().unwrap();
    let v0 = v0_copy(tmp.path());
    let before = std::fs::read(&v0).unwrap();
    let (clock, ids) = test_clock_ids();
    let err = Store::open(&v0, clock, ids)
        .err()
        .expect("a v0 DB is refused");
    assert!(
        matches!(err, StoreError::NeedsUpgrade { found: 1 }),
        "{err:?}"
    );
    assert!(err.to_string().contains("room upgrade"), "{err}");
    assert_eq!(std::fs::read(&v0).unwrap(), before, "the v0 file changed");
}

#[test]
fn upgrade_refuses_existing_target() {
    let tmp = tempfile::tempdir().unwrap();
    let v0 = v0_copy(tmp.path());
    let before = std::fs::read(&v0).unwrap();
    let target = tmp.path().join("taken.db");
    std::fs::write(&target, b"not mine").unwrap();
    let (clock, ids) = test_clock_ids();
    let err = room_store::upgrade(&v0, &target, clock.clone(), ids.clone())
        .err()
        .expect("an existing target is refused");
    assert!(matches!(err, StoreError::Refused(_)), "{err:?}");
    assert_eq!(std::fs::read(&target).unwrap(), b"not mine");
    // Into itself: refused, untouched.
    let err = room_store::upgrade(&v0, &v0, clock.clone(), ids.clone())
        .err()
        .expect("upgrading into the source is refused");
    assert!(matches!(err, StoreError::Refused(_)), "{err:?}");
    assert_eq!(std::fs::read(&v0).unwrap(), before);
    // A DB that is already current is not v0: refused, nothing created.
    let fresh = tmp.path().join("fresh.db");
    drop(Store::open(&fresh, clock.clone(), ids.clone()).unwrap());
    let out = tmp.path().join("out.db");
    let err = room_store::upgrade(&fresh, &out, clock, ids)
        .err()
        .expect("a current DB is not upgraded");
    assert!(matches!(err, StoreError::Refused(_)), "{err:?}");
    assert!(!out.exists());
}

#[tokio::test]
async fn upgrade_preserves_mid_day_resume() {
    let src = tempfile::tempdir().unwrap();
    let v0 = v0_copy(src.path());
    let before = std::fs::read(&v0).unwrap();
    let v0_events = fixture_events();
    let h = Harness::upgraded("upgrade_preserves_mid_day_resume", &v0, &v0_events);
    assert_eq!(std::fs::read(&v0).unwrap(), before, "the v0 file changed");

    // The log is v0's, event for event, then the operator's marker.
    let all = h.store.events(None).unwrap();
    let n = v0_events.len();
    assert_eq!(all.len(), n + 1);
    assert_eq!(
        write_jsonl(&all[..n]).unwrap(),
        std::fs::read(fixture_dir().join("events.jsonl")).unwrap()
    );
    let marker = &all[n];
    assert_eq!(marker.actor.kind, ActorKind::Operator);
    assert_eq!(marker.session_id, None);
    match &marker.body {
        EventKind::StoreUpgraded(u) => {
            assert_eq!(u.from_user_version, 1);
            assert_eq!(u.events_replayed, n as u64);
        }
        other => panic!("last event is {other:?}"),
    }
    let user_version: i64 = h
        .store
        .conn()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(i64::from(room_store::SCHEMA_VERSION), user_version); // v1 Task 2: 3
    h.assert_replay_equal();

    // The room continues day 2 at round 2, as v0 would have.
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(KNOBS));
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("ten_round_day")), kill.clone(), None);
    let mut engine = Engine::resume(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(ROOM),
    )
    .unwrap();
    assert_eq!((engine.day, engine.round), (2, 2));
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let count = |f: &dyn Fn(&Event) -> bool| ev.iter().filter(|e| f(e)).count();
    assert_eq!(
        count(&|e| matches!(&e.body, EventKind::DayStarted(d) if d.day == 2)),
        1,
        "day 2 is not started again"
    );
    assert_eq!(
        count(&|e| matches!(&e.body, EventKind::DayEnded(d) if d.day == 2)),
        1
    );
    for round in [1, 2] {
        assert_eq!(
            count(&|e| e.round == Some(round)
                && e.day == Some(2)
                && matches!(e.body, EventKind::TurnSpoken(_))),
            2,
            "day 2 round {round}: each persona speaks once"
        );
    }
    assert_eq!(
        count(&|e| matches!(&e.body, EventKind::DayStarted(d) if d.day == 3)),
        0
    );
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}

// Final whole-branch review M1: `store.upgraded` names no room, so a
// per-room `events.jsonl` alone dropped it, and a DB rebuilt from the
// exports lost the R3 marker (v0-era approvals sendable again). The
// room-less events go to `exports/_shared/events.jsonl`, which the
// export-based rebuild (`room replay --from`) reads beside the room's.
#[test]
fn an_upgraded_db_rebuilt_from_its_exports_keeps_the_marker() {
    let src = tempfile::tempdir().unwrap();
    let v0 = v0_copy(src.path());
    let h = Harness::upgraded("upgrade_rebuilt_from_exports", &v0, &fixture_events());
    let marker = h.store.upgrade_marker_seq().unwrap().expect("marker");

    let out = h.dir.path().join("exports");
    let dirs = room_engine::export::write_all(&h.store, &out).unwrap();
    let room_dir = dirs
        .iter()
        .find(|d| d.ends_with(ROOM))
        .expect("the room's bundle");
    let shared = room_dir
        .parent()
        .unwrap()
        .join(room_engine::export::SHARED_DIR)
        .join("events.jsonl");
    assert!(shared.is_file(), "no shared events.jsonl");

    let events = room_engine::export::read_exported(&room_dir.join("events.jsonl")).unwrap();
    assert!(
        events.iter().any(|e| e.seq == marker),
        "the marker is not in the export-based rebuild's events"
    );
    let rebuilt = room_store::rebuild(&events, None).unwrap();
    assert_eq!(rebuilt.upgrade_marker_seq().unwrap(), Some(marker));
    // The rebuilt DB is the live one (this DB has one room).
    assert_eq!(rebuilt.dump().unwrap(), h.store.dump().unwrap());
}
