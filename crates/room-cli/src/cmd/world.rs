//! v3.2 Task 4 (Mustafa 2026-11-09): `room world …`, the operator's world
//! desk. Each is one operator append (or one transaction) on the room DB,
//! safe beside a running `room run`, like `room approve`. Nothing a persona
//! or the room process can reach calls these; the store refuses `world.*`
//! and a world claim's settlement from any actor but the operator.

use clap::{Args, Subcommand};
use room_core::id::RoomId;
use room_engine::world;

use super::{CmdResult, Ctx, Exit, load_config, open_store};

#[derive(Debug, Args)]
pub struct WorldArgs {
    #[command(subcommand)]
    pub what: WorldWhat,
}

#[derive(Debug, Subcommand)]
pub enum WorldWhat {
    /// The outside world pays a room: new coins into its treasury.
    Profit {
        room: String,
        coins: u32,
        /// Shown to every resident once, with the amount.
        #[arg(long)]
        reason: String,
    },
    /// The room loses coins from its treasury (at most what it holds).
    Loss {
        room: String,
        coins: u32,
        #[arg(long)]
        reason: String,
    },
    /// Change a price of the room's `economy` rule (beat, note, web_search,
    /// email, birth). Written by `system/world`; a resume never changes it back.
    Cost {
        room: String,
        knob: String,
        value: u32,
        #[arg(long)]
        reason: String,
    },
    /// List the work claims sent to the world that have no answer yet.
    Claims {
        #[arg(long)]
        room: Option<String>,
    },
    /// Answer a world claim: --pay its ask pays in full, less is a
    /// counteroffer, 0 refuses. New coins to the claimant.
    Settle {
        claim: String,
        #[arg(long)]
        pay: u32,
        #[arg(long)]
        reason: String,
    },
}

pub fn run(ctx: &Ctx, a: WorldArgs) -> CmdResult {
    let mut s = open_store(&load_config(&ctx.config)?, true)?;
    let e = |e: room_engine::engine::EngineError| e.to_string();
    match a.what {
        WorldWhat::Profit {
            room,
            coins,
            reason,
        } => {
            let ev =
                world::profit(&mut s, &RoomId::new(room.as_str()), coins, &reason).map_err(e)?;
            println!(
                "{room}: the world paid {coins} coins into the treasury ({})",
                ev.id
            );
        }
        WorldWhat::Loss {
            room,
            coins,
            reason,
        } => {
            let ev = world::loss(&mut s, &RoomId::new(room.as_str()), coins, &reason).map_err(e)?;
            let taken = match &ev.body {
                room_core::kinds::EventKind::WorldLoss(l) => l.amount,
                _ => 0,
            };
            println!(
                "{room}: the treasury lost {taken} coins ({coins} asked) ({})",
                ev.id
            );
        }
        WorldWhat::Cost {
            room,
            knob,
            value,
            reason,
        } => {
            let ev = world::cost(&mut s, &RoomId::new(room.as_str()), &knob, value, &reason)
                .map_err(e)?;
            println!("{room}: {knob} now costs {value} ({})", ev.id);
        }
        WorldWhat::Claims { room } => {
            let r = room.map(|r| RoomId::new(r.as_str()));
            let open = world::open_claims(&s, r.as_ref()).map_err(e)?;
            if open.is_empty() {
                println!("no world claim is waiting");
            }
            for (room, c) in open {
                println!(
                    "{}\t{room}\t{}\tday {}\tasks {}\twhat: {}\twhere: {}",
                    c.filed.claim_id,
                    c.claimant,
                    c.day,
                    c.filed.ask,
                    one_line(&c.filed.what),
                    one_line(&c.filed.pointer)
                );
            }
        }
        WorldWhat::Settle { claim, pay, reason } => {
            let ev = world::settle_claim(&mut s, &claim, pay, &reason).map_err(e)?;
            let (paid, ask) = match &ev.body {
                room_core::kinds::EventKind::ClaimSettled(c) => (c.paid, c.ask),
                _ => (0, 0),
            };
            println!("{claim}: paid {paid} of {ask} ({})", ev.id);
        }
    }
    Ok(Exit::Ok)
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
