//! `room run` (v0 Task 14; ruling D21): what the systemd unit runs.
//!
//! - room.db holds no room: start one, as `room start` does — except that
//!   a pulled kill switch is refused, not cleared;
//! - it holds one: continue it, as `room resume` does, recorded as the
//!   system's restart (`Engine::resume_as(Resumer::Restart)`), which never
//!   answers an open intervention window for the operator;
//! - stop-all is pulled: refused, exit 4, nothing written and the kill file
//!   left in place. Only the operator's `room resume` releases it (D20), so
//!   no automatic restart can undo the emergency brake;
//! - the room has ended (collapsed): refused, exit 5, nothing written.
//!
//! The unit's `RestartPreventExitStatus` lists 3, 4 and 5.

use std::path::PathBuf;

use clap::Args;
use room_engine::engine::{Engine, Resumer};

use super::start::{begin, load_cast, new_room_id};
use super::{
    CmdResult, Ctx, Exit, boot, ended_reason, kill_switch, load_config, open_store, resolve_room,
    run_room, try_lock, with_mock,
};

#[derive(Debug, Args)]
pub struct RunArgs {
    /// The room: its id when `run` starts one (default `room_<ULID>`), or
    /// which room to continue (default: the DB's only room).
    #[arg(long)]
    pub room_id: Option<String>,
    /// Run at most this many days, then stop the process; the room stays
    /// alive (ruling D19). Without it: until stop-all, an unfreeable budget
    /// wall or collapse.
    #[arg(long)]
    pub days: Option<u32>,
    /// The price table.
    #[arg(long, default_value = "seeds/prices.json")]
    pub prices: PathBuf,
    /// Serve every model provider from this mock fixture.
    #[arg(long)]
    pub mock: Option<String>,
}

fn refuse_killed(kill: &room_tools::KillSwitch) -> CmdResult {
    eprintln!(
        "room: stop-all is pulled ({}); `room run` never releases it. `room resume` releases \
         it as the operator's recorded act and continues the room",
        kill.path().display()
    );
    Ok(Exit::Killed)
}

pub fn run(ctx: &Ctx, a: RunArgs) -> CmdResult {
    let cfg = with_mock(load_config(&ctx.config)?, a.mock.as_deref());
    // The brake first: nothing is read, built or written past it.
    let kill = kill_switch(&cfg);
    if kill.is_pulled() {
        return refuse_killed(&kill);
    }
    if let Some(r) = &a.room_id {
        room_engine::export::file_id(r).map_err(|e| e.to_string())?;
    }
    let boot = boot(cfg, &a.prices, a.mock.is_some())?;
    let cfg = &boot.cfg;
    let store = open_store(cfg, false)?;
    let Some(_lock) = try_lock(cfg)? else {
        return Err(format!(
            "another room process is running {}; `room stop-all` stops it",
            cfg.paths.db
        ));
    };
    // Pulled while this process booted: still refused.
    if kill.is_pulled() {
        return refuse_killed(&kill);
    }
    let rooms = store.room_ids().map_err(|e| e.to_string())?;
    if rooms.is_empty() {
        let seeds = load_cast(cfg)?;
        let room_id = new_room_id(a.room_id)?;
        let engine = begin(store, boot, seeds, room_id, None, None)?;
        if a.days == Some(0) {
            return Ok(Exit::Ok);
        }
        return run_room(engine, a.days);
    }
    let room = resolve_room(&store, a.room_id.as_deref())?;
    if let Some((reason, days)) = ended_reason(&store, &room)? {
        eprintln!(
            "room: room {room} has ended ({reason} after day {days}); an ended room does not \
             run again"
        );
        return Ok(Exit::Ended);
    }
    let engine = Engine::resume_as(
        store,
        cfg,
        boot.router,
        boot.search,
        boot.kill,
        room.clone(),
        Resumer::Restart,
    )
    .map_err(|e| e.to_string())?;
    println!(
        "room {room} continued at day {}, round {}",
        engine.day, engine.round
    );
    if a.days == Some(0) {
        return Ok(Exit::Ok);
    }
    run_room(engine, a.days)
}
