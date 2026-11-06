//! `room replay <room-id> [--until <seq>] [--from events.jsonl] --into <path>`
//! (design §5.8, §7): rebuilds every projection in a fresh DB from the
//! room's events alone — from this DB's log, or from an exported
//! `events.jsonl`. The events keep their seq, id and ts; the tables are
//! filled by the same projection code as live appends, so the new DB's
//! dump equals the live one (up to `--until`).
//!
//! Final whole-branch review M1: the events that name no room
//! (`store.upgraded`, the R3 marker, and `digest.*`) are replayed too:
//! from this DB's log, or from the export's `_shared/events.jsonl` beside
//! the room's directory, so a rebuilt upgraded DB keeps its marker.

use std::path::PathBuf;
use std::sync::Arc;

use clap::Args;
use room_core::id::{SessionId, UlidGen};
use room_core::time::{Clock, SystemClock};
use room_engine::export;
use room_store::Store;

use super::{CmdResult, Ctx, Exit, load_config, open_store};

#[derive(Debug, Args)]
pub struct ReplayArgs {
    pub room_id: String,
    /// Stop after this seq.
    #[arg(long)]
    pub until: Option<u64>,
    /// Read the events from this `events.jsonl` instead of the DB (and the
    /// room-less ones from `../_shared/events.jsonl` beside it, if there).
    #[arg(long)]
    pub from: Option<PathBuf>,
    /// The new database (must not exist).
    #[arg(long)]
    pub into: PathBuf,
}

pub fn run(ctx: &Ctx, a: ReplayArgs) -> CmdResult {
    if a.into.exists() {
        return Err(format!(
            "{} exists; replay writes only into a new database",
            a.into.display()
        ));
    }
    let session = SessionId::new(a.room_id.as_str());
    let events = match &a.from {
        Some(path) => export::read_exported(path).map_err(|e| e.to_string())?,
        None => {
            let cfg = load_config(&ctx.config)?;
            let store = open_store(&cfg, true)?;
            let mut events = store.session_events(&session).map_err(|e| e.to_string())?;
            events.extend(store.roomless_events().map_err(|e| e.to_string())?);
            events.sort_by_key(|e| e.seq);
            events
        }
    };
    if !events
        .iter()
        .any(|e| e.session_id.as_ref() == Some(&session))
    {
        return Err(format!("no events of room {} to replay", a.room_id));
    }
    let events: Vec<_> = events
        .into_iter()
        .filter(|e| e.session_id.is_none() || e.session_id.as_ref() == Some(&session))
        .filter(|e| a.until.is_none_or(|u| e.seq <= u))
        .collect();
    if events.is_empty() {
        return Err(format!("no events of room {} to replay", a.room_id));
    }
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let mut store = Store::open(&a.into, clock.clone(), Arc::new(UlidGen::new(clock)))
        .map_err(|e| format!("open {}: {e}", a.into.display()))?;
    for e in &events {
        store
            .import(e)
            .map_err(|err| format!("replay stopped at seq {}: {err}", e.seq))?;
    }
    println!(
        "replayed {} events of room {} into {} (last seq {})",
        events.len(),
        a.room_id,
        a.into.display(),
        events.last().map_or(0, |e| e.seq)
    );
    Ok(Exit::Ok)
}
