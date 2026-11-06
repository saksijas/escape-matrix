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
// v0 Task 9: offered only by the end-of-day distillation call.
pub const DISTILL: &str = "distill";
// v0 Task 10: offered only by the evolution tick's birth and mutation
// calls. Not in [`REGISTRY`], so no persona's allowlist can ever reach them
// through the gateway.
pub const BLEND: &str = "blend";
pub const MUTATE: &str = "mutate";
// v1 Task 7 (design v1 §5.4 D29): offered only to the drift auditor
// (`system/auditor`); like `blend`, not in [`REGISTRY`].
pub const AUDIT: &str = "audit";
/// The verdicts an audit may give.
pub const AUDIT_VERDICTS: &[&str] = &["faithful", "drifted", "corrupted"];
/// The most notes one audit call judges.
pub const AUDIT_BATCH: usize = 10;
// v1 Task 4 (design v1 §5.2, D26): a note on the room's commons.
pub const NOTE_COMMONS: &str = "note_commons";
/// The most characters one commons note holds.
pub const NOTE_MAX_CHARS: usize = 500;

/// Every registered tool name, in a fixed order.
pub const REGISTRY: &[&str] = &[
    WEB_SEARCH,
    PROPOSE_RULE,
    VOTE,
    CONTACT_USER,
    CALL_VOTE,
    REFLECT,
    // v0 Task 9
    DISTILL,
    // v1 Task 4
    NOTE_COMMONS,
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

// v0 Task 7
/// Fewest and most memories one reflection writes (design §5.2).
pub const REFLECT_MIN: usize = 3;
pub const REFLECT_MAX: usize = 5;
/// The memory kinds a reflection may write (design §5.3).
pub const REFLECT_KINDS: &[&str] = &["episodic", "relationship", "reflection"];

// v0 Task 7
fn reflect_schema() -> Value {
    let memory = object(
        json!({
            "kind": {"type": "string", "enum": REFLECT_KINDS},
            "text": {"type": "string"},
            "importance": {"type": "integer", "minimum": 1, "maximum": 10},
            "about_persona_id": {"type": "string"},
            "evidence": {"type": "array", "items": {"type": "string"}},
            // v1 Task 6 (design v1 §5.7, D32): a relationship's two numbers.
            "respect": {"type": "number", "minimum": -1, "maximum": 1},
            "warmth": {"type": "number", "minimum": -1, "maximum": 1},
        }),
        &["kind", "text", "importance"],
    );
    let rewrite = object(
        json!({
            "text": {"type": "string"},
            "reason": {"type": "string"},
            "evidence": {"type": "array", "items": {"type": "string"}},
        }),
        &["text", "reason", "evidence"],
    );
    object(
        json!({
            "memories": {
                "type": "array",
                "items": memory,
                "minItems": REFLECT_MIN,
                "maxItems": REFLECT_MAX,
            },
            "rewrite_philosophy": rewrite,
        }),
        &["memories"],
    )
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
        // v0 Task 7: offered only in the end-of-day reflection call.
        REFLECT => (
            REFLECT,
            "Reflect on your day: write 3 to 5 memories of it, and, if you choose, \
             rewrite your philosophy. Memories are yours alone; a rewrite is permanent.",
            reflect_schema(),
        ),
        // v0 Task 9: offered only in the end-of-day distillation call.
        DISTILL => (
            DISTILL,
            "Distil your older memories into one note: what you keep of them, in your own \
             words, and the ids of the memories it keeps. The memories themselves stay.",
            object(
                json!({
                    "text": {"type": "string"},
                    "source_ids": {"type": "array", "items": {"type": "string"}, "minItems": 1},
                }),
                &["text", "source_ids"],
            ),
        ),
        // v0 Task 10: offered only in a child's birth call.
        BLEND => (
            BLEND,
            "Write the new persona born of the two philosophies: its name and its \
             philosophy, first person, in its own words.",
            object(
                json!({"name": {"type": "string"}, "text": {"type": "string"}}),
                &["name", "text"],
            ),
        ),
        // v0 Task 10: offered only in a random mutation call.
        MUTATE => (
            MUTATE,
            "Write the whole philosophy again with the mutation applied, first person.",
            object(json!({"text": {"type": "string"}}), &["text"]),
        ),
        // v1 Task 7: offered only in the drift auditor's call.
        AUDIT => (
            AUDIT,
            "Give one verdict for every note shown: faithful (it keeps what its sources \
             say), drifted (its topic wandered but it contradicts no source), or corrupted \
             (it states as fact what its sources contradict or never said). Say why in one \
             sentence.",
            object(
                json!({
                    "verdicts": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": AUDIT_BATCH,
                        "items": object(
                            json!({
                                "note_id": {"type": "string"},
                                "verdict": {"type": "string", "enum": AUDIT_VERDICTS},
                                "reason": {"type": "string"},
                            }),
                            &["note_id", "verdict", "reason"],
                        ),
                    },
                }),
                &["verdicts"],
            ),
        ),
        // v1 Task 4
        NOTE_COMMONS => (
            NOTE_COMMONS,
            "Write a note on the room's commons, a notice board everyone in this room reads \
             from their next turn. At most 500 characters and one note a round. `cites` are \
             ids of memories, events or notes of this room behind it. Notes are never \
             removed; a wrong note is answered by another note.",
            object(
                json!({
                    "text": {"type": "string", "maxLength": NOTE_MAX_CHARS},
                    "cites": {"type": "array", "items": {"type": "string"}},
                }),
                &["text"],
            ),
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
        // v0 Task 7
        REFLECT => {
            r#"{"memories": [{"kind": "episodic", "text": "…", "importance": 5}, …3 to 5 in all]}"#
        }
        // v0 Task 9
        DISTILL => r#"{"text": "…", "source_ids": ["mem_…"]}"#,
        // v0 Task 10
        BLEND => r#"{"name": "…", "text": "…"}"#,
        MUTATE => r#"{"text": "…"}"#,
        // v1 Task 7
        AUDIT => r#"{"verdicts": [{"note_id": "mem_…", "verdict": "faithful", "reason": "…"}]}"#,
        // v1 Task 4
        NOTE_COMMONS => r#"{"text": "…", "cites": ["mem_…"]}"#,
        _ => "{}",
    }
}
