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
//! - (retarget Task 3) A developer's shell that happens to export
//!   `ROOM_E2E_ARTIFACTS_DIR` redirects the golden check away from the
//!   committed artifact, so a regression passes unseen.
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
/// `DIR_VAR` is honoured only next to this sentinel, which only
/// [`run_child`] sets, and only for a dir under the system temp dir
/// (retarget Task 3).
const TOKEN_VAR: &str = "ROOM_E2E_CHILD_TOKEN";
const TOKEN: &str = "room-e2e-child-3f9c1d-not-for-shells";

/// The temp artifacts dir for a child run, or `None` for a normal run.
/// Fails closed: with the token set, a dir that is missing, unreadable or
/// outside the system temp dir panics rather than falling back to the
/// committed `tests/e2e/artifacts` (which an update run would rewrite).
fn child_artifacts_dir() -> Option<std::path::PathBuf> {
    let dir = std::path::PathBuf::from(std::env::var_os(DIR_VAR)?);
    if std::env::var(TOKEN_VAR).as_deref() != Ok(TOKEN) {
        return None;
    }
    let tmp = std::env::temp_dir()
        .canonicalize()
        .expect("canonical system temp dir");
    match dir.canonicalize() {
        Ok(d) if d.starts_with(&tmp) => Some(d),
        _ => panic!(
            "{DIR_VAR}={} rejected: a child run needs an existing dir under {}",
            dir.display(),
            tmp.display()
        ),
    }
}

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
            founding: None, // v3 Task 1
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
            tools_allowed: vec!["web_search".into()],
            model: None, // v2 Task 1
            model_origin: None,
            seeds: vec![], // v2 Task 2
            mix_fallback: None,
            origin: None,   // v2 Task 5
            genotype: None, // v2.2 Task 2
            expressed: None,
            inherited: None, // v2.2 Task 3
            mutation: None,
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
            respect: None, // v1 Task 6
            warmth: None,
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
            note: None,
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
    if let Some(dir) = child_artifacts_dir() {
        h = h.artifacts_dir(dir);
    }
    assert_eq!(h.mock("harness_smoke").calls(), 0);
    let room = smoke(&mut h);
    h.assert_replay_equal();
    h.assert_artifact(&room);
}

fn run_child(dir: &Path, update: bool) -> Output {
    run_child_with(dir, update, true)
}

fn run_child_with(dir: &Path, update: bool, token: bool) -> Output {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", CHILD, "--test-threads=1"])
        .env(DIR_VAR, dir);
    if token {
        cmd.env(TOKEN_VAR, TOKEN);
    } else {
        cmd.env_remove(TOKEN_VAR);
    }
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
    assert!(output(&second).contains("1 passed"), "{}", output(&second));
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

#[test]
fn artifacts_dir_needs_the_child_token() {
    // Each redirect target holds a tampered artifact: honouring it would
    // fail the check, ignoring it checks the committed file and passes.
    let tamper = |dir: &Path| {
        std::fs::write(dir.join("harness_smoke.e2e.jsonl"), "tampered\n").unwrap();
    };
    // DIR_VAR alone (a stray export in a developer's shell) is ignored.
    let dir = tempfile::tempdir().unwrap();
    tamper(dir.path());
    let plain = run_child_with(dir.path(), false, false);
    assert!(plain.status.success(), "{}", output(&plain));
    assert!(output(&plain).contains("1 passed"), "{}", output(&plain));

    // With the token, a dir outside the system temp dir fails the child
    // (see `rejected_child_dir_fails_instead_of_writing_committed`).
    let outside = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let in_tmp = std::env::temp_dir().canonicalize().unwrap();
    assert!(!outside.path().canonicalize().unwrap().starts_with(&in_tmp));
    tamper(outside.path());
    let o = run_child_with(outside.path(), false, true);
    assert!(!o.status.success(), "{}", output(&o));

    // Control: with the token and a temp dir, the redirect is honoured.
    let honoured = run_child_with(dir.path(), false, true);
    assert!(!honoured.status.success(), "{}", output(&honoured));
}

#[test]
fn rejected_child_dir_fails_instead_of_writing_committed() {
    // Token set but the dir is not under the temp dir: the child must fail,
    // never fall back to tests/e2e/artifacts (it runs with UPDATE=1 here).
    let committed = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/e2e/artifacts/harness_smoke.e2e.jsonl");
    let before = std::fs::read(&committed).unwrap();
    let outside = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let o = run_child_with(outside.path(), true, true);
    assert!(!o.status.success(), "{}", output(&o));
    assert!(output(&o).contains(DIR_VAR), "{}", output(&o));
    assert_eq!(std::fs::read(&committed).unwrap(), before);
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
    // A dir that does not exist is rejected the same way.
    let gone = std::env::temp_dir().join("room-e2e-no-such-dir-for-test");
    let o = run_child_with(&gone, true, true);
    assert!(!o.status.success(), "{}", output(&o));
    assert_eq!(std::fs::read(&committed).unwrap(), before);
}
