//! Run-harness checkpoint *permanent identity change* (plan Task 8; design
//! §5.1, §5.2 end of day step 1, §5.11).
//!
//! Ways it can fail, each covered below:
//! - `rewrite_philosophy` is still deferred, or lands without a new
//!   `persona_versions` row (`version = cur + 1`, `prev_version`, `by`,
//!   `reason`, `evidence`, `mutation = self_rewrite`) and a
//!   `persona_changes` unified diff.
//! - A rewrite with no evidence, or evidence that names nothing in the room,
//!   is applied (it must fail the reflection, write no version and no
//!   memory, and say why).
//! - A restarted process goes back to v1: `Engine::resume` reads seed files
//!   (an edited seed changes a living persona, or its tools), or reads
//!   anything but the event log.
//! - A day that crashed mid-way is restarted: a second `day.started` (the
//!   `days` table would refuse it), turns spoken twice, or reflections
//!   taken twice.
//! - `room start` is the recovery path (D4 refuses it).
//! - Some code path is named or behaves as a revert.
//! - Live projections differ from their replay.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{ByKind, Event};
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{EventKind, Mutation, ToolOutcome};
use room_core::seed::Seed;
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, EngineError, RoomSetup};
use room_engine::personas::load_seeds;
use room_llm::MockTransport;

const ROOM: &str = "room-permanent-identity";
const SUFFIX: &str = " I now believe speed beats polish.";

fn cfg() -> OuterConfig {
    room_e2e::mock_config(
        "[world]\npopulation = 2\nrounds_per_day = 1\n[social]\nseed_memories = \"rich\"\n",
    )
}

/// A copy of the seed library in the harness's temp dir, so a test can
/// edit a seed file after the room started.
fn copy_seeds(h: &Harness) -> PathBuf {
    let dir = h.dir.path().join("seeds");
    std::fs::create_dir_all(&dir).unwrap();
    for entry in std::fs::read_dir(room_e2e::seeds_dir()).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), dir.join(entry.file_name())).unwrap();
    }
    dir
}

