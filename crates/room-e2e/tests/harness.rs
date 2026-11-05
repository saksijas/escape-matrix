//! The E2E harness itself (retarget Task 2).
//!
//! Ways it can fail, each covered below:
//! - `ROOM_UPDATE_ARTIFACTS=1` does not write the artifact, or writes
//!   something other than the room's `events.jsonl`.
//! - Two runs of the same scenario differ (clock or ids not injected), so a
//!   freshly written artifact does not match on the next run.
//! - A mismatch passes, or panics without showing what changed.
//! - A missing artifact passes silently instead of failing.
//! - The env var leaks between runs (an update run that was meant to check).
//! - A live store and its replay differ.
//!
//! The env var is only read at process start, and `set_var` is `unsafe`
//! (forbidden here), so the artifact tests run `harness_smoke` as a child
//! process of this test binary with the env they need.

use std::path::Path;
use std::process::{Command, Output};

use room_core::event::{Actor, Event};
use room_core::id::{MemoryId, PersonaId, RoomId, SessionId, TurnId};
use room_core::kinds::*;
use room_e2e::Harness;
use serde_json::json;

const CHILD: &str = "harness_smoke";
/// Points the child's artifacts at a temp dir instead of `tests/e2e/artifacts`.
const DIR_VAR: &str = "ROOM_E2E_ARTIFACTS_DIR";
const UPDATE_VAR: &str = "ROOM_UPDATE_ARTIFACTS";

fn put(h: &mut Harness, room: &RoomId, actor: Actor, body: EventKind) -> Event {
    let new = h
        .store
        .new_event(actor, body)
        .session(SessionId::new(room.as_str()))
        .day(1)
        .round(1)
        .turn(TurnId::new("turn_0001"));
    h.store.append(new).unwrap()
}

/// A short room: start, one birth, one turn, end.
fn smoke(h: &mut Harness) -> RoomId {
    let room = RoomId::new("room-harness");
    let system = || Actor::system("room");
    let skeptic = PersonaId::new("skeptic");
    put(
        h,
        &room,
        system(),
        EventKind::RoomStarted(RoomStarted {
            rng_seed: 7,
            seating: vec![],
            rules: vec![],
            config: json!({"world": {"population": 1}}),
        }),
    );
    put(
        h,
        &room,
        system(),
        EventKind::DayStarted(DayStarted { day: 1 }),
    );
    put(
        h,
        &room,
        Actor::system("evolution"),
        EventKind::PersonaBorn(PersonaBorn {
            persona_id: skeptic.clone(),
            name: "Skeptic".into(),
            birth_kind: BirthKind::Immigrant,
            parents: vec![],
            generation: 0,
            inherited_memory_ids: vec![],
        }),
    );
    put(
        h,
        &room,
        Actor::persona("skeptic", 1),
        EventKind::MemoryWritten(MemoryWritten {
            memory_id: MemoryId::new("mem_0001"),
            persona_id: skeptic.clone(),
            kind: MemoryKind::Episodic,
            text: "I arrived.".into(),
            importance: 5,
            day: 1,
            links: vec![],
            source_ids: vec![],
            evidence: vec![],
            about_persona_id: None,
        }),
    );
    put(
        h,
        &room,
        Actor::persona("skeptic", 1),
        EventKind::TurnSpoken(TurnSpoken {
            persona_id: skeptic,
            version: 1,
            slot: 1,
            text: "Who decided the walls?".into(),
            tool_call_ids: vec![],
            injected_memory_ids: vec![],
        }),
    );
    put(
        h,
        &room,
        system(),
        EventKind::RoomEnded(RoomEnded {
            reason: StopReason::MaxDays,
            days: 1,
        }),
    );
    room
}

/// The golden scenario. Run plainly it checks the committed
/// `tests/e2e/artifacts/harness_smoke.e2e.jsonl`; the tests below run it as
/// a child against a temp dir.
#[test]
fn harness_smoke() {
    let mut h = Harness::new("harness_smoke");
    if let Some(dir) = std::env::var_os(DIR_VAR) {
        h = h.artifacts_dir(dir);
    }
    assert_eq!(h.mock("harness_smoke").calls(), 0);
    let room = smoke(&mut h);
    h.assert_replay_equal();
    h.assert_artifact(&room);
}

fn run_child(dir: &Path, update: bool) -> Output {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", CHILD, "--test-threads=1"])
        .env(DIR_VAR, dir);
    if update {
        cmd.env(UPDATE_VAR, "1");
    } else {
        cmd.env_remove(UPDATE_VAR);
    }
    cmd.output().unwrap()
}

fn output(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn artifact_written_then_matched() {
    let dir = tempfile::tempdir().unwrap();
    let artifact = dir.path().join("harness_smoke.e2e.jsonl");

    let first = run_child(dir.path(), true);
    assert!(
        first.status.success(),
        "update run failed:\n{}",
        output(&first)
    );
    assert!(output(&first).contains("1 passed"), "{}", output(&first));
    let written = std::fs::read(&artifact).unwrap();
    let events = room_core::event::read_jsonl(&written).unwrap();
    assert_eq!(events.len(), 6);
    assert_eq!(events[0].body.name(), "room.started");
    assert_eq!(events[0].ts.to_rfc3339(), "2026-11-05T00:00:00.000Z");
    assert_eq!(events[1].ts.to_rfc3339(), "2026-11-05T00:00:01.000Z");

    let second = run_child(dir.path(), false);
    assert!(
        second.status.success(),
        "check run failed:\n{}",
        output(&second)
    );
    assert_eq!(
        std::fs::read(&artifact).unwrap(),
        written,
        "check run wrote"
    );
}

#[test]
fn artifact_mismatch_panics_with_diff() {
    let dir = tempfile::tempdir().unwrap();
    let artifact = dir.path().join("harness_smoke.e2e.jsonl");

    // No artifact yet: fails, naming the file and how to write it.
    let missing = run_child(dir.path(), false);
    assert!(!missing.status.success(), "missing artifact passed");
    let text = output(&missing);
    assert!(text.contains("harness_smoke.e2e.jsonl"), "{text}");
    assert!(text.contains("ROOM_UPDATE_ARTIFACTS=1"), "{text}");
    assert!(!artifact.exists(), "a check run created the artifact");

    assert!(run_child(dir.path(), true).status.success());
    let good = std::fs::read_to_string(&artifact).unwrap();
    let tampered = good.replacen("Who decided the walls?", "Who built the walls?", 1);
    assert_ne!(good, tampered);
    std::fs::write(&artifact, &tampered).unwrap();

    let mismatch = run_child(dir.path(), false);
    assert!(!mismatch.status.success(), "mismatch passed");
    let text = output(&mismatch);
    assert!(text.contains("@@"), "no hunk header:\n{text}");
    assert!(
        text.lines()
            .any(|l| l.starts_with('-') && l.contains("Who built the walls?")),
        "expected line not shown as removed:\n{text}"
    );
    assert!(
        text.lines()
            .any(|l| l.starts_with('+') && l.contains("Who decided the walls?")),
        "actual line not shown as added:\n{text}"
    );
    assert!(text.contains("ROOM_UPDATE_ARTIFACTS=1"), "{text}");
    assert_eq!(std::fs::read_to_string(&artifact).unwrap(), tampered);
}
