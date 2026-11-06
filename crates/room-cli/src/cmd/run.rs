//! `room run` (v0 Task 14; ruling D21): what the systemd unit runs.
//!
//! v1 Task 3 (D24, D34): several rooms in one process.
//! [`room_engine::rooms::plan_rooms`] decides what runs:
//! - every room room.db holds is continued, as `room resume` does,
//!   recorded as the system's restart (`Resumer::Restart`), which never
//!   answers an open intervention window for the operator;
//! - missing rooms are started, up to `world.room_cap`, as `room_<n>`
//!   (`--room-id`, repeatable, names exactly the rooms to run instead).
//!   Room `n`'s rng seed is `room_rng_seed(--seed, n)`, so each draws its
//!   own cast; a pulled kill switch is refused, not cleared;
//! - an ended (collapsed) room is reported and never run.
//!
//! All rooms share one store, one budget gate (the shared caps of this
//! room.toml), one router and the kill switch; each runs as its own tokio
//! task, and the process exits once every room has ended its run.
//!
//! Exits ([`super::run_exit`], `room_engine::rooms::verdict`):
//! - `4` stop-all is pulled: refused at start (nothing written, the kill
//!   file left in place; only the operator's `room resume` releases it,
//!   D20), or it stopped the rooms;
//! - `1` a room failed (a restart continues every room where it was);
//! - `5` every room has collapsed (now or before): nothing is left to run;
//! - `3` a room is parked at a wall no wait can free, and no room is left
//!   running;
//! - `0` the `--days` limit.
//!
//! The unit's `RestartPreventExitStatus` lists 3, 4 and 5.

use std::path::PathBuf;
use std::sync::Arc;

use clap::Args;
use room_core::id::RoomId;
use room_core::time::{Clock, SystemClock};
use room_engine::engine::{Engine, Resumer, RoomSetup};
use room_engine::personas::room_rng_seed;
use room_engine::rooms::{Plan, Stop, plan_rooms};
use room_llm::{BudgetGate, GateCaps};
use room_store::SharedStore;

use super::start::load_cast;
use super::{
    CmdResult, Ctx, Exit, boot, ended_reason, kill_switch, load_config, open_store, run_exit,
    run_rooms, try_lock, with_mock,
};

#[derive(Debug, Args)]
pub struct RunArgs {
    /// v1 Task 3: run exactly these rooms (repeat the flag for several),
    /// starting the ones room.db does not hold. Default: every room it
    /// holds, plus new `room_<n>` rooms up to `world.room_cap`.
    #[arg(long)]
    pub room_id: Vec<String>,
    /// Run at most this many days, then stop the process; the rooms stay
    /// alive (ruling D19). Without it: until stop-all, or until every room
    /// is parked at an unfreeable budget wall or collapsed.
    #[arg(long)]
    pub days: Option<u32>,
    /// v1 Task 3: the base rng seed of the rooms this run starts (default:
    /// from the clock); room `n` is seeded `hash(seed, n)`, recorded in its
    /// `room.started`.
    #[arg(long)]
    pub seed: Option<u64>,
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
    let mut named = vec![];
    for r in &a.room_id {
        named.push(RoomId::new(
            room_engine::export::file_id(r).map_err(|e| e.to_string())?,
        ));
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
    let plan = plan_rooms(&store, cfg.knobs.world.room_cap, &named).map_err(|e| e.to_string())?;
    let mut stops = vec![];
    for p in &plan {
        if let Plan::Ended { room } = p {
            let (reason, days) = ended_reason(&store, room)?.unwrap_or(("?".into(), 0));
            eprintln!(
                "room: room {room} has ended ({reason} after day {days}); an ended room does not \
                 run again"
            );
            stops.push(Stop::Collapsed);
        }
    }
    if stops.len() == plan.len() {
        return run_exit(stops);
    }
    let seeds = if plan.iter().any(|p| matches!(p, Plan::Start { .. })) {
        load_cast(cfg)?
    } else {
        vec![]
    };
    let base = a
        .seed
        .unwrap_or_else(|| u64::try_from(SystemClock.now().unix_millis()).unwrap_or_default());
    // v1 Task 3 (m7): one gate, from this room.toml's shared caps, and one
    // router, for every room.
    let gate = BudgetGate::new(SharedStore::new(store), GateCaps::of(cfg));
    let router = Arc::new(boot.router);
    let mut engines = vec![];
    for p in plan {
        match p {
            Plan::Start { room, index } => {
                let rng_seed = room_rng_seed(base, index);
                let engine = Engine::start_with_gate(
                    gate.clone(),
                    cfg,
                    router.clone(),
                    boot.search.clone(),
                    boot.kill.clone(),
                    RoomSetup {
                        room_id: room.clone(),
                        rng_seed,
                        seeds: seeds.clone(),
                        nudge: None,
                    },
                )
                .map_err(|e| format!("room {room}: {e}"))?;
                println!("room {room} started (rng seed {rng_seed})");
                engines.push(engine);
            }
            Plan::Continue(room) => {
                let engine = Engine::resume_with_gate(
                    gate.clone(),
                    cfg,
                    router.clone(),
                    boot.search.clone(),
                    boot.kill.clone(),
                    room.clone(),
                    Resumer::Restart,
                )
                .map_err(|e| format!("room {room}: {e}"))?;
                println!(
                    "room {room} continued at day {}, round {}",
                    engine.day, engine.round
                );
                engines.push(engine);
            }
            Plan::Ended { .. } => {}
        }
    }
    if a.days == Some(0) {
        return Ok(Exit::Ok);
    }
    let ends = run_rooms(engines, a.days)?;
    stops.extend(ends.iter().map(|e| e.stop()));
    run_exit(stops)
}
