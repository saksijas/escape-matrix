//! Mustafa's writes (design §5.1): `room approve|deny|reply <action>`,
//! `room nudge "<text>"` and (operator broadcast) `room say "<text>"`. Each is a single operator append (or one
//! transaction) on the room DB; none needs the room process or a key, and
//! the store refuses these kinds from any actor but the operator.

use clap::Args;
use room_core::id::ActionId;
use room_engine::actions;

use super::{CmdResult, Ctx, Exit, load_config, open_store, resolve_room};

#[derive(Debug, Args)]
pub struct DecideArgs {
    /// The action id (`room read actions` lists them).
    pub action: String,
    /// A note kept with the decision.
    #[arg(long)]
    pub note: Option<String>,
}

#[derive(Debug, Args)]
pub struct ReplyArgs {
    pub action: String,
    /// Lands as the requesting persona's `from_human` memory.
    pub text: String,
}

#[derive(Debug, Args)]
pub struct NudgeArgs {
    /// Lands as the Moderator's first memory.
    pub text: String,
    /// The room (default: the DB's only room).
    #[arg(long)]
    pub room_id: Option<String>,
}

// Operator broadcast (2026-11-07)
#[derive(Debug, Args)]
pub struct SayArgs {
    /// Shown once to every persona living now, in its next turn, and kept
    /// as its `from_human` memory.
    pub text: String,
    /// The room (default: the DB's only room).
    #[arg(long)]
    pub room_id: Option<String>,
}

fn store(ctx: &Ctx) -> Result<room_store::Store, String> {
    open_store(&load_config(&ctx.config)?, true)
}

pub fn approve(ctx: &Ctx, a: DecideArgs) -> CmdResult {
    let mut s = store(ctx)?;
    let id = ActionId::new(a.action.as_str());
    let e = actions::approve(&mut s, &id, a.note).map_err(|e| e.to_string())?;
    println!("{id} approved ({})", e.id);
    Ok(Exit::Ok)
}

pub fn deny(ctx: &Ctx, a: DecideArgs) -> CmdResult {
    let mut s = store(ctx)?;
    let id = ActionId::new(a.action.as_str());
    let e = actions::deny(&mut s, &id, a.note).map_err(|e| e.to_string())?;
    println!("{id} denied ({})", e.id);
    Ok(Exit::Ok)
}

pub fn reply(ctx: &Ctx, a: ReplyArgs) -> CmdResult {
    let mut s = store(ctx)?;
    let id = ActionId::new(a.action.as_str());
    let memory = actions::reply(&mut s, &id, &a.text).map_err(|e| e.to_string())?;
    println!("reply to {id} recorded as memory {memory}");
    Ok(Exit::Ok)
}

pub fn nudge(ctx: &Ctx, a: NudgeArgs) -> CmdResult {
    let mut s = store(ctx)?;
    let room = resolve_room(&s, a.room_id.as_deref())?;
    let memory = actions::nudge(&mut s, &room, &a.text).map_err(|e| e.to_string())?;
    println!("nudge recorded as the Moderator's memory {memory}");
    Ok(Exit::Ok)
}

// Operator broadcast (2026-11-07)
pub fn say(ctx: &Ctx, a: SayArgs) -> CmdResult {
    let mut s = store(ctx)?;
    let room = resolve_room(&s, a.room_id.as_deref())?;
    let memories = actions::say(&mut s, &room, &a.text).map_err(|e| e.to_string())?;
    println!(
        "said to {room}: {} living persona(s) will see it in their next turn",
        memories.len()
    );
    Ok(Exit::Ok)
}
