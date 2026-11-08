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

// ---------------------------------------------------------------------------
// v2 Task 3 (design v2 §5.6, D51, D52; Review Focus 5): a v1 `room.db`
// becomes a v2 one.
//
// The fixture `tests/e2e/fixtures/v1_day_one/{room.db,events.jsonl}` was
// written by the v1 code (schema user_version 8, commit 2a3aa9e, no pool)
// with the ignored generator `crates/room-e2e/tests/v1_fixture.rs`: room
// `room-v1` (rng seed 7, four personas, one round a day), day 1 ended, then
// `video-desk` retired. From schema 2 on, `Store::open` migrates in place,
// so a v1 DB needs no `room upgrade`: open runs migrations 9 (main's
// chronicles) and 10 (the gene columns, NULL for every v1 persona), and
// the genes are recorded at the first start with a pool (D52), not at the
// migration.
//
// Ways it can fail, each covered below:
// - The migration rewrites or drops a v1 event, fills a gene, or records
//   anything; the v1 file itself is written.
// - No `persona.gene_recorded` at the first pooled start, one for a dead
//   persona, one for a persona that already has a gene, or a second one
//   on a later resume or day start.
// - A recorded gene is not the route the persona really ran on: the
//   `persona` route, but the `moderator` route for the Moderator.
// - A recorded gene is not read back as the gene (`Store::persona_gene`),
//   so a child of two pre-v2 parents redraws (`mutated`) instead of
//   inheriting one of their recorded genes (Task 2 minor m3).
// - A recorded gene outside the pool is not a fallback (D51), or the
//   fallback is recorded more than once.
// - Without a pool anything changes.
// - Live projections differ from their replay.
// ---------------------------------------------------------------------------

use room_core::config::{ModelRef, OuterConfig};
use room_core::event::{Actor, By, ByKind, Provenance};
use room_core::id::PersonaId;
use room_core::json::Finite;
use room_core::kinds::{
    BirthKind, ModelOrigin, PersonaGeneRecorded, PersonaModelFallback, RuleApplied,
    VitalityComputed,
};
use room_engine::birth;
use serde_json::{Value, json};

const V1_ROOM: &str = "room-v1";
const V1_PRICES: &str = r#"{"models": [
    {"provider": "mock", "model": "mock-1", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false},
    {"provider": "mock", "model": "mock-m", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false},
    {"provider": "mock", "model": "mock-a", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false}],
    "search": [{"provider": "brave", "usd_per_call": 0.005, "verified": false}]}"#;

fn v1_dir() -> PathBuf {
    room_e2e::fixture_path("v1_day_one")
}

fn v1_events() -> Vec<Event> {
    read_jsonl(&std::fs::read(v1_dir().join("events.jsonl")).unwrap()).unwrap()
}

fn v1_copy(dir: &Path) -> PathBuf {
    let path = dir.join("v1.db");
    std::fs::copy(v1_dir().join("room.db"), &path).unwrap();
    path
}

fn mock_model(name: &str) -> ModelRef {
    ModelRef {
        provider: "mock".into(),
        model: name.into(),
        reasoning: None,
    }
}

/// The live room.toml of the first v2 start: a pool of `mock-1` (the v1
/// persona route) and `mock-a`; the Moderator's route is `mock-m`, which
/// is not in the pool.
fn v1_pooled_cfg() -> OuterConfig {
    let mut cfg = room_e2e::with_seeds(room_e2e::mock_config(&format!(
        "{}{}",
        room_e2e::V1_FIXTURE_KNOBS, // v3.1 Task 1
        "[models.pool]\nentries = [\n  { provider = \"mock\", model = \"mock-1\", weight = 1 },\n  \
         { provider = \"mock\", model = \"mock-a\", weight = 1 },\n]\n",
    )));
    cfg.models.insert("moderator".into(), mock_model("mock-m"));
    cfg
}

fn resume_v1(h: &Harness, cfg: &OuterConfig, mock: &str) -> Engine {
    let kill = h.kill_switch();
    let router =
        room_e2e::mock_router_priced(cfg, Arc::new(h.mock(mock)), kill.clone(), None, V1_PRICES);
    Engine::resume(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(V1_ROOM),
    )
    .unwrap()
}

fn recorded(ev: &[Event]) -> Vec<PersonaGeneRecorded> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaGeneRecorded(r) => {
                assert_eq!(e.actor.kind, ActorKind::System, "{e:?}");
                Some(r.clone())
            }
            _ => None,
        })
        .collect()
}

fn fallbacks(ev: &[Event]) -> Vec<PersonaModelFallback> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaModelFallback(f) => Some(f.clone()),
            _ => None,
        })
        .collect()
}

