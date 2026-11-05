//! The kill switch (design §5.5): a file outside the agents' reach.
//!
//! Ways it can fail, each covered below:
//! - `pull` does not create the file, or `is_pulled` misses it.
//! - A stale file from an earlier `stop-all` is not cleared by `room start`,
//!   or clearing an absent file errors.
//! - Pulling twice errors (the operator panics and runs `stop-all` again).
//! - `pull` fails when the data directory does not exist yet.

use room_tools::KillSwitch;

#[test]
fn pull_is_seen_and_clear_for_start_resets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").join("KILL");
    let kill = KillSwitch::new(path.clone());
    assert!(!kill.is_pulled());
    kill.clear_for_start().unwrap();
    kill.pull().unwrap();
    assert!(path.exists());
    assert!(kill.is_pulled());
    kill.pull().unwrap();
    assert!(
        KillSwitch::new(path.clone()).is_pulled(),
        "another handle sees it"
    );
    kill.clear_for_start().unwrap();
    assert!(!kill.is_pulled());
    assert!(!path.exists());
    assert_eq!(kill.path(), path.as_path());
}
