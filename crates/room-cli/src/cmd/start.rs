//! `room start` (design §5.2, §5.8; ruling D4, v1 Task 1: up to
//! `world.room_cap` rooms).

use std::path::PathBuf;

use clap::Args;
use room_core::id::{IdGen, RoomId, UlidGen, prefix};
use room_core::time::{Clock, SystemClock};
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;

use super::{CmdResult, Ctx, Exit, boot, load_config, open_store, run_room, try_lock, with_mock};

#[derive(Debug, Args)]
pub struct StartArgs {
    /// The new room's id (default `room_<ULID>`).
    #[arg(long)]
    pub room_id: Option<String>,
    /// The one starter nudge: lands as the Moderator's first memory.
    #[arg(long)]
    pub nudge: Option<String>,
    /// Run at most this many days, then stop the process; the room stays
    /// alive and `room resume` continues it (ruling D19). Without it the
    /// room runs until the kill switch, a budget wall or collapse. `0` sets
    /// the room up without running it (then `room nudge`, `room resume`).
    #[arg(long)]
    pub days: Option<u32>,
    /// The room's rng seed (default: from the clock); recorded in
    /// `room.started`.
    #[arg(long)]
    pub seed: Option<u64>,
    /// The price table.
    #[arg(long, default_value = "seeds/prices.json")]
    pub prices: PathBuf,
    /// Serve every model provider from this mock fixture (no network, no
    /// spend). Search is off unless `search.base_url` is `mock://`.
    #[arg(long)]
    pub mock: Option<String>,
}

pub fn run(ctx: &Ctx, a: StartArgs) -> CmdResult {
    // Fix round 1: the id names the export directory, so it must be a safe
    // file name; checked before anything is touched.
    let room_id = new_room_id(a.room_id)?;
    let cfg = with_mock(load_config(&ctx.config)?, a.mock.as_deref());
    // Prices and keys are checked before the DB is touched.
    let boot = boot(cfg, &a.prices, a.mock.is_some())?;
    let cfg = &boot.cfg;
    let seeds = load_cast(cfg)?;
    let store = open_store(cfg, false)?;
    let Some(_lock) = try_lock(cfg)? else {
        return Err(format!(
            "another room process is running {}; `room resume` ends its intervention \
             window, `room stop-all` stops it",
            cfg.paths.db
        ));
    };
    // Ruling D4, checked before the kill switch is cleared so a refused
    // start (say, a supervisor restarting it) never undoes `stop-all`.
    // v1 Task 1: refuse the room twice, or more than `world.room_cap` rooms.
    let rooms = store.room_ids().map_err(|e| e.to_string())?;
    if rooms.contains(&room_id) {
        return Err(format!(
            "room.db already holds room {room_id}; use `room resume`"
        ));
    }
    let cap = cfg.knobs.world.room_cap;
    if rooms.len() >= usize::try_from(cap).unwrap_or(usize::MAX) {
        let held: Vec<String> = rooms.iter().map(ToString::to_string).collect();
        return Err(format!(
            "room.db already holds {} room(s) ({}), the world.room_cap of {cap}; use `room resume`",
            rooms.len(),
            held.join(", ")
        ));
    }
    boot.kill
        .clear_for_start()
        .map_err(|e| format!("clear the kill switch {}: {e}", boot.kill.path().display()))?;
    let days = a.days;
    let engine = begin(store, boot, seeds, room_id.clone(), a.seed, a.nudge)?;
    if days == Some(0) {
        println!(
            "room {room_id} is set up and day 1 has not started; `room nudge \"…\"` adds the \
             starter nudge, `room resume` runs it"
        );
        return Ok(Exit::Ok);
    }
    run_room(engine, days)
}

// v0 Task 14: shared with `room run`.
/// `Engine::start` with production seed defaults; prints the start line.
pub(super) fn begin(
    store: room_store::Store,
    boot: super::Boot,
    seeds: Vec<room_core::seed::Seed>,
    room_id: RoomId,
    seed: Option<u64>,
    nudge: Option<String>,
) -> Result<Engine, String> {
    let clock = SystemClock;
    let rng_seed =
        seed.unwrap_or_else(|| u64::try_from(clock.now().unix_millis()).unwrap_or_default());
    let engine = Engine::start(
        store,
        &boot.cfg,
        boot.router,
        boot.search,
        boot.kill,
        RoomSetup {
            room_id: room_id.clone(),
            rng_seed,
            seeds,
            nudge,
        },
    )
    .map_err(|e| e.to_string())?;
    println!("room {room_id} started (rng seed {rng_seed})");
    Ok(engine)
}

/// The room id `--room-id` names (checked as a safe file name: it names
/// the export directory), or a fresh `room_<ULID>`.
pub(super) fn new_room_id(given: Option<String>) -> Result<RoomId, String> {
    Ok(match given {
        Some(r) => RoomId::new(room_engine::export::file_id(&r).map_err(|e| e.to_string())?),
        None => RoomId::new(UlidGen::new(std::sync::Arc::new(SystemClock)).next_id(prefix::ROOM)),
    })
}

/// `paths.seeds`, loaded: the cast a new room draws from.
pub(super) fn load_cast(
    cfg: &room_core::config::OuterConfig,
) -> Result<Vec<room_core::seed::Seed>, String> {
    // Ruling D41: resolved against the config file's directory.
    let Some(seeds_dir) = cfg.seeds_dir() else {
        return Err("room.toml has no paths.seeds: a new room draws the cast from it".into());
    };
    load_seeds(&seeds_dir).map_err(|e| format!("seeds {}: {e}", seeds_dir.display()))
}