fn gene_cols(h: &Harness) -> Vec<(String, Option<String>, Option<String>)> {
    let conn = h.store.conn();
    let mut stmt = conn
        .prepare("SELECT persona_id, model_provider, model_name FROM personas ORDER BY event_seq")
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[tokio::test]
async fn upgrade_records_genes_once() {
    let src = tempfile::tempdir().unwrap();
    let v1 = v1_copy(src.path());
    let before = std::fs::read(&v1).unwrap();
    let events = v1_events();
    let n = events.len();

    // A v1 DB: a read-only open (which never migrates) names its version.
    let (clock, ids) = test_clock_ids();
    let err = Store::open_read_only(&v1, clock, ids)
        .err()
        .expect("a v1 DB is not current");
    assert!(err.to_string().contains("schema version 8"), "{err}");

    // Open + migrate: schema current, the v1 log byte for byte, no gene,
    // nothing recorded.
    let h = Harness::migrated("upgrade_records_genes_once", &v1, &events);
    let user_version: i64 = h
        .store
        .conn()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(i64::from(room_store::SCHEMA_VERSION), user_version);
    let all = h.store.events(None).unwrap();
    assert_eq!(
        write_jsonl(&all).unwrap(),
        std::fs::read(v1_dir().join("events.jsonl")).unwrap()
    );
    let cols = gene_cols(&h);
    assert_eq!(cols.len(), 4);
    assert!(cols.iter().all(|(_, p, m)| p.is_none() && m.is_none()));
    h.assert_replay_equal();

    // First v2 start (a resume) with a pool: one `persona.gene_recorded` per
    // LIVING persona, on the route it ran on in v1.
    let cfg = v1_pooled_cfg();
    drop(resume_v1(&h, &cfg, "upgrade_v1"));
    let room = RoomId::new(V1_ROOM);
    let ev = h.store.session_events(&SessionId::new(V1_ROOM)).unwrap();
    let want = vec![
        ("innovator", "mock-1"),
        ("moderator", "mock-m"),
        ("translator", "mock-1"),
    ];
    let got: Vec<(String, String)> = recorded(&ev)
        .into_iter()
        .map(|r| (r.persona_id.to_string(), r.model.model))
        .collect();
    let want_s: Vec<(String, String)> = want
        .iter()
        .map(|(p, m)| ((*p).to_owned(), (*m).to_owned()))
        .collect();
    assert_eq!(
        got, want_s,
        "one gene per living persona, none for video-desk"
    );
    for (p, m) in &want {
        assert_eq!(
            h.store.persona_gene(&room, &PersonaId::new(*p)).unwrap(),
            Some(mock_model(m)),
            "{p}"
        );
    }
    assert_eq!(
        h.store
            .persona_gene(&room, &PersonaId::new("video-desk"))
            .unwrap(),
        None
    );
    // The birth columns are never touched: v1 rows stay NULL.
    assert_eq!(gene_cols(&h), cols);
    // D51 with fix round 1 (V-R10, V-R11): the Moderator's recorded gene
    // (mock-m) is not in the pool, so it falls back to its own role, the
    // `moderator` route, which is mock-m itself: nothing changes and
    // nothing is recorded. The others' gene (mock-1) is in the pool.
    let fb = fallbacks(&ev);
    assert!(fb.is_empty(), "{fb:?}");
    // D49: the gene knob becomes a room rule with the pool.
    let (v, value) = h
        .store
        .current_rule(&room, "model_mutation_rate")
        .unwrap()
        .expect("model_mutation_rate seeded at the first pooled start");
    assert_eq!((v, value), (1, json!(0.2)));

    // A day and two more resumes: nothing is recorded again.
    let mut engine = resume_v1(&h, &cfg, "upgrade_v1");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    drop(resume_v1(&h, &cfg, "upgrade_v1"));
    drop(resume_v1(&h, &cfg, "upgrade_v1"));
    let ev = h.store.session_events(&SessionId::new(V1_ROOM)).unwrap();
    assert_eq!(recorded(&ev).len(), 3, "gene_recorded duplicated");
    assert!(fallbacks(&ev).is_empty(), "a fallback that changes nothing");
    let seeded = ev
        .iter()
        .filter(|e| matches!(&e.body, EventKind::RuleApplied(r) if r.rule == "model_mutation_rate"))
        .count();
    assert_eq!(seeded, 1);
    // Day 2 ran. The upgrade fixture answers turns and reflections only on
    // mock-1 and mock-m: the personas spoke on mock-1, and the chair stayed
    // on its moderator model (V-R10).
    assert!(
        ev.iter()
            .any(|e| matches!(&e.body, EventKind::DayEnded(d) if d.day == 2))
    );
    for e in ev.iter().filter(|e| e.day == Some(2)) {
        if let EventKind::TurnSpoken(t) = &e.body {
            let chair = t.text.starts_with("The chair speaks");
            assert_eq!(chair, t.persona_id.as_str() == "moderator", "{t:?}");
        }
    }
    let all = h.store.events(None).unwrap();
    // Old events (the v1 `persona.born` among them) are untouched.
    assert_eq!(
        write_jsonl(&all[..n]).unwrap(),
        std::fs::read(v1_dir().join("events.jsonl")).unwrap()
    );
    assert_eq!(std::fs::read(&v1).unwrap(), before, "the v1 file changed");
    h.assert_replay_equal();
    h.assert_artifact(&room);
}

#[tokio::test]
async fn upgrade_without_pool_records_no_gene() {
    let src = tempfile::tempdir().unwrap();
    let v1 = v1_copy(src.path());
    let events = v1_events();
    // `room upgrade` is for v0 only: a v1 DB is refused, untouched, with
    // the way it does upgrade.
    let before = std::fs::read(&v1).unwrap();
    let (clock, ids) = test_clock_ids();
    let out = src.path().join("out.db");
    let err = room_store::upgrade(&v1, &out, clock, ids)
        .err()
        .expect("a v1 DB is not replayed");
    assert!(matches!(err, StoreError::Refused(_)), "{err:?}");
    assert!(err.to_string().contains("migrates it in place"), "{err}");
    assert!(!out.exists());
    assert_eq!(std::fs::read(&v1).unwrap(), before);
    let h = Harness::migrated("upgrade_without_pool", &v1, &events);
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(room_e2e::V1_FIXTURE_KNOBS));
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("upgrade_v1")), kill.clone(), None);
    let mut engine = Engine::resume(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(V1_ROOM),
    )
    .unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = h.store.session_events(&SessionId::new(V1_ROOM)).unwrap();
    for e in &ev {
        let name = e.body.name();
        assert!(
            !name.starts_with("persona.gene") && !name.starts_with("persona.model_"),
            "{name}"
        );
    }
    let room = RoomId::new(V1_ROOM);
    assert!(
        h.store
            .current_rule(&room, "model_mutation_rate")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        h.store
            .persona_gene(&room, &PersonaId::new("innovator"))
            .unwrap(),
        None
    );
    h.assert_replay_equal();
}

