//! retire-room: `room retire --room-id <ROOM> --reason <TEXT>`, the
//! operator's way to end one room for good. One operator append
//! (`room.ended {reason: retired}`); history is never rewritten.
//!
//! It takes the room lock, like `room run`, so it is refused while a
//! `room run` holds the DB (the lock is per DB, not per room: there is no
//! way to tell which rooms a live run is running). Stop the run first
//! (`room stop-all`), retire, then `room run` again.

use clap::Args;
use room_core::id::RoomId;
use room_core::kinds::EventKind;
use room_engine::actions;

use super::{CmdResult, Ctx, Exit, load_config, locked_out, open_store_locked, try_lock};

#[derive(Debug, Args)]
pub struct RetireArgs {
    /// The room to end for good.
    #[arg(long)]
    pub room_id: String,
    /// Why; recorded on the `room.ended` event.
    #[arg(long)]
    pub reason: String,
}

pub fn run(ctx: &Ctx, a: RetireArgs) -> CmdResult {
    let cfg = load_config(&ctx.config)?;
    let Some(lock) = try_lock(&cfg)? else {
        return Err(locked_out(&cfg, "`room stop-all` stops it; then retire"));
    };
    let mut s = open_store_locked(&cfg, true, &lock)?;
    let room = RoomId::new(a.room_id.as_str());
    let ev = actions::retire(&mut s, &room, &a.reason).map_err(|e| e.to_string())?;
    let days = match &ev.body {
        EventKind::RoomEnded(r) => r.days,
        _ => 0,
    };
    println!("room {room} retired on its day {} ({})", days, ev.id);
    Ok(Exit::Ok)
}
