//! `room` — the Room binary (spec §15.1, §15.4; design §5.8).
//!
//! v0 Task 12: the commands. Exit codes:
//! - `0` the command did what it says (a run reached its `--days` limit —
//!   the room stays alive for `room resume`, ruling D19 — or the room
//!   collapsed, which records `room.ended` and is final);
//! - `1` refused or failed (the message says why; nothing secret is
//!   printed, only env var names);
//! - `2` usage (clap);
//! - `3` a run stopped at a budget wall (`room.paused`; `room resume`
//!   continues it once the caps have room);
//! - `4` a run stopped at the kill switch (`room stop-all`; `room resume`
//!   releases it as a recorded operator act, ruling D20), or `room run`
//!   refused because it is pulled (ruling D21);
//! - `5` `room run` refused a room that has ended (collapsed; v0 Task 14).
//!
//! v0 Task 14 (ruling D22): a run waits out a budget pause on a rolling
//! cap window, so `3` now means a wall no wait can free.
//!
//! v1 Task 3 (D24, D34): `room run` runs up to `world.room_cap` rooms in
//! one process and exits once none is left running. Over the rooms'
//! endings the first that applies wins: `4` (stop-all), `1` (a room
//! failed; a restart continues every room), `5` (every room collapsed,
//! now or before), `3` (a room parked, the others parked or collapsed),
//! `0` (the `--days` limit). `room start` and `room resume` run one room
//! and keep v0's codes (a collapse is `0`).

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

mod cmd;

#[derive(Debug, Parser)]
#[command(
    name = "room",
    version,
    about = "Room: headless multi-agent evolution room"
)]
#[command(arg_required_else_help = true)]
struct Cli {
    // v0 Task 12
    /// The outer config (caps, providers, paths, knobs).
    #[arg(long, global = true, default_value = "room.toml")]
    config: PathBuf,
    #[command(subcommand)]
    command: Option<Command>,
}

/// Each v0 task adds its own subcommands here, fenced `// v0 Task <n>`.
#[derive(Debug, Subcommand)]
enum Command {
    // v0 Task 12
    /// Start a new room and run it.
    Start(cmd::start::StartArgs),
    /// Pull the kill switch: every room process stops before its next call.
    StopAll,
    /// Continue a room from its event log, or end an intervention window a
    /// running process is waiting in.
    Resume(cmd::resume::ResumeArgs),
    /// Print what the log holds (the same values the export writes).
    Read(cmd::read::ReadArgs),
    /// Unified diff between two versions of a persona's philosophy.
    Diff(cmd::diff::DiffArgs),
    /// Approve a queued action.
    Approve(cmd::approve::DecideArgs),
    /// Deny a queued action.
    Deny(cmd::approve::DecideArgs),
    /// Answer a queued action; lands as the requester's memory.
    Reply(cmd::approve::ReplyArgs),
    /// The one starter nudge, before day 1 (after `room start --days 0`).
    Nudge(cmd::approve::NudgeArgs),
    // Operator broadcast
    /// Say something to a whole room: every persona living now sees it once,
    /// in its next turn. Safe beside a running `room run`.
    Say(cmd::approve::SayArgs),
    /// Write the JSON export bundle.
    Export(cmd::export::ExportArgs),
    /// Rebuild a room's projections into a fresh DB from its events.
    Replay(cmd::replay::ReplayArgs),
    // v0 Task 14
    /// What the service runs: continue every room the DB holds and start
    /// missing ones up to `world.room_cap`, side by side. Never releases
    /// `stop-all` (exit 4; `room resume` does).
    Run(cmd::run::RunArgs),
    // v1 Task 1
    /// Replay a v0 room.db into a new database with the current schema
    /// (the old file is kept, read-only, as the rollback).
    Upgrade(cmd::upgrade::UpgradeArgs),
    // v1 Task 9
    /// Serve the read-only web view (127.0.0.1:8737 by default; open it
    /// through an SSH tunnel).
    Serve(cmd::serve::ServeArgs),
    // Chronicle backfill
    /// Write the daily story of ended days that have none (`--day N`,
    /// repeatable, or `--days A-B`); safe beside a running `room run`.
    Chronicle(cmd::chronicle::ChronicleArgs),
    // v3.2 Task 4
    /// The operator's world desk: profit, loss and cost. Safe beside
    /// `room run`.
    World(cmd::world::WorldArgs),
    // retire-room
    /// End one room for good (`room.ended {reason: retired}`), by the operator.
    /// Refused for an unknown or ended room, and while a `room run` holds the
    /// DB: stop it first (`room stop-all`), retire, then run again.
    Retire(cmd::retire::RetireArgs),
}

fn main() -> ExitCode {
    // `arg_required_else_help` makes clap exit before `None` reaches here.
    let cli = Cli::parse();
    let Some(command) = cli.command else {
        return ExitCode::from(2);
    };
    let ctx = cmd::Ctx { config: cli.config };
    let result = match command {
        Command::Start(a) => cmd::start::run(&ctx, a),
        Command::StopAll => cmd::stop_all::run(&ctx),
        Command::Resume(a) => cmd::resume::run(&ctx, a),
        Command::Read(a) => cmd::read::run(&ctx, a),
        Command::Diff(a) => cmd::diff::run(&ctx, a),
        Command::Approve(a) => cmd::approve::approve(&ctx, a),
        Command::Deny(a) => cmd::approve::deny(&ctx, a),
        Command::Reply(a) => cmd::approve::reply(&ctx, a),
        Command::Nudge(a) => cmd::approve::nudge(&ctx, a),
        Command::Say(a) => cmd::approve::say(&ctx, a), // operator broadcast
        Command::Export(a) => cmd::export::run(&ctx, a),
        Command::Replay(a) => cmd::replay::run(&ctx, a),
        Command::Run(a) => cmd::run::run(&ctx, a), // v0 Task 14
        Command::Upgrade(a) => cmd::upgrade::run(a), // v1 Task 1
        Command::Serve(a) => cmd::serve::run(&ctx, a), // v1 Task 9
        Command::Chronicle(a) => cmd::chronicle::run(&ctx, a), // chronicle backfill
        Command::World(a) => cmd::world::run(&ctx, a), // v3.2 Task 4
        Command::Retire(a) => cmd::retire::run(&ctx, a), // retire-room
    };
    match result {
        Ok(exit) => ExitCode::from(exit.code()),
        Err(msg) => {
            eprintln!("room: {msg}");
            ExitCode::from(1)
        }
    }
}
