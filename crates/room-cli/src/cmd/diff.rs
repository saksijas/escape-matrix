//! `room diff persona <id> <vA> <vB>` (design §5.8).

use clap::{Args, Subcommand};
use room_core::id::PersonaId;
use room_engine::export::persona_versions;

use super::{CmdResult, Ctx, Exit, load_config, open_store, resolve_room};

#[derive(Debug, Args)]
pub struct DiffArgs {
    #[command(subcommand)]
    pub what: DiffWhat,
    /// The room (default: the DB's only room).
    #[arg(long, global = true)]
    pub room_id: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum DiffWhat {
    /// Two versions of a persona's philosophy, as a unified diff.
    Persona {
        id: String,
        /// `v3` or `3`.
        from: String,
        to: String,
    },
}

fn version(s: &str) -> Result<u32, String> {
    s.strip_prefix('v')
        .unwrap_or(s)
        .parse()
        .map_err(|_| format!("{s:?} is not a version (v1, v2, …)"))
}

pub fn run(ctx: &Ctx, a: DiffArgs) -> CmdResult {
    let cfg = load_config(&ctx.config)?;
    let store = open_store(&cfg, true)?;
    let room = resolve_room(&store, a.room_id.as_deref())?;
    let DiffWhat::Persona { id, from, to } = a.what;
    let (va, vb) = (version(&from)?, version(&to)?);
    let versions =
        persona_versions(&store, &room, &PersonaId::new(id.as_str())).map_err(|e| e.to_string())?;
    let text = |v: u32| -> Result<String, String> {
        versions
            .iter()
            .find(|x| x["version"].as_u64() == Some(u64::from(v)))
            .and_then(|x| x["philosophy"].as_str().map(str::to_owned))
            .ok_or_else(|| format!("{id} has no version v{v} in room {room}"))
    };
    let (a_text, b_text) = (text(va)?, text(vb)?);
    print!(
        "{}",
        room_engine::philosophy::diff(&a_text, &b_text, va, vb)
    );
    Ok(Exit::Ok)
}
