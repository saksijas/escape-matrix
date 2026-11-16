//! The tool schemas a persona's model call carries (design §5.5, §5.10;
//! v0 Task 5).

use room_core::kinds::TIE_WINDOW_DAYS; // v4 Task 2
use room_llm::ToolSpec;
use room_tools::tools::{PROPOSE_ACT, definition, propose_act_with_ties};

/// Exactly the persona's `tools_allowed` (from its `persona.born`), in
/// that order, as the model is sent them. A name outside the registry has
/// no schema and is left out; the gateway denies it like any other
/// unknown tool, so the list the persona sees is the list it may call.
pub fn schemas(tools_allowed: &[String]) -> Vec<ToolSpec> {
    tools_allowed
        .iter()
        .filter_map(|name| definition(name))
        .map(|d| ToolSpec {
            name: d.name.to_owned(),
            description: d.description.to_owned(),
            parameters: d.parameters,
        })
        .collect()
}

// v4 Task 2 (R-C)
/// [`schemas`] for a persona's turn: in a room with `neighbours` on,
/// `propose_act` also names the acts between rooms and says what they do.
/// With it off the list is exactly [`schemas`].
pub fn turn_schemas(tools_allowed: &[String], neighbours: bool) -> Vec<ToolSpec> {
    let mut specs = schemas(tools_allowed);
    if neighbours {
        for s in specs.iter_mut().filter(|s| s.name == PROPOSE_ACT) {
            let (description, parameters) =
                propose_act_with_ties(&s.description, &s.parameters, TIE_WINDOW_DAYS);
            s.description = description;
            s.parameters = parameters;
        }
    }
    specs
}
