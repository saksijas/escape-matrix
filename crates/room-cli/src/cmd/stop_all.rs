//! `room stop-all` (design §5.5): the kill switch.
//!
//! Writes `paths.kill_file`. Every room process checks it before each
//! model call, search and turn, records `kill.pulled` once and stops
//! (exit 4). Only operator commands clear it: `room start`, and
//! `room resume`, which records the release first (ruling D20); the room
//! process never does. Needs no key and no database.

use super::{CmdResult, Ctx, Exit, kill_switch, load_config};

pub fn run(ctx: &Ctx) -> CmdResult {
    let cfg = load_config(&ctx.config)?;
    let kill = kill_switch(&cfg);
    kill.pull()
        .map_err(|e| format!("pull the kill switch {}: {e}", kill.path().display()))?;
    println!(
        "kill switch pulled: {}; every room process stops before its next call",
        kill.path().display()
    );
    Ok(Exit::Ok)
}
