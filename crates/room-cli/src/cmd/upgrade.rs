//! `room upgrade --from <v0.db> --to <new.db>` (v1 Task 1; D33): replays a
//! v0 `room.db` into a new database with the current schema, verifies every
//! table against the old one, and records the operator's `store.upgraded`
//! marker. The old file is opened read-only and stays as the rollback;
//! `--to` must not exist. Stop the room service first: the upgrade reads one
//! snapshot of the old file and nothing written after it moves across.
//!
//! v2 Task 3 (D52): a v1 `room.db` (schema 2 or later) is refused here with
//! a message saying so: it migrates in place when `room resume` or `room
//! run` opens it (migration 10 adds the gene columns), and the genes of its
//! living personas are recorded at its first start with a pool, not here.

use std::path::PathBuf;
use std::sync::Arc;

use clap::Args;
use room_core::id::UlidGen;
use room_core::time::{Clock, SystemClock};

use super::{CmdResult, Exit};

#[derive(Debug, Args)]
pub struct UpgradeArgs {
    /// The v0 database (read-only; kept as the rollback).
    #[arg(long)]
    pub from: PathBuf,
    /// The new database (must not exist). Point `paths.db` at it after.
    #[arg(long)]
    pub to: PathBuf,
}

pub fn run(a: UpgradeArgs) -> CmdResult {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let ids = Arc::new(UlidGen::new(clock.clone()));
    let up = room_store::upgrade(&a.from, &a.to, clock, ids).map_err(|e| e.to_string())?;
    println!(
        "upgraded {} (schema {}) into {}: {} events replayed and verified; marker {}",
        a.from.display(),
        up.from_user_version,
        a.to.display(),
        up.events_replayed,
        up.marker.id
    );
    for r in &up.rooms {
        println!("  room {}: {} events", r.room, r.events);
    }
    println!(
        "point paths.db at {}; {} is unchanged (the rollback)",
        a.to.display(),
        a.from.display()
    );
    Ok(Exit::Ok)
}