fn start(h: &Harness, cfg: &OuterConfig, mock: Arc<MockTransport>, seeds: &Path) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, mock, kill.clone(), None);
    Engine::start(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds: load_seeds(seeds).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

fn resume(h: &Harness, cfg: &OuterConfig, mock: Arc<MockTransport>) -> Engine {
    // v0 Task 10 fix round 1: resume needs the seed library.
    let cfg = &room_e2e::with_seeds(cfg.clone());
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, mock, kill.clone(), None);
    Engine::resume(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(ROOM),
    )
    .unwrap()
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn count(ev: &[Event], pred: impl Fn(&Event) -> bool) -> usize {
    ev.iter().filter(|e| pred(e)).count()
}

fn days_started(ev: &[Event], day: u32) -> usize {
    count(
        ev,
        |e| matches!(&e.body, EventKind::DayStarted(d) if d.day == day),
    )
}

fn days_ended(ev: &[Event], day: u32) -> usize {
    count(
        ev,
        |e| matches!(&e.body, EventKind::DayEnded(d) if d.day == day),
    )
}

fn spoken(ev: &[Event], day: u32, persona: &str, slot: u32) -> usize {
    count(ev, |e| {
        e.day == Some(day)
            && matches!(&e.body, EventKind::TurnSpoken(t)
                if t.persona_id.as_str() == persona && t.slot == slot)
    })
}

fn requested(ev: &[Event], day: u32, persona: &str, slot: u32) -> usize {
    count(ev, |e| {
        e.day == Some(day)
            && matches!(&e.body, EventKind::TurnRequested(t)
                if t.persona_id.as_str() == persona && t.slot == slot)
    })
}

/// Reflection model requests by `persona` on `day` (no turn id).
fn reflect_requests(ev: &[Event], day: u32, persona: &str) -> usize {
    count(ev, |e| {
        e.day == Some(day)
            && e.turn_id.is_none()
            && e.actor.id == persona
            && matches!(e.body, EventKind::ModelRequest(_))
    })
}

fn innovator() -> PersonaId {
    PersonaId::new("innovator")
}

#[tokio::test]
async fn permanent_identity() {
    let h = Harness::new("permanent_identity");
    let cfg = cfg();
    // One mock for every process of this room: its served counters stand
    // in for "the provider recovered" after each crash.
    let mock = Arc::new(h.mock("permanent_identity"));
    let seeds_dir = copy_seeds(&h);
    let seed: Seed = load_seeds(&seeds_dir)
        .unwrap()
        .into_iter()
        .find(|s| s.id == innovator())
        .unwrap();
    let rewritten = format!("{}{SUFFIX}", seed.philosophy);

    // Day 1: the innovator rewrites itself in its reflection.
    let mut engine = start(&h, &cfg, mock.clone(), &seeds_dir);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    let versions: Vec<(&Event, &room_core::kinds::PersonaVersioned)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaVersioned(v) if v.version > 1 => Some((e, v)),
            _ => None,
        })
        .collect();
    assert_eq!(versions.len(), 1, "one rewrite");
    let (e, v) = versions[0];
    assert_eq!(v.persona_id, innovator());
    assert_eq!(v.version, 2);
    assert_eq!(v.prev_version, Some(1));
    assert_eq!(v.mutation, Mutation::SelfRewrite);
    assert_eq!(v.philosophy, rewritten);
    assert_eq!(v.provenance.by.kind, ByKind::Persona);
    assert_eq!(v.provenance.by.id, "innovator");
    assert_eq!(v.provenance.evidence, ["mem_0003"]);
    assert_eq!(
        v.provenance.reason,
        "Today the rough first move did more than any polish would have."
    );
    assert_eq!(e.actor.id, "innovator");
    assert_eq!(e.day, Some(1));
    // Inside the reflection phase: after the last turn, before day.ended.
    let last_turn = ev
        .iter()
        .rfind(|e| matches!(e.body, EventKind::TurnSpoken(_)))
        .unwrap()
        .seq;
    let ended = ev
        .iter()
        .find(|e| matches!(e.body, EventKind::DayEnded(_)))
        .unwrap()
        .seq;
    assert!(last_turn < e.seq && e.seq < ended);
    // The reflect call's result is ok now, not deferred.
    let outcomes: Vec<ToolOutcome> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == "reflect" => Some(r.outcome),
            _ => None,
        })
        .collect();
    assert_eq!(outcomes, [ToolOutcome::Ok, ToolOutcome::Ok]);
    // The diff row: unified, v1 → v2, the new line added.
    let (from, to, diff): (u32, u32, String) = h
        .store
        .conn()
        .query_row(
            "SELECT from_version, to_version, diff FROM persona_changes WHERE persona_id = 'innovator'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((from, to), (1, 2));
    assert!(diff.starts_with("--- v1\n+++ v2\n"), "{diff}");
    assert!(
        diff.lines()
            .any(|l| l.starts_with('+') && l.contains("speed beats polish")),
        "{diff}"
    );
    assert!(
        diff.lines()
            .any(|l| l.starts_with('-') && !l.starts_with("---") && l.contains("My weakness")),
        "{diff}"
    );
    assert_eq!(diff, v.diff);

    // Restart. The seed file is edited meanwhile; the living persona is not.
    drop(engine);
    let edited = Seed {
        philosophy: "EDITED SEED: I believe nothing.".into(),
        tools_allowed: vec!["web_search".into()],
        ..seed.clone()
    };
    std::fs::write(
        seeds_dir.join("innovator.json"),
        serde_json::to_string_pretty(&edited).unwrap(),
    )
    .unwrap();
    let engine = resume(&h, &cfg, mock.clone());
    assert_eq!((engine.day, engine.round), (2, 1));
    assert_eq!(engine.knobs, cfg.knobs);
    let current = engine
        .store
        .lock()
        .current_version(&RoomId::new(ROOM), &innovator())
        .unwrap()
        .unwrap();
    assert_eq!(current.version, 2);
    assert_eq!(current.philosophy, rewritten);
    assert_eq!(current.mutation, Mutation::SelfRewrite);
    let living = engine
        .store
        .lock()
        .living_persona(&RoomId::new(ROOM), &innovator())
        .unwrap()
        .unwrap();
    // v2.1 Task 2 (O-R4): birth tools plus the room's tools.
    assert_eq!(
        living.tools_allowed,
        room_tools::tools::with_room_tools(&seed.tools_allowed)
    );
    assert_eq!(living.version, 2);
    let resumed = count(&events(&h), |e| {
        matches!(e.body, EventKind::RoomResumed(_)) && e.day == Some(2)
    });
    assert_eq!(resumed, 1);

    // Day 2 crashes on the moderator's turn (HTTP 400: not retried, final review I1), mid-day.
    let mut engine = engine;
    assert!(matches!(
        engine.run(Some(1)).await,
        Err(EngineError::Router(_))
    ));
    drop(engine);
    let ev = events(&h);
    assert_eq!(days_started(&ev, 2), 1);
    assert_eq!(days_ended(&ev, 2), 0);
    assert_eq!(spoken(&ev, 2, "innovator", 0), 1);
    assert_eq!(spoken(&ev, 2, "moderator", 1), 0);

    // `room start` is not the recovery path (D4).
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, mock.clone(), kill.clone(), None);
    let again = Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds: load_seeds(&seeds_dir).unwrap(),
            nudge: None,
        },
    );
    assert!(matches!(again, Err(EngineError::RoomExists(_))));

    // Resume continues day 2 at the moderator's slot.
    let mut engine = resume(&h, &cfg, mock.clone());
    assert_eq!(engine.day, 2);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    assert_eq!(engine.day, 3);
    let ev = events(&h);
    assert_eq!(days_started(&ev, 2), 1, "no second day.started");
    assert_eq!(days_ended(&ev, 2), 1);
    assert_eq!(spoken(&ev, 2, "innovator", 0), 1, "not spoken twice");
    assert_eq!(requested(&ev, 2, "innovator", 0), 1);
    assert_eq!(spoken(&ev, 2, "moderator", 1), 1);
    assert_eq!(
        requested(&ev, 2, "moderator", 1),
        2,
        "the interrupted request stays on record; the slot is asked again"
    );
    assert_eq!(reflect_requests(&ev, 2, "innovator"), 1);
    assert_eq!(reflect_requests(&ev, 2, "moderator"), 1);
    // The innovator spoke on day 2 as v2, from the rewritten text.
    let turn2 = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r)
                if e.day == Some(2) && e.actor.id == "innovator" && e.turn_id.is_some() =>
            {
                Some((
                    e.actor.core_version,
                    r.body["messages"][0]["content"].clone(),
                ))
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(turn2.0, Some(2));
    let system = turn2.1.as_str().unwrap();
    assert!(system.contains("speed beats polish"), "{system}");
    assert!(!system.contains("EDITED SEED"));

    // Day 3 crashes in the moderator's reflection, after the innovator's.
    assert!(matches!(
        engine.run(Some(1)).await,
        Err(EngineError::Router(_))
    ));
    drop(engine);
    let mut engine = resume(&h, &cfg, mock.clone());
    assert_eq!(engine.day, 3);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    assert_eq!(days_started(&ev, 3), 1);
    assert_eq!(days_ended(&ev, 3), 1);
    assert_eq!(spoken(&ev, 3, "innovator", 0), 1);
    assert_eq!(spoken(&ev, 3, "moderator", 1), 1);
    assert_eq!(
        reflect_requests(&ev, 3, "innovator"),
        1,
        "not reflected twice"
    );
    assert_eq!(reflect_requests(&ev, 3, "moderator"), 2);
    let day3_memories = |p: &str| {
        count(
            &ev,
            |e| matches!(&e.body, EventKind::MemoryWritten(m) if m.day == 3 && m.persona_id.as_str() == p),
        )
    };
    assert_eq!(day3_memories("innovator"), 3);
    assert_eq!(day3_memories("moderator"), 3);

    // Still v2 after every restart; nothing went back.
    let current = engine
        .store
        .lock()
        .current_version(&RoomId::new(ROOM), &innovator())
        .unwrap()
        .unwrap();
    assert_eq!(current.version, 2);
    assert_eq!(current.philosophy, rewritten);
    assert_eq!(
        count(&ev, |e| matches!(e.body, EventKind::PersonaVersioned(_))),
        3
    );

    drop(engine);
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn rewrite_needs_evidence() {
    let h = Harness::new("rewrite_needs_evidence");
    let cfg = cfg();
    let mut engine = start(
        &h,
        &cfg,
        Arc::new(h.mock("permanent_identity")),
        &room_e2e::seeds_dir(),
    );
    // Fixture day 4: the innovator rewrites with evidence that names
    // nothing in the room. Final review minor: the rewrite is refused, the
    // reflection's valid memories are still written, nothing is retried.
    engine.day = 4;
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    assert_eq!(
        count(&ev, |e| matches!(e.body, EventKind::ReflectionFailed(_))),
        0
    );
    let refused = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == "reflect" && e.turn_id.is_none() => {
                r.result.get("rewrite_refused").cloned()
            }
            _ => None,
        })
        .expect("the rewrite is refused in the tool.result");
    let why = refused.as_str().unwrap();
    assert!(
        why.contains("evidence") && why.contains("mem_nope"),
        "{why}"
    );
    assert_eq!(
        count(
            &ev,
            |e| matches!(&e.body, EventKind::PersonaVersioned(v) if v.version > 1)
        ),
        0,
        "no version without evidence"
    );
    assert_eq!(
        count(&ev, |e| matches!(&e.body,
            EventKind::MemoryWritten(m) if m.day == 4 && m.persona_id == innovator())),
        3,
        "the valid memories are kept"
    );
    assert_eq!(
        count(&ev, |e| matches!(e.body, EventKind::ModelRequest(_))
            && e.turn_id.is_none()
            && e.actor.id == "innovator"),
        1,
        "nothing to retry"
    );
    assert_eq!(
        engine
            .store
            .lock()
            .current_version(&RoomId::new(ROOM), &innovator())
            .unwrap()
            .unwrap()
            .version,
        1
    );
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn resume_needs_the_room_and_keeps_its_knobs() {
    let h = Harness::new("resume_room_and_knobs");
    let cfg = cfg();
    let mock = Arc::new(h.mock("permanent_identity"));
    let engine = start(&h, &cfg, mock.clone(), &room_e2e::seeds_dir());
    drop(engine);
    let before = h.store.last_seq().unwrap();

    // An unknown room is refused, and nothing is written.
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, mock.clone(), kill.clone(), None);
    let other = Engine::resume(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new("room-nobody"),
    );
    assert!(matches!(other, Err(EngineError::NoRoom(_))));
    assert_eq!(h.store.last_seq().unwrap(), before);

    // The room keeps the knobs it started with (its config snapshot), not
    // whatever room.toml says now.
    let changed = room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 4\n[persona]\ntrust_decay = 0.5\n",
    );
    let engine = resume(&h, &changed, mock);
    assert_eq!(engine.knobs, cfg.knobs);
    assert_eq!(engine.rng_seed, 7);
    assert_eq!((engine.day, engine.round), (1, 1));
    // The day-1 cast is rebuilt from the log: same ids, names, v1 texts and
    // birth tools as the seeds, without reading a seed file.
    let seeds = load_seeds(&room_e2e::seeds_dir()).unwrap();
    assert_eq!(engine.cast.len(), 2);
    for c in &engine.cast {
        let s = seeds.iter().find(|s| s.id == c.id).unwrap();
        assert_eq!(c.name, s.name);
        assert_eq!(c.philosophy, s.philosophy);
        assert_eq!(
            c.tools_allowed,
            room_tools::tools::with_room_tools(&s.tools_allowed)
        ); // v2.1 Task 2
        assert_eq!(c.fixed, s.fixed || c.id.as_str() == "moderator");
    }
    // v0 Task 10 fix round 1: the library (immigrants only) is read from
    // paths.seeds; the cast above never is.
    assert_eq!(engine.library, seeds);
    drop(engine);
    h.assert_replay_equal();
}

/// Mustafa: no revert, no reprieve. No source outside docs and tests names
/// one.
#[test]
fn no_revert_surface_exists() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = vec![root.join("Cargo.toml"), root.join("room.toml.example")];
    let mut dirs = vec![root.join("seeds")];
    for entry in std::fs::read_dir(root.join("crates")).unwrap() {
        let krate = entry.unwrap().path();
        // Skip stray files such as macOS `.DS_Store`; only crate folders count.
        if !krate.is_dir() {
            continue;
        }
        files.push(krate.join("Cargo.toml"));
        dirs.push(krate.join("src"));
    }
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                files.push(path);
            }
        }
    }
    let mut hits = vec![];
    for f in &files {
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        for (n, line) in text.lines().enumerate() {
            if line.to_lowercase().contains("revert") {
                hits.push(format!("{}:{}: {line}", f.display(), n + 1));
            }
        }
    }
    assert!(files.len() > 50, "scanned {} files", files.len());
    assert!(hits.is_empty(), "revert surface:\n{}", hits.join("\n"));
}
