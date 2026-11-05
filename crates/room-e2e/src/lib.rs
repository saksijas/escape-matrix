//! End-to-end harness (retarget Task 2). Used by tests only.
//!
//! A [`Harness`] is one throwaway room: a file `room.db` in a temp dir, a
//! [`FakeClock`] and a [`SeqIdGen`], so a scenario's `events.jsonl` is
//! deterministic and *is* the golden artifact
//! (`tests/e2e/artifacts/<scenario>.e2e.jsonl`). `ROOM_UPDATE_ARTIFACTS=1`
//! rewrites artifacts after an intended change.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use room_core::event::write_jsonl;
use room_core::id::{RoomId, SeqIdGen, SessionId};
use room_core::time::{FakeClock, Timestamp};
use room_llm::MockTransport;
use room_store::{Store, rebuild};
use tempfile::TempDir;

/// The fake clock's first instant; each `now()` then steps [`STEP_MS`].
pub const START: &str = "2026-11-05T00:00:00.000Z";
pub const STEP_MS: i64 = 1000;
/// Set to `1` to (re)write artifacts instead of comparing.
pub const UPDATE_VAR: &str = "ROOM_UPDATE_ARTIFACTS";

/// Fields drop in declaration order: `store` (closing SQLite, which
/// checkpoints and removes the WAL files) must drop before `dir` deletes the
/// directory, so `dir` stays last (retarget Task 3).
pub struct Harness {
    pub store: Store,
    pub clock: Arc<FakeClock>,
    pub ids: Arc<SeqIdGen>,
    scenario: String,
    artifacts: PathBuf,
    pub dir: TempDir,
}

/// `tests/e2e` at the workspace root.
fn e2e_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/e2e")
}

impl Harness {
    /// A fresh file store (WAL) in a new temp dir.
    pub fn new(scenario: &str) -> Self {
        let dir = tempfile::tempdir().expect("e2e temp dir");
        let start = Timestamp::parse_rfc3339(START).expect("START is RFC 3339");
        let clock = Arc::new(FakeClock::new(start, STEP_MS));
        let ids = Arc::new(SeqIdGen::new());
        let store = Store::open(dir.path().join("room.db"), clock.clone(), ids.clone())
            .expect("open e2e store");
        Self {
            store,
            clock,
            ids,
            scenario: scenario.to_owned(),
            artifacts: e2e_root().join("artifacts"),
            dir,
        }
    }

    /// Compare against (and write) artifacts in `dir` instead of
    /// `tests/e2e/artifacts`; the harness's own tests use a temp dir.
    pub fn artifacts_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.artifacts = dir.into();
        self
    }

    /// `tests/e2e/fixtures/<fixture>.mock.json` as a mock transport.
    pub fn mock(&self, fixture: &str) -> MockTransport {
        let path = e2e_root()
            .join("fixtures")
            .join(format!("{fixture}.mock.json"));
        let json = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read mock fixture {}: {e}", path.display()));
        MockTransport::from_fixture_json(&json)
            .unwrap_or_else(|e| panic!("parse mock fixture {}: {e}", path.display()))
    }

    pub fn artifact_path(&self) -> PathBuf {
        self.artifacts.join(format!("{}.e2e.jsonl", self.scenario))
    }

    /// The room's `events.jsonl` against `<scenario>.e2e.jsonl`. With
    /// `ROOM_UPDATE_ARTIFACTS=1` it writes the file instead; otherwise a
    /// missing file or any difference panics with a unified diff
    /// (`-` committed, `+` this run).
    pub fn assert_artifact(&self, room_id: &RoomId) {
        let events = self
            .store
            .session_events(&SessionId::new(room_id.as_str()))
            .expect("read room events");
        let actual = String::from_utf8(write_jsonl(&events).expect("write events.jsonl"))
            .expect("canonical JSON is UTF-8");
        let path = self.artifact_path();
        if std::env::var(UPDATE_VAR).as_deref() == Ok("1") {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create artifacts dir");
            }
            std::fs::write(&path, &actual)
                .unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
            return;
        }
        let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!(
                "artifact {} unreadable ({e}); run with {UPDATE_VAR}=1 to write it",
                path.display()
            )
        });
        if expected != actual {
            let diff = similar::TextDiff::from_lines(&expected, &actual)
                .unified_diff()
                .context_radius(2)
                .header(&path.display().to_string(), "this run")
                .to_string();
            panic!(
                "artifact {} differs from this run; if intended, rerun with {UPDATE_VAR}=1\n{diff}",
                path.display()
            );
        }
    }

    /// Spec §17: projections rebuilt from the event log equal the live
    /// tables byte for byte.
    pub fn assert_replay_equal(&self) {
        let events = self.store.events(None).expect("read events");
        let rebuilt = rebuild(&events, None).expect("rebuild from events");
        let (live, replayed) = (
            self.store.dump().expect("dump live"),
            rebuilt.dump().expect("dump replay"),
        );
        if live != replayed {
            let diff = similar::TextDiff::from_lines(&live, &replayed)
                .unified_diff()
                .context_radius(1)
                .header("live", "replay")
                .to_string();
            panic!("replay differs from the live store\n{diff}");
        }
    }
}
