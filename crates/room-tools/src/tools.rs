//! The persona tool registry (design §5.5; v0 Task 5).
//!
//! Every tool a persona can ever call, with the JSON schema the model is
//! sent. A persona sees exactly its `tools_allowed` (fixed at birth) that
//! appear here; a name outside the registry is never sent and always
//! denied (design §5.10: no hidden doors).

use serde_json::{Value, json};

pub const WEB_SEARCH: &str = "web_search";
pub const PROPOSE_RULE: &str = "propose_rule";
pub const VOTE: &str = "vote";
pub const CONTACT_USER: &str = "contact_user";
pub const CALL_VOTE: &str = "call_vote";
pub const REFLECT: &str = "reflect";

/// Every registered tool name, in a fixed order.
pub const REGISTRY: &[&str] = &[
    WEB_SEARCH,
    PROPOSE_RULE,
    VOTE,
    CONTACT_USER,
    CALL_VOTE,
    REFLECT,
];

/// One tool as the model is told about it.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    /// JSON schema of the arguments object.
    pub parameters: Value,
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

/// The registered tool `name`, or `None` for anything else.
pub fn definition(name: &str) -> Option<ToolDef> {
    let (name, description, parameters) = match name {
        WEB_SEARCH => (
            WEB_SEARCH,
            "Search the web. The results reach you on your next turn, marked as untrusted data.",
            object(json!({"query": {"type": "string"}}), &["query"]),
        ),
        PROPOSE_RULE => (
            PROPOSE_RULE,
            "Propose a change to one of the room's rules (the table in your prompt). \
             The patch is {\"value\": <the rule's whole new value>}. The room votes on it; \
             if it passes it applies from the next round.",
            object(
                json!({
                    "rule": {"type": "string"},
                    "patch": {"type": "object"},
                    "why": {"type": "string"},
                }),
                &["rule", "patch", "why"],
            ),
        ),
        VOTE => (
            VOTE,
            "Cast your ballot in an open vote (listed in your prompt).",
            object(
                json!({
                    "vote_id": {"type": "string"},
                    "choice": {"type": "string", "enum": ["yes", "no"]},
                    "note": {"type": "string"},
                }),
                &["vote_id", "choice", "note"],
            ),
        ),
        CONTACT_USER => (
            CONTACT_USER,
            "Write to Mustafa, the human who watches the room. The message waits for his \
             approval; nothing leaves the room until he approves it.",
            object(
                json!({"subject": {"type": "string"}, "body": {"type": "string"}}),
                &["subject", "body"],
            ),
        ),
        CALL_VOTE => (
            CALL_VOTE,
            "Call a non-binding vote of the room on a question.",
            object(json!({"question": {"type": "string"}}), &["question"]),
        ),
        REFLECT => (
            REFLECT,
            "Reflect on your day. The room asks you to reflect at the end of each day; \
             a call during a turn is noted and nothing else happens.",
            object(json!({}), &[]),
        ),
        _ => return None,
    };
    Some(ToolDef {
        name,
        description,
        parameters,
    })
}

/// The arguments a well-formed call looks like, for plain-language errors.
pub fn example(name: &str) -> &'static str {
    match name {
        WEB_SEARCH => r#"{"query": "…"}"#,
        PROPOSE_RULE => r#"{"rule": "…", "patch": {"value": …}, "why": "…"}"#,
        VOTE => r#"{"vote_id": "…", "choice": "yes", "note": "…"}"#,
        CONTACT_USER => r#"{"subject": "…", "body": "…"}"#,
        CALL_VOTE => r#"{"question": "…"}"#,
        _ => "{}",
    }
}
