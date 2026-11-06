//! `room resume` (design §5.6; rulings D4, D14, D18).
//!
//! Two cases, told apart by the room DB's process lock:
//! - another process is running the room (it holds the lock) and waits in
//!   an intervention window: record the operator's answer as one
//!   `room.resumed` ([`room_engine::human::end_window`]) and exit; that
//!   process sees it on its next poll. No key is needed for this.
//! - no process runs it: continue the room from its event log
//!   (`Engine::resume`) and run it, like `room start` does.

use std::path::PathBuf;

use clap::Args;
use room_engine::engine::{Engine, EngineError};

use super::{
    CmdResult, Ctx, Exit, boot, db_path, ended_reason, kill_switch, load_config, open_store,
    resolve_room, run_room, try_lock, with_mock,
};

#[derive(Debug, Args)]
pub struct ResumeArgs {
    /// The room (default: the DB's only room).
    #[arg(long)]
    pub room_id: Option<String>,
    /// Run at most this many more days, then stop the process; the room
    /// stays alive (ruling D19). `0` records the resume and runs nothing.
    #[arg(long)]
    pub days: Option<u32>,
    /// The price table.
    #[arg(long, default_value = "seeds/prices.json")]
    pub prices: PathBuf,
    /// Serve every model provider from this mock fixture.
    #[arg(long)]
    pub mock: Option<String>,
}

pub fn run(ctx: &Ctx, a: ResumeArgs) -> CmdResult {
    let cfg = with_mock(load_config(&ctx.config)?, a.mock.as_deref());

    // A running process waiting in a window: answer it, nothing else.
    let mut lock = None;
    if db_path(&cfg).exists() {
        match try_lock(&cfg)? {
            Some(l) => lock = Some(l),
            None => {
                let mut store = open_store(&cfg, true)?;
                let room = resolve_room(&store, a.room_id.as_deref())?;
                return match room_engine::human::end_window(&mut store, &room) {
                    Ok(e) => {
                        println!(
                            "room {room}: recorded room.resumed ({}); the waiting process goes on",
                            e.id
                        );
                        Ok(Exit::Ok)
                    }
                    Err(EngineError::NoWindow(_)) => Err(format!(
                        "another process is running room {room} and is not waiting in an \
                         intervention window; nothing to resume"
                    )),
                    Err(e) => Err(e.to_string()),
                };
            }
        }
    }

    // Prices and keys before anything is written.
    let boot = boot(cfg, &a.prices, a.mock.is_some())?;
    let cfg = &boot.cfg;
    let store = open_store(cfg, true)?;
    let _lock = match lock {
        Some(l) => l,
        None => try_lock(cfg)?
            .ok_or_else(|| "another room process started meanwhile; try again".to_owned())?,
    };
    let room = resolve_room(&store, a.room_id.as_deref())?;
    // D14: `Collapsed` (like a finished run) is final.
    if let Some((reason, days)) = ended_reason(&store, &room)? {
        return Err(format!(
            "room {room} has ended ({reason} after day {days}); an ended room does not resume"
        ));
    }
    // Ruling D20: `room resume` is the operator's decision to release
    // `stop-all`. The release is recorded first, then the file removed.
    let mut store = store;
    let kill = kill_switch(cfg);
    if kill.is_pulled() {
        let e = room_engine::actions::release_stop_all(&mut store, &room, &kill)
            .map_err(|e| e.to_string())?;
        println!(
            "room {room}: stop-all released ({}); {} removed",
            e.id,
            kill.path().display()
        );
    }
    // `cfg` builds nothing here (the router and search came from `boot`);
    // `Engine::resume` reads from it only the operational paths
    // (`paths.seeds`, `paths.exports`), `search.kind`, and the live caps
    // it compares with the recorded ones. The room's knobs come from its
    // `room.started` snapshot.
    let engine = Engine::resume(
        store,
        cfg,
        boot.router,
        boot.search,
        boot.kill,
        room.clone(),
    )
    .map_err(|e| e.to_string())?;
    println!(
        "room {room} resumed at day {}, round {}",
        engine.day, engine.round
    );
    if a.days == Some(0) {
        return Ok(Exit::Ok);
    }
    run_room(engine, a.days)
}
