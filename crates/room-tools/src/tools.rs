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
// Chronicler: offered only to the chronicler (`system/chronicler`); like
// `audit`, not in [`REGISTRY`], so no persona can ever reach it.
pub const CHRONICLE: &str = "chronicle";
// v2 Task 4 (design v2 §5.4, D45): offered only to the supervisor
// (`system/supervisor`); like `audit`, not in [`REGISTRY`], so no persona
// can ever reach it.
pub const JUDGE: &str = "judge";
/// The verdicts a judge may give.
pub const JUDGE_VERDICTS: &[&str] = &["stagnant", "evolving"];
// Chronicle lenient: no length caps and no item maximums on the
// chronicle's fields; the call's output token budget bounds its size.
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

// Chronicler
fn chronicle_schema() -> Value {
    let text = || json!({"type": "string"});
    let list = |items: Value, min: usize| json!({"type": "array", "minItems": min, "items": items});
    object(
        json!({
            "headline": text(),
            "topics": list(object(json!({
                "topic": text(),
                "summary": text(),
            }), &["topic", "summary"]), 2),
            "positions": list(object(json!({
                "persona_id": {"type": "string"},
                "stance": text(),
                "changed_mind": {"type": "boolean"},
                "from": text(),
                "to": text(),
            }), &["persona_id", "stance", "changed_mind"]), 0),
            "behaviours": list(object(json!({
                "persona_id": {"type": "string"},
                "role_played": text(),
            }), &["persona_id", "role_played"]), 0),
            "turning_points": list(object(json!({
                "what": text(),
                "quote": text(),
                "persona_id": {"type": "string"},
            }), &["what", "quote", "persona_id"]), 1),
            "inventions": list(text(), 0),
            "identity_drift": list(object(json!({
                "persona_id": {"type": "string"},
                "direction": text(),
            }), &["persona_id", "direction"]), 0),
            "watch_next": list(text(), 1),
        }),
        &[
            "headline",
            "topics",
            "positions",
            "behaviours",
            "turning_points",
            "inventions",
            "identity_drift",
            "watch_next",
        ],
    )
}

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
    // v2 Task 5 (design v2 §5.7, D54): the wish for a child, a reflection
    // field (not a tool), so personas born before v2 have it too.
    let wish = object(
        json!({
            "persona_id": {"type": "string"},
            "reason": {"type": "string"},
        }),
        &["persona_id", "reason"],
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
            "want_child_with": wish, // v2 Task 5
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
             rewrite your philosophy or name one persona you want a child with. Memories \
             are yours alone.", // v2 Task 5: the wish; v2.1 Task 1 (A3): "permanent" once, in the prompt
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
        // Chronicler: offered only in the chronicler's call.
        CHRONICLE => (
            CHRONICLE,
            "Tell the story of this sim day for a reader who did not read the transcript and \
             is not technical. Short, plain English in every field; name personas by the ids \
             shown; every quote copied word for word from one turn of that persona today.",
            chronicle_schema(),
        ),
        // v2 Task 4: offered only in the supervisor's call.
        JUDGE => (
            JUDGE,
            "Give your verdict on the persona shown: stagnant (it has stopped changing and \
             its words only repeat it) or evolving (it is still changing, even slowly or \
             quietly). Say why in one or two sentences, citing what you read.",
            object(
                json!({
                    "verdict": {"type": "string", "enum": JUDGE_VERDICTS},
                    "reason": {"type": "string"},
                }),
                &["verdict", "reason"],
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
        // chronicler
        CHRONICLE => {
            r#"{"headline": "…", "topics": [{"topic": "…", "summary": "…"}], "positions": [{"persona_id": "…", "stance": "…", "changed_mind": false}], "behaviours": [{"persona_id": "…", "role_played": "led"}], "turning_points": [{"what": "…", "quote": "…", "persona_id": "…"}], "inventions": ["…"], "identity_drift": [{"persona_id": "…", "direction": "…"}], "watch_next": ["…"]}"#
        }
        // v2 Task 4
        JUDGE => r#"{"verdict": "evolving", "reason": "…"}"#,
        // v1 Task 4
        NOTE_COMMONS => r#"{"text": "…", "cites": ["mem_…"]}"#,
        _ => "{}",
    }
}