fn test_by() -> Provenance {
    Provenance {
        by: By {
            kind: ByKind::System,
            id: "test".into(),
            via: "test".into(),
        },
        reason: "test".into(),
        evidence: vec![],
    }
}

fn force_rule(engine: &mut Engine, rule: &str, value: Value) {
    let (from, _) = engine
        .store
        .lock()
        .current_rule(&engine.room_id, rule)
        .unwrap()
        .unwrap();
    let body = EventKind::RuleApplied(RuleApplied {
        rule: rule.into(),
        from_version: Some(from),
        to_version: from + 1,
        value,
        provenance: test_by(),
    });
    engine
        .append(engine.event(Actor::system("test"), body))
        .unwrap();
}

#[tokio::test]
async fn upgraded_child_inherits_recorded_gene() {
    // Task 2 minor m3: two pre-v2 parents. Their recorded genes are their
    // genes, so at model_mutation_rate 0 the child inherits one of them
    // (it would redraw, `mutated`, if the recorded gene were not read).
    let src = tempfile::tempdir().unwrap();
    let v1 = v1_copy(src.path());
    let h = Harness::migrated("upgraded_child", &v1, &v1_events());
    let mut engine = resume_v1(&h, &v1_pooled_cfg(), "genes");
    force_rule(&mut engine, "model_mutation_rate", json!(0.0));
    force_rule(
        &mut engine,
        "birth",
        json!({"child": 1.0, "clone": 0.0, "immigrant": 0.0}),
    );
    for (i, id) in ["innovator", "translator"].into_iter().enumerate() {
        let body = EventKind::VitalityComputed(VitalityComputed {
            persona_id: PersonaId::new(id),
            rewrite_delta: Finite::new(0.5 - i as f64 * 0.1).unwrap(),
            memory_novelty: Finite::new(0.5).unwrap(),
            relational_shift: Finite::new(0.0).unwrap(),
        });
        engine
            .append(engine.event_now(Actor::system("test"), body))
            .unwrap();
    }
    let (id, kind) = birth::one(&mut engine, None).await.unwrap().unwrap();
    assert_eq!(kind, BirthKind::Child);
    drop(engine);
    let room = RoomId::new(V1_ROOM);
    let row = h.store.persona_row(&room, &id).unwrap().unwrap();
    match row.model_origin.clone() {
        Some(ModelOrigin::Inherited { parent }) => {
            assert!(row.parents.contains(&parent), "{parent}");
            assert_eq!(
                row.model,
                h.store.persona_gene(&room, &parent).unwrap(),
                "the child's gene is its parent's recorded gene"
            );
            assert_eq!(row.model, Some(mock_model("mock-1")));
        }
        other => panic!("child origin {other:?}"),
    }
    h.assert_replay_equal();
}

