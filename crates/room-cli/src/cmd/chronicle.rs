//! `room chronicle --day N` (chronicle backfill): the daily story of an
//! ended day that has none (it ended before the chronicler existed, or its
//! call failed), told by the same chronicler (`room_engine::chronicle::
//! backfill`), one day after another, each its own call through the
//! budget gate. The report file of each told day is rewritten.
//!
//! Like `room approve|reply|nudge`, it runs beside a live `room run`: it
//! takes no room lock and writes only appends (the operator's
//! `chronicle.requested`, then the chronicler's call and its record), none
//! of which the running day loop reads. Unlike them it calls a model, so
//! it boots the router like `room resume` does (keys from env, prices).

use std::path::PathBuf;

use clap::Args;
use room_engine::chronicle::{Backfilled, Told, backfill, backfill_refusal};
use room_engine::engine::Engine;
use room_llm::{BudgetGate, GateCaps};

use super::{CmdResult, Ctx, Exit, boot, load_config, open_store, resolve_room, with_mock};

#[derive(Debug, Args)]
pub struct ChronicleArgs {
    /// An ended day to tell (repeat for several).
    #[arg(long)]
    pub day: Vec<u32>,
    /// A range of ended days to tell, e.g. `1-5`.
    #[arg(long, value_parser = parse_days)]
    pub days: Option<Days>,
    /// The room (default: the DB's only room).
    #[arg(long)]
    pub room_id: Option<String>,
    /// The price table.
    #[arg(long, default_value = "seeds/prices.json")]
    pub prices: PathBuf,
    /// Serve every model provider from this mock fixture.
    #[arg(long)]
    pub mock: Option<String>,
}

/// `--days A-B` (or a single `N`).
#[derive(Debug, Clone, Copy)]
pub struct Days(u32, u32);

fn parse_days(s: &str) -> Result<Days, String> {
    let num = |t: &str| {
        t.trim()
            .parse::<u32>()
            .map_err(|_| format!("`{s}` is not a day range like 1-5"))
    };
    let (a, b) = match s.split_once('-') {
        Some((a, b)) => (num(a)?, num(b)?),
        None => (num(s)?, num(s)?),
    };
    if a == 0 || a > b {
        return Err(format!("`{s}` is not a day range like 1-5"));
    }
    Ok(Days(a, b))
}

/// The days asked for, in order, each once.
fn days(a: &ChronicleArgs) -> Result<Vec<u32>, String> {
    let mut out: Vec<u32> = a.day.clone();
    if let Some(Days(from, to)) = a.days {
        out.extend(from..=to);
    }
    out.sort_unstable();
    out.dedup();
    if out.is_empty() {
        return Err("name the days to tell: --day N (repeatable) or --days A-B".into());
    }
    Ok(out)
}

pub fn run(ctx: &Ctx, a: ChronicleArgs) -> CmdResult {
    let days = days(&a)?;
    let cfg = with_mock(load_config(&ctx.config)?, a.mock.as_deref());
    // Prices and keys before anything is written.
    let boot = boot(cfg, &a.prices, a.mock.is_some())?;
    let cfg = &boot.cfg;
    let store = open_store(cfg, true)?;
    let room = resolve_room(&store, a.room_id.as_deref())?;
    let gate = BudgetGate::new(store, GateCaps::of(cfg));
    let mut engine = Engine::attach(gate, cfg, boot.router, boot.search, boot.kill, room.clone())
        .map_err(|e| e.to_string())?;
    // Every day is checked before the first call: a refusal writes nothing.
    backfill_refusal(&engine, &days).map_err(|e| e.to_string())?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("tokio runtime: {e}"))?;
    let mut failed = 0;
    for day in days {
        let done = rt
            .block_on(backfill(&mut engine, day))
            .map_err(|e| format!("room {room} day {day}: {e}"))?;
        match done {
            Backfilled::AlreadyWritten => {
                println!("room {room} day {day}: already has its story; nothing to do");
            }
            Backfilled::NoTurns => {
                println!("room {room} day {day}: nobody spoke; nothing to tell");
            }
            Backfilled::Told { told, report } => {
                let report = report.map_or_else(
                    || "no report file covers it yet".to_owned(),
                    |p| format!("report rewritten: {p}"),
                );
                match told {
                    Told::Written => {
                        println!("room {room} day {day}: chronicle.written; {report}");
                    }
                    Told::Failed(reason) => {
                        failed += 1;
                        eprintln!(
                            "room {room} day {day}: chronicle.failed ({reason}); {report}; \
                             it may be asked again"
                        );
                    }
                }
            }
        }
    }
    if failed > 0 {
        return Err(format!(
            "{failed} day(s) got no story (chronicle.failed above)"
        ));
    }
    Ok(Exit::Ok)
}
