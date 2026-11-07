//! `room export [--room-id <id> | --all]` (design §5.8).
//!
//! One room: `<data dir>/<paths.exports>/<room>/`. `--all`: every room
//! under `<data dir>/<paths.exports>/full/<YYYY-MM-DD>/<room>/` (the daily
//! full export). The data dir is the directory of `paths.db`. Final
//! whole-branch review M1: either way the events that name no room go to
//! `_shared/events.jsonl` beside the room directories.

use clap::Args;
use room_engine::export;

use super::{CmdResult, Ctx, Exit, data_dir, load_config, load_traits, open_store, resolve_room};

#[derive(Debug, Args)]
pub struct ExportArgs {
    /// The room (default: the DB's only room).
    #[arg(long, conflicts_with = "all")]
    pub room_id: Option<String>,
    /// Every room, under `full/<date>/`.
    #[arg(long)]
    pub all: bool,
}

pub fn run(ctx: &Ctx, a: ExportArgs) -> CmdResult {
    let cfg = load_config(&ctx.config)?;
    let mut store = open_store(&cfg, true)?;
    store.set_traits(load_traits(&cfg)?); // v2.2 Task 5: the reports' `## Traits`
    let root = data_dir(&cfg).join(&cfg.paths.exports);
    if a.all {
        let dirs = export::write_all(&store, &root).map_err(|e| e.to_string())?;
        for d in dirs {
            println!("exported {}", d.display());
        }
        return Ok(Exit::Ok);
    }
    let room = resolve_room(&store, a.room_id.as_deref())?;
    // Fix round 1: the room id becomes a directory name.
    let out = root.join(export::room_dir_name(&room).map_err(|e| e.to_string())?);
    let files = export::write_bundle(&store, &room, &out).map_err(|e| e.to_string())?;
    println!("exported {} files to {}", files.len(), out.display());
    // M1: the room-less events (`store.upgraded`, `digest.*`).
    let shared = root.join(export::SHARED_DIR);
    export::write_shared(&store, &shared).map_err(|e| e.to_string())?;
    println!("exported the shared events to {}", shared.display());
    Ok(Exit::Ok)
}