// ---------------------------------------------------------------------------
// Rebase onto main (V-R8): a DB from current main, at main's schema 9
// (`chronicles`, no gene columns), opened by v2. Fixture
// `tests/e2e/fixtures/main_day_one/`, written by origin/main afb9b1c with
// the ignored `crates/room-e2e/tests/main_fixture.rs`: room `room-main`,
// chronicler on, day 1 ended with its chronicle, then `video-desk` retired.
//
// Ways it can fail: v2 takes main's 9 for its own and skips the gene
// columns (the open or the first gene read fails); the chronicle is lost
// or changed; genes are not recorded, or recorded twice; the chronicler's
// call is routed by a gene instead of its `moderator` role.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn main_db_records_genes_once() {
    const ROOM_MAIN: &str = "room-main";
    let dir = room_e2e::fixture_path("main_day_one");
    let src = tempfile::tempdir().unwrap();
    let db = src.path().join("main.db");
    std::fs::copy(dir.join("room.db"), &db).unwrap();
    let events: Vec<Event> = read_jsonl(&std::fs::read(dir.join("events.jsonl")).unwrap()).unwrap();
    let n = events.len();
    let (clock, ids) = test_clock_ids();
    let err = Store::open_read_only(&db, clock, ids)
        .err()
        .expect("a main DB is not current");
    assert!(err.to_string().contains("schema version 9"), "{err}");

    let h = Harness::migrated("main_db_records_genes_once", &db, &events);
    let user_version: i64 = h
        .store
        .conn()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(i64::from(room_store::SCHEMA_VERSION), user_version);
    let chronicles = |h: &Harness| -> i64 {
        h.store
            .conn()
            .query_row("SELECT count(*) FROM chronicles", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(chronicles(&h), 1, "main's day-1 chronicle survives");
    assert!(gene_cols(&h).iter().all(|(_, p, _)| p.is_none()));
    h.assert_replay_equal();

    // First pooled start, a day (the chronicler runs), two more resumes.
    // The live room.toml turns the chronicler on (a `mock://` moderator
    // leaves it off by default).
    let mut cfg = room_e2e::with_seeds(room_e2e::mock_config(&format!(
        "{}{}",
        room_e2e::V1_FIXTURE_KNOBS, // v3.1 Task 1
        "[oversight]\nchronicler = \"on\"\n\
         [models.pool]\nentries = [\n  { provider = \"mock\", model = \"mock-1\", weight = 1 },\n  \
         { provider = \"mock\", model = \"mock-a\", weight = 1 },\n]\n",
    )));
    cfg.models.insert("moderator".into(), mock_model("mock-m"));
    let resume = |h: &Harness| {
        let kill = h.kill_switch();
        let router = room_e2e::mock_router_priced(
            &cfg,
            Arc::new(h.mock("upgrade_main")),
            kill.clone(),
            None,
            V1_PRICES,
        );
        Engine::resume(
            h.open_store(),
            &cfg,
            router,
            Arc::new(NoSearch),
            kill,
            RoomId::new(ROOM_MAIN),
        )
        .unwrap()
    };
    let mut engine = resume(&h);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    drop(resume(&h));
    drop(resume(&h));
    let ev = h.store.session_events(&SessionId::new(ROOM_MAIN)).unwrap();
    let got: Vec<(String, String)> = recorded(&ev)
        .into_iter()
        .map(|r| (r.persona_id.to_string(), r.model.model))
        .collect();
    let want: Vec<(String, String)> = [
        ("innovator", "mock-1"),
        ("moderator", "mock-m"),
        ("translator", "mock-1"),
    ]
    .iter()
    .map(|(p, m)| ((*p).to_owned(), (*m).to_owned()))
    .collect();
    assert_eq!(got, want, "once per living persona");
    // V-R10/V-R11: the Moderator's fallback is its own model, unrecorded.
    assert!(fallbacks(&ev).is_empty());
    // The chronicler kept its role: its request went to `mock-m`.
    let chronicle_calls: Vec<&str> = ev
        .iter()
        .filter(|e| e.actor.id == "chronicler" && e.day == Some(2))
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => Some(r.model.as_str()),
            _ => None,
        })
        .collect();
    assert!(!chronicle_calls.is_empty(), "no chronicle call on day 2");
    assert!(
        chronicle_calls.iter().all(|m| *m == "mock-m"),
        "{chronicle_calls:?}"
    );
    assert_eq!(chronicles(&h), 2);
    let all = h.store.events(None).unwrap();
    assert_eq!(
        write_jsonl(&all[..n]).unwrap(),
        std::fs::read(dir.join("events.jsonl")).unwrap()
    );
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM_MAIN));
}
