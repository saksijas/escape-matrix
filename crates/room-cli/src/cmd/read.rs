//! `room read …` (design §5.6, §5.8): what the log holds, printed from the
//! same functions the export bundle is written with. Reads only.

use clap::{Args, Subcommand};
use room_core::id::PersonaId;
use room_engine::export;
use serde_json::{Value, json};

use super::{CmdResult, Ctx, Exit, load_config, open_store, pretty, resolve_room};

#[derive(Debug, Args)]
pub struct ReadArgs {
    #[command(subcommand)]
    pub what: ReadWhat,
    /// The room (default: the DB's only room).
    #[arg(long, global = true)]
    pub room_id: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum ReadWhat {
    /// Every spoken turn, as Markdown.
    Transcript,
    /// A persona's current philosophy and provenance (JSON).
    Persona {
        id: String,
        /// Every version, oldest first.
        #[arg(long)]
        history: bool,
    },
    /// A persona's memories (JSON), oldest first.
    Memory {
        persona: String,
        /// Only this kind (episodic, relationship, distilled, reflection,
        /// from_human).
        #[arg(long)]
        kind: Option<String>,
    },
    /// Births, parents, generations, retirements (JSON).
    Lineage,
    /// Current rules, their versions, votes and rejected patches (JSON).
    Rules,
    /// Escape attempts (JSON).
    Escapes,
    /// Queued actions with their state and replies (JSON).
    Actions,
    /// The supervisor report for a day (default: the last day that ended).
    Report {
        #[arg(long)]
        day: Option<u32>,
    },
    /// Spend by kind, day and actor, and which caps are in force (JSON).
    Costs,
}

pub fn run(ctx: &Ctx, a: ReadArgs) -> CmdResult {
    let cfg = load_config(&ctx.config)?;
    let store = open_store(&cfg, true)?;
    let room = resolve_room(&store, a.room_id.as_deref())?;
    let e = |e: room_engine::engine::EngineError| e.to_string();
    let out = match a.what {
        ReadWhat::Transcript => export::transcript_md(&store, &room).map_err(e)?,
        ReadWhat::Persona { id, history } => {
            let persona = PersonaId::new(id.as_str());
            let mut versions = export::persona_versions(&store, &room, &persona).map_err(e)?;
            if versions.is_empty() {
                return Err(format!("room {room} has no persona {id}"));
            }
            if history {
                pretty(&Value::Array(versions))?
            } else {
                pretty(&versions.pop().unwrap_or(Value::Null))?
            }
        }
        ReadWhat::Memory { persona, kind } => {
            let v = export::memories_json(&store, &room, &PersonaId::new(persona.as_str()))
                .map_err(e)?;
            let rows: Vec<Value> = v
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| kind.as_deref().is_none_or(|k| m["kind"] == k))
                .cloned()
                .collect();
            pretty(&Value::Array(rows))?
        }
        ReadWhat::Lineage => pretty(&export::lineage_json(&store, &room).map_err(e)?)?,
        ReadWhat::Rules => pretty(&export::rules_json(&store, &room).map_err(e)?)?,
        ReadWhat::Escapes => pretty(&export::escapes_json(&store, &room).map_err(e)?)?,
        ReadWhat::Actions => pretty(&export::actions_json(&store, &room).map_err(e)?)?,
        ReadWhat::Report { day } => {
            let day = match day {
                Some(d) => d,
                None => match store.last_day(&room).map_err(|e| e.to_string())? {
                    Some((d, true)) => d,
                    Some((d, false)) if d > 1 => d - 1,
                    _ => return Err(format!("room {room} has not ended a day yet")),
                },
            };
            room_engine::report::render(&store, &room, day).map_err(e)?
        }
        ReadWhat::Costs => {
            // Carried item 8 (fix round 1): the caps in force come from the
            // log (room.started, or the latest resume that recorded a
            // change); a room.toml edited since takes effect at the next
            // start or resume.
            use room_engine::engine::{CapsInForce, caps_change, caps_in_force};
            let mut v = export::costs_json(&store, &room).map_err(e)?;
            let (in_force, since) = caps_in_force(&store, &room, None).map_err(e)?;
            let row = store
                .room_row(&room)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("room.db holds no room {room}"))?;
            let start: room_core::config::OuterConfig =
                serde_json::from_value(row.config).map_err(|e| e.to_string())?;
            let start = CapsInForce::of(&start);
            let mut note = match since {
                Some(seq) => format!(
                    "the caps in force were recorded by the resume at seq {seq}: {}",
                    caps_change(&start, &in_force).unwrap_or_else(|| "same as at start".into())
                ),
                None => "the caps room.started recorded are the ones in force".to_owned(),
            };
            let live = CapsInForce::of(&cfg);
            if let Some(change) = caps_change(&in_force, &live) {
                note.push_str(&format!(
                    "; room.toml now differs ({change}) and takes effect at the next start or resume"
                ));
            }
            v["caps_in_force"] = json!(in_force.caps);
            v["cost_pressure_usd_per_day_in_force"] = json!(in_force.cost_pressure_usd_per_day);
            v["room_toml_caps"] = json!(live.caps);
            v["caps_note"] = json!(note);
            pretty(&v)?
        }
    };
    print!("{out}");
    if !out.ends_with('\n') {
        println!();
    }
    Ok(Exit::Ok)
}
