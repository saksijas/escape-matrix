//! v2.1 Task 2 (ruling O-R4): the room's basic mechanics as tools
//! ([`room_tools::tools::ROOM_TOOLS`]) for every living persona.
//!
//! Ruling D5 fixed `tools_allowed` at birth, for scarce capabilities. The
//! room-mechanics tools are not scarce: a new birth gets them in its
//! `tools_allowed` ([`room_tools::tools::with_room_tools`]), and whenever a
//! room is taken up (`Engine::resume`) each living persona that lacks one
//! is granted it once by `persona.tools_granted` (`system/tools`). Its
//! `persona.born` is untouched; `Store::living_personas` reads the birth
//! list plus the grants, and the gateway's allowlist is built from that.
//! Once granted, a persona holds the tool, so it is never granted again.
//! A tool added to `ROOM_TOOLS` later (v2.1 Tasks 3 to 5) is granted the
//! same way at the next start.

use room_core::event::Actor;
use room_core::kinds::{EventKind, PersonaToolsGranted};
use room_tools::tools::missing_room_tools;

use crate::engine::{Engine, EngineError};

/// The actor of `persona.tools_granted`.
pub const ACTOR: &str = "tools";

/// See the module docs. Writes nothing when every living persona holds
/// every room tool.
pub fn reconcile(engine: &mut Engine) -> Result<(), EngineError> {
    let living = engine.store.lock().living_personas(&engine.room_id)?;
    for p in living {
        let tools = missing_room_tools(&p.tools_allowed);
        if tools.is_empty() {
            continue;
        }
        let body = EventKind::PersonaToolsGranted(PersonaToolsGranted {
            persona_id: p.persona_id,
            tools,
        });
        engine.append(engine.event_now(Actor::system(ACTOR), body))?;
    }
    Ok(())
}
