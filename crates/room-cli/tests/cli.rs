//! End-to-end checks of the `room` binary itself.

use std::process::Command;

fn room() -> Command {
    Command::new(env!("CARGO_BIN_EXE_room"))
}

#[test]
fn version_prints_name_and_crate_version() {
    let out = room().arg("--version").output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.trim(), format!("room {}", env!("CARGO_PKG_VERSION")));
}

#[test]
fn no_subcommand_prints_help_and_fails() {
    let out = room().output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("Usage: room"), "{stderr}");
}

#[test]
fn unknown_subcommand_fails() {
    let out = room().arg("escape").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}
