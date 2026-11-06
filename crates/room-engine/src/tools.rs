//! The tool schemas a persona's model call carries (design §5.5, §5.10;
//! v0 Task 5).

use room_llm::ToolSpec;
use room_tools::tools::definition;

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
