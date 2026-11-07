//! v3 Task 2: what a society room (`[society]`) adds around the day. Task 2
//! has the id helper and the tool grants; later tasks add the neighbours
//! block, the budget share and the day-start settlement order.

use room_core::event::Actor;
use room_core::id::{PersonaId, RoomId};
use room_core::kinds::{EventKind, PersonaToolsGranted};
use room_tools::tools::{WEALTH_TOOLS, with_wealth_tools};

use crate::engine::{Engine, EngineError};

/// A persona of another room as the room it is not a resident of writes
/// it: `<persona_id>@<room_id>` (a "qualified id"). The only constructor.
pub fn qualified(room: &RoomId, id: &PersonaId) -> PersonaId {
    PersonaId::new(format!("{id}@{room}"))
}

/// Granted once per living resident at the top of every day: the wealth
/// tools with wealth on (`persona.tools_granted`, `system/tools`). Writes
/// nothing when every resident holds them, or when society is off.
pub fn grant(engine: &mut Engine) -> Result<(), EngineError> {
    if !engine.society.wealth {
        return Ok(());
    }
    let living = engine.store.lock().living_personas(&engine.room_id)?;
    for p in living {
        let tools: Vec<String> = WEALTH_TOOLS
            .iter()
            .filter(|t| !p.tools_allowed.iter().any(|o| o == *t))
            .map(|t| (*t).to_owned())
            .collect();
        if tools.is_empty() {
            continue;
        }
        let body = EventKind::PersonaToolsGranted(PersonaToolsGranted {
            persona_id: p.persona_id,
            tools,
        });
        engine.append(engine.event_now(Actor::system(crate::grants::ACTOR), body))?;
    }
    Ok(())
}

/// `tools` as a new birth records them: with the wealth tools appended
/// while wealth is on, unchanged otherwise.
pub fn born_tools(engine: &Engine, tools: Vec<String>) -> Vec<String> {
    if engine.society.wealth {
        with_wealth_tools(&tools)
    } else {
        tools
    }
}
