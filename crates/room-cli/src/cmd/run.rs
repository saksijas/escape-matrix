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
//! - an ended (collapsed) room is reported and never run;
//! - v3 Task 9: a room founded and not started (the process stopped
//!   between `room.founded` and its `room.started`) is started
//!   (`Engine::found_with_gate`), and a room founded while this process runs
//!   is started on the spot by the factory `run_rooms` is given. Each prints
//!   `room <id> founded by <founders> from <home>`.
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
use room_engine::rooms::{Plan, RoomFactory, Stop, plan_rooms_for};
use room_llm::{BudgetGate, GateCaps};
use room_store::SharedStore;

use super::start::load_cast;
use super::{
    CmdResult, Ctx, Exit, ServiceOutbox, boot, ended_reason, kill_switch, load_config, locked_out,
    open_store_locked, run_exit, run_rooms_mailing, try_lock, with_mock,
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
    // v2 final fix wave (I4): the lock first, then the open (which may
    // migrate): never migrate a DB another process is running.
    let Some(lock) = try_lock(cfg)? else {
        return Err(locked_out(cfg, "`room stop-all` stops it"));
    };
    let store = open_store_locked(cfg, false, &lock)?;
    // Pulled while this process booted: still refused.
    if kill.is_pulled() {
        return refuse_killed(&kill);
    }
    let plan = plan_rooms_for(
        &store,
        cfg.knobs.world.room_cap,
        &named,
        cfg.neighbours_on(), // v3 Task 6 (R14)
    )
    .map_err(|e| e.to_string())?;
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
    let shared = SharedStore::new(store); // v1 Task 8: the outbox reads it too
    let gate = BudgetGate::new(shared.clone(), GateCaps::of(cfg));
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
                    "room {room} continued at day {}, beat {}",
                    engine.day, engine.round
                );
                engines.push(engine);
            }
            // v3 Task 9 (Review Focus 2)
            Plan::Found { room } => {
                let engine = Engine::found_with_gate(
                    gate.clone(),
                    cfg,
                    router.clone(),
                    boot.search.clone(),
                    boot.kill.clone(),
                    room.clone(),
                )
                .map_err(|e| format!("room {room}: {e}"))?;
                print_founded(&shared, &room)?;
                engines.push(engine);
            }
            Plan::Ended { .. } => {}
        }
    }
    let planned: Vec<RoomId> = engines.iter().map(|e| e.room_id.clone()).collect();
    if a.days == Some(0) {
        return Ok(Exit::Ok);
    }
    // v1 Task 8 (D36): the service mails approved emails; off (one line
    // why) without `[contact]`/`[smtp]`, its env, or in a --mock run.
    let outbox = service_outbox(cfg, &boot.kill, a.mock.is_some()).map(|outbox| ServiceOutbox {
        outbox,
        store: shared.clone(),
    });
    // v3 Task 9: rooms founded during the run start in this process.
    let factory = RoomFactory {
        gate: gate.clone(),
        cfg: cfg.clone(),
        router: router.clone(),
        search: boot.search.clone(),
        kill: boot.kill.clone(),
    };
    let ends = run_rooms_mailing(engines, a.days, outbox, Some(factory))?;
    for end in ends.iter().filter(|e| !planned.contains(&e.room_id)) {
        print_founded(&shared, &end.room_id)?;
    }
    stops.extend(ends.iter().map(|e| e.stop()));
    run_exit(stops)
}

// v3 Task 9
/// `room <id> founded by <founders> from <home>`, for a founded room.
fn print_founded(store: &SharedStore, room: &RoomId) -> Result<(), String> {
    let line =
        room_engine::founding::founded_line(&store.lock(), room).map_err(|e| e.to_string())?;
    if let Some(line) = line {
        println!("{line}");
    }
    Ok(())
}

// v1 Task 8 (D30, D36, §7)
/// The outbox `room run` polls, or `None` with one line saying why it is
/// off (printed once, at start; the rooms run either way). The SMTP env
/// vars are read here, once; the password stays in the mailer and the
/// outbox's scrub list.
fn service_outbox(
    cfg: &room_core::config::OuterConfig,
    kill: &Arc<room_tools::KillSwitch>,
    mock: bool,
) -> Option<room_engine::outbox::Outbox> {
    let off = |why: &str| {
        eprintln!("room: outbox off ({why}); approved emails are not sent and stay approved");
        None
    };
    if mock {
        return off("a --mock run never mails");
    }
    let Some(contact) = &cfg.contact else {
        return off("room.toml has no [contact] to");
    };
    let Some(smtp) = &cfg.smtp else {
        return off("room.toml has no [smtp] section");
    };
    let settings = match room_mail::SmtpSettings::from_lookup(smtp, |n| std::env::var(n).ok()) {
        Ok(s) => s,
        Err(e) => return off(&format!("SMTP settings: {e}")),
    };
    let secrets = settings.secrets();
    let tls = match settings.tls {
        room_core::config::SmtpTls::Starttls => "STARTTLS",
        room_core::config::SmtpTls::Tls => "TLS",
    };
    let mailer = match room_mail::SmtpMailer::new(settings) {
        Ok(m) => m,
        Err(e) => {
            let secrets: Vec<&str> = secrets.iter().map(String::as_str).collect();
            return off(&room_llm::scrub(&e.to_string(), &secrets));
        }
    };
    let digest = cfg.knobs.oversight.email_daily_report;
    println!(
        "room: outbox on: approved emails go to [contact] to over SMTP ({tls}), at most once; \
         daily digest {}",
        if digest { "on" } else { "off" }
    );
    Some(
        room_engine::outbox::Outbox::new(contact.to.clone(), Arc::new(mailer), kill.clone())
            .with_daily_digest(digest)
            .scrubbing(secrets),
    )
}
