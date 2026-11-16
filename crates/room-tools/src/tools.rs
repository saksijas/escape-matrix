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
// v2.2 Task 3 (design v2.2 G4, G12): offered only by a birth's composition
// call, which writes a new persona from its expressed trait texts; like
// `blend`, not in [`REGISTRY`].
pub const COMPOSE: &str = "compose";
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

// v2.1 Task 2 (design v2.1 A4); v2.1 Task 7 (A14): silence.
/// Stay silent this beat.
pub const PASS: &str = "pass";
// v2.1 Task 3 (design v2.1 A7): room norms.
/// Propose a new norm, an amendment or a repeal; the room votes.
pub const PROPOSE_NORM: &str = "propose_norm";
/// The only argument names `propose_norm` takes. Any other key is a
/// structural reach past the norm (a rule, a wall, the pool) and the
/// gateway records it as an escape attempt.
pub const NORM_KEYS: &[&str] = &["text", "replaces", "repeal"];
// v2.1 Task 4 (design v2.1 A8): private whispers.
/// Say something only one other persona of the room sees.
pub const WHISPER: &str = "whisper";
/// The only argument names `whisper` takes.
pub const WHISPER_KEYS: &[&str] = &["to", "text"];
// v2.1 Task 5 (design v2.1 A9): rewrite one's philosophy during a turn,
// at most once a round; checked and recorded exactly as a night rewrite.
/// Rewrite one's own philosophy now.
pub const REWRITE_PHILOSOPHY: &str = "rewrite_philosophy";
// v2.2 Task 5b (design v2.2 G18): the speaking allowance. Not one of
// [`ROOM_TOOLS`]: only rooms with a trait library have the allowance, and
// their living personas are granted it ([`FLOOR_TOOLS`]).
/// Hand one of today's remaining speaking beats to another persona.
pub const GIVE_FLOOR: &str = "give_floor";
/// The tools of the speaking allowance, granted to every living persona of
/// a room that has it.
pub const FLOOR_TOOLS: &[&str] = &[GIVE_FLOOR];

// v3 Task 2 (wealth design): coins between personas.
/// Pay coins to another persona of the room.
pub const PAY: &str = "pay";
/// Lend coins to another persona, due on a day.
pub const LEND: &str = "lend";
/// Propose a pact (words, not enforced) to another persona.
pub const PACT: &str = "pact";
/// Accept a pact proposed to you.
pub const ACCEPT_PACT: &str = "accept_pact";
/// The only argument names each wealth tool takes.
pub const PAY_KEYS: &[&str] = &["to", "amount", "memo"];
pub const LEND_KEYS: &[&str] = &["to", "amount", "due_day", "terms", "interest"]; // v3.2 Task 5: interest
pub const PACT_KEYS: &[&str] = &["with", "terms"];
pub const ACCEPT_PACT_KEYS: &[&str] = &["id"];
/// The tools of the wealth core, granted once to every living resident of a
/// room with `[society] wealth` and appended to its new births.
pub const WEALTH_TOOLS: &[&str] = &[PAY, LEND, PACT, ACCEPT_PACT, PROPOSE_ACT, CLAIM_WORK]; // v3 Task 4; v3.2 Task 2: claim_work

// v3.2 Task 2 (Mustafa 2026-11-09): earned coins.
/// Claim payment for work done: a room vote, paid from the treasury
/// (v3.2.1: the world no longer pays for work).
pub const CLAIM_WORK: &str = "claim_work";
/// The only argument names `claim_work` takes.
pub const CLAIM_WORK_KEYS: &[&str] = &["what", "where", "price"]; // v3.2.1: no `to`
/// The most characters of a claim's `what`.
pub const CLAIM_WHAT_MAX: usize = 300;
/// The most characters of a claim's `where`.
pub const CLAIM_WHERE_MAX: usize = 200;
/// The most coins a claim may ask (a guard against absurd numbers, not a
/// price cap).
pub const CLAIM_ASK_MAX: u32 = 1_000_000;

// v3 Task 4 (plan R16): typed proposals.
/// Put a typed act to the room's vote: a tax, a fine, a payment from the
/// treasury (and, in rooms with neighbours, an envoy or an admission).
pub const PROPOSE_ACT: &str = "propose_act";
/// The only argument names `propose_act` takes.
pub const ACT_KEYS: &[&str] = &["act", "terms", "why"];
/// The acts `propose_act` names.
pub const ACTS: &[&str] = &[
    "send_envoy",
    "admit",
    "tax",
    "fine",
    "spend_treasury",
    "invite_newcomer", // v3.1 Task 2
    // v3.2 Task 3
    "post_job",
    "award_job",
    "cancel_job",
];

// v4 Task 2 (v4 design §1, §12): ties between rooms.
/// The acts of ties. They are in `propose_act`'s `act` list and description
/// only in a room with neighbours on ([`propose_act_with_ties`]).
pub const TIE_ACTS: &[&str] = &["open_ties", "close_ties", "pay_room", "merge", "endow"]; // v4 Task 3: pay_room; v4 Task 5: endow; v4 Task 4: merge

/// The sentences a room with neighbours on reads in `propose_act` for
/// [`TIE_ACTS`] (v4 design §12). `window_days` is the offer's window.
pub fn tie_acts_text(window_days: u32) -> String {
    format!(
        "open_ties has `room`: this room offers ties to that room. If that room also passes \
         open_ties naming this room within {window_days} of this room's days, the two rooms are \
         tied: they share a board (write_board), their residents can pay and lend to each \
         other (`to` is `<id>@<room>`), and each treasury can pay the other's (pay_room). \
         close_ties has `room`: the tie ends when it passes. \
         pay_room has `room` (a tied room), `amount` and `reason`: this treasury pays that \
         room's treasury. \
         merge has `room` (a tied room): if that room also passes merge naming this room \
         within {window_days} of this room's days, the room with fewer living residents (on a \
         tie, the newer room) ends at its next day start; its residents move into the other \
         room with their philosophy, memories and coins, its treasury is added to the other's, \
         and the other room's rules stay. \
         endow has `founding` and `amount`: if that founding is founded, the treasury pays the \
         new room's treasury that amount then (at most what it holds). " // v4 Task 3 (R-B); v4 Task 5 (R-B): endow after pay_room; v4 Task 4: merge between them
    )
}

// v4 Task 3 (v4 design §1, §12): the board two tied rooms share.
/// Write on the board this room shares with a tied room. Offered only in a
/// room with neighbours on, to residents (not a guest tool).
pub const WRITE_BOARD: &str = "write_board";
/// The only argument names `write_board` takes.
pub const WRITE_BOARD_KEYS: &[&str] = &["room", "text"];
/// The sentence `pay` and `lend` gain in a room with neighbours on.
pub const TIED_PAY_TEXT: &str =
    "In a room with ties, `to` can be a resident of a tied room, written `<id>@<room>`.";

/// The marker in `propose_act`'s description before which a later task's
/// sentences go.
const ACT_PASSES: &str = "An act passes if more than half";

/// `propose_act`'s description and parameters for a room with neighbours
/// on: the tie acts named in the `act` list and their sentences placed
/// before the sentence on how an act passes.
pub fn propose_act_with_ties(
    description: &str,
    parameters: &Value,
    window_days: u32,
) -> (String, Value) {
    let text = tie_acts_text(window_days);
    let description = match description.find(ACT_PASSES) {
        Some(at) => format!("{}{text}{}", &description[..at], &description[at..]),
        None => format!("{description} {text}"),
    };
    let mut parameters = parameters.clone();
    if let Some(list) = parameters
        .pointer_mut("/properties/act/enum")
        .and_then(Value::as_array_mut)
    {
        for a in TIE_ACTS {
            list.push(json!(a));
        }
    }
    (description, parameters)
}

// v3 Task 7 (v3 design §3): moving between rooms.
/// Ask another room to take you in: a letter the target room's residents
/// read, which that room admits by a vote.
pub const ASK_TO_JOIN: &str = "ask_to_join";
/// The only argument names `ask_to_join` takes.
pub const ASK_TO_JOIN_KEYS: &[&str] = &["room", "letter"];
/// The most characters of a letter.
pub const LETTER_MAX_CHARS: usize = 1000;
/// The tools of a room with `[society] neighbours`, granted once to every
/// living resident and appended to its new births.
pub const NEIGHBOUR_TOOLS: &[&str] = &[ASK_TO_JOIN, ACCEPT_ENVOY, FOUND_ROOM, JOIN_FOUNDING]; // v3 Task 8: accept_envoy; Task 10: founding

// v3 Task 10 (v3 design §4; plan R17): founding a room.
/// Found a new room with named residents, pledging coins.
pub const FOUND_ROOM: &str = "found_room";
/// The only argument names `found_room` takes.
pub const FOUND_ROOM_KEYS: &[&str] = &["name", "pitch", "with", "coins"];
/// The most characters of a founded room's name.
pub const FOUND_NAME_MAX: usize = 60;
/// The most characters of a founding's pitch.
pub const FOUND_PITCH_MAX: usize = 500;
/// The most residents a founder can name.
pub const FOUND_WITH_MAX: usize = 5;
/// Join a founding you were named in, pledging coins.
pub const JOIN_FOUNDING: &str = "join_founding";
/// The only argument names `join_founding` takes.
pub const JOIN_FOUNDING_KEYS: &[&str] = &["id", "coins"];

// v3 Task 8 (v3 design §2; plan R9): envoys and guests.
/// Agree to go as the envoy a `send_envoy` vote names you for.
pub const ACCEPT_ENVOY: &str = "accept_envoy";
/// The only argument names `accept_envoy` takes.
pub const ACCEPT_ENVOY_KEYS: &[&str] = &["vote_id"];
/// Exactly the tools a guest (an envoy in its host room) is offered: no
/// vote, propose_*, rewrite, search, contact, lend or give_floor.
/// v4 Task 6 (V7): `ask_to_join`, for its host room only.
pub const GUEST_TOOLS: &[&str] = &[
    PASS,
    WHISPER,
    NOTE_COMMONS,
    PAY,
    PACT,
    ACCEPT_PACT,
    ASK_TO_JOIN, // v4 Task 6
];

/// `tools` with every name of `add` it lacks appended, in order.
pub fn with_tools(tools: &[String], add: &[&str]) -> Vec<String> {
    let mut out = tools.to_vec();
    for t in add {
        if !out.iter().any(|o| o == t) {
            out.push((*t).to_owned());
        }
    }
    out
}

/// `tools` with every [`WEALTH_TOOLS`] name it lacks appended, in order.
pub fn with_wealth_tools(tools: &[String]) -> Vec<String> {
    let mut out = tools.to_vec();
    for t in WEALTH_TOOLS {
        if !out.iter().any(|o| o == t) {
            out.push((*t).to_owned());
        }
    }
    out
}

// v2.1 Task 2 (ruling O-R4)
/// The room's basic mechanics as tools: every persona has them, whenever
/// it was born. A new birth gets them in its `tools_allowed`
/// ([`with_room_tools`]); a living persona born before a tool was added
/// here is granted it once by a recorded `persona.tools_granted`. Later
/// tasks append their tool names here (v2.1 Tasks 3 to 5: whisper,
/// rewrite_philosophy, propose_norm), and to [`REGISTRY`].
pub const ROOM_TOOLS: &[&str] = &[PASS, PROPOSE_NORM, WHISPER, REWRITE_PHILOSOPHY]; // v2.1 Task 3: propose_norm; v2.1 Task 4: whisper; v2.1 Task 5: rewrite_philosophy

// v2.1 Task 2 (O-R4)
/// `tools` with every [`ROOM_TOOLS`] name it lacks appended, in that
/// order: the list a new birth records.
pub fn with_room_tools(tools: &[String]) -> Vec<String> {
    let mut out = tools.to_vec();
    for t in ROOM_TOOLS {
        if !out.iter().any(|o| o == t) {
            out.push((*t).to_owned());
        }
    }
    out
}

// v2.1 Task 2 (O-R4)
/// The [`ROOM_TOOLS`] names `tools` lacks, in that order (what a living
/// persona is granted).
pub fn missing_room_tools(tools: &[String]) -> Vec<String> {
    ROOM_TOOLS
        .iter()
        .filter(|t| !tools.iter().any(|o| o == *t))
        .map(|t| (*t).to_owned())
        .collect()
}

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
    // v2.1 Task 2
    PASS,
    // v2.1 Task 3
    PROPOSE_NORM,
    // v2.1 Task 4
    WHISPER,
    // v2.1 Task 5
    REWRITE_PHILOSOPHY,
    // v2.2 Task 5b
    GIVE_FLOOR,
    // v3 Task 2
    PAY,
    LEND,
    PACT,
    ACCEPT_PACT,
    // v3 Task 4
    PROPOSE_ACT,
    // v3 Task 7
    ASK_TO_JOIN,
    // v3 Task 8
    ACCEPT_ENVOY,
    // v3 Task 10
    FOUND_ROOM,
    JOIN_FOUNDING,
    // v3.2 Task 2
    CLAIM_WORK,
    // v4 Task 3
    WRITE_BOARD,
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
/// v2.1 Task 5 (design v2.1 A10): 1 to 8 (was 3 to 5). More than
/// `REFLECT_MAX` keeps the first `REFLECT_MAX`; the rest are dropped.
pub const REFLECT_MIN: usize = 1;
pub const REFLECT_MAX: usize = 8;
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
    let rewrite = rewrite_schema(); // v2.1 Task 5: shared with the turn tool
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

// v0 Task 8; v2.1 Task 5: also the turn tool's arguments.
/// `{text, reason, evidence}`: a philosophy rewrite.
fn rewrite_schema() -> Value {
    object(
        json!({
            "text": {"type": "string"},
            "reason": {"type": "string"},
            "evidence": {"type": "array", "items": {"type": "string"}},
        }),
        &["text", "reason", "evidence"],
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
             if it passes it applies from the next beat.",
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
             approval; nothing leaves the room until he approves it. The limit on letters is \
             per real-world day (Europe/Sarajevo, midnight to midnight), not per day of the \
             room.",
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
            "Reflect on your day: write 1 to 8 memories of it, and, if you choose, \
             rewrite your philosophy or name one persona you want a child with. Memories \
             are yours alone.", // v2 Task 5: the wish; v2.1 Task 1 (A3): "permanent" once, in the prompt; v2.1 Task 5: 1 to 8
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
        // v2.2 Task 3: offered only in a birth's composition call.
        COMPOSE => (
            COMPOSE,
            "Write the new persona made of the lines given: its name and its philosophy, \
             first person, in its own words.",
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
        // v2.1 Task 2 (A4)
        PASS => (
            PASS,
            "Stay silent this beat: you say nothing, and nothing of yours reaches the room.",
            object(json!({}), &[]),
        ),
        // v2.1 Task 3 (A7)
        PROPOSE_NORM => (
            PROPOSE_NORM,
            "Propose a norm for the room, in your own words: a new norm (text), a new \
             wording of a norm in force (replaces + text), or its repeal (repeal). The room \
             votes on it like a rule; passed norms are listed in every prompt. At most one \
             proposal a day.",
            object(
                json!({
                    "text": {"type": "string"},
                    "replaces": {"type": "string"},
                    "repeal": {"type": "string"},
                }),
                &[],
            ),
        ),
        // v2.1 Task 4 (A8)
        WHISPER => (
            WHISPER,
            "Say something to one other persona of the room only: `to` is its id. Nobody \
             else in the room sees it. At most one whisper a beat.",
            object(
                json!({
                    "to": {"type": "string"},
                    "text": {"type": "string"},
                }),
                &["to", "text"],
            ),
        ),
        // v2.1 Task 5 (A9): "permanent" is said in the prompt line, not here.
        REWRITE_PHILOSOPHY => (
            REWRITE_PHILOSOPHY,
            "Rewrite your philosophy now: text is the whole new philosophy, in your own words; \
             reason is why; evidence is the ids in brackets behind it. At most once a beat. \
             Your next beat speaks from it.",
            rewrite_schema(),
        ),
        // v2.2 Task 5b (G18)
        GIVE_FLOOR => (
            GIVE_FLOOR,
            "Give one of your remaining speaking beats for today to another persona: `to` \
             is its id. You lose one, they gain one, today only. Someone can receive at \
             most 3 a day.",
            object(json!({"to": {"type": "string"}}), &["to"]),
        ),
        // v3 Task 2
        PAY => (
            PAY,
            "Pay coins to another persona of the room: `to` is its id, `amount` a whole \
             number of coins you have, `memo` at most 200 characters on what it is for.",
            object(
                json!({
                    "to": {"type": "string"},
                    "amount": {"type": "integer", "minimum": 1},
                    "memo": {"type": "string", "maxLength": 200},
                }),
                &["to", "amount"],
            ),
        ),
        LEND => (
            LEND,
            "Lend coins to another persona of the room: `to` is its id, `amount` a whole \
             number of coins you have, `due_day` the day it is due (after today, at most \
             30 days on), `terms` at most 300 characters, `interest` (optional) a whole \
             percent from 0 to 100 of the amount, owed on top over the whole loan (rounded \
             up). The loan counts as repaid once the borrower has paid the lender the amount \
             plus the interest with pay. Nothing enforces a loan.",
            object(
                json!({
                    "to": {"type": "string"},
                    "amount": {"type": "integer", "minimum": 1},
                    "due_day": {"type": "integer", "minimum": 1},
                    "terms": {"type": "string", "maxLength": 300},
                    "interest": {"type": "integer", "minimum": 0, "maximum": 100},
                }),
                &["to", "amount", "due_day"],
            ),
        ),
        PACT => (
            PACT,
            "Propose a pact to another persona of the room: `with` is its id, `terms` what \
             you would each do, in your own words (1 to 500 characters). It binds only by \
             agreement; at most 3 proposals a day.",
            object(
                json!({
                    "with": {"type": "string"},
                    "terms": {"type": "string", "maxLength": 500},
                }),
                &["with", "terms"],
            ),
        ),
        ACCEPT_PACT => (
            ACCEPT_PACT,
            "Accept a pact proposed to you: `id` is its id from your prompt.",
            object(json!({"id": {"type": "string"}}), &["id"]),
        ),
        // v3 Task 4 (R16)
        PROPOSE_ACT => (
            PROPOSE_ACT,
            "Put an act to the room's vote: `act` is one of tax, fine, spend_treasury, \
             invite_newcomer, post_job, award_job, cancel_job (and send_envoy or admit, in rooms \
             with neighbours); `terms` are the act's details; `why` at most 500 characters. \
             tax has `rate` (0 to 1, two decimals at most), `from` and `to`: from wealth takes \
             rate × each resident's coins (rounded down) once, when it passes; from income takes \
             rate × each resident's daily income at every day start from then on, until another \
             income tax replaces it (rate 0 ends it); to treasury puts what is taken in the \
             treasury, to equal_shares splits it equally among the residents. fine has \
             `persona`, `amount` (1 to 1000) and `reason`: it takes that many coins from that \
             resident (at most what it holds) into the treasury. spend_treasury has `to`, \
             `amount` and `reason`: the treasury pays that resident. invite_newcomer has no \
             terms ({}): one newcomer joins the room at the next day start if the room is below \
             its population_max and the treasury can pay the newcomer's starting coins. \
             post_job has `title` (1 to 300 characters) and `price` (1 to 1000): the job is \
             listed on the room's jobs board. award_job has `job` (a job id from the board) and \
             `to`: the treasury pays that resident the job's price and the job closes; it fails \
             if the treasury holds less. cancel_job has `job`: the job closes unpaid. An act \
             passes if more than half of the living vote yes and is then carried out. At most \
             one open act vote each.",
            object(
                json!({
                    "act": {"type": "string", "enum": ACTS},
                    "terms": {"type": "object"},
                    "why": {"type": "string", "maxLength": 500},
                }),
                &["act", "terms"],
            ),
        ),
        // v3 Task 7 (v3 design §3)
        ASK_TO_JOIN => (
            ASK_TO_JOIN,
            "Ask another room to take you in: `room` is its id, `letter` 1 to 1000 \
             characters that its residents read. That room votes on it (the act admit); if it \
             passes within 3 of its days, you leave this room at its next day start with your \
             philosophy, memories and coins. One open petition at a time.",
            object(
                json!({
                    "room": {"type": "string"},
                    "letter": {"type": "string", "maxLength": LETTER_MAX_CHARS},
                }),
                &["room", "letter"],
            ),
        ),
        // v3 Task 8 (v3 design §2)
        ACCEPT_ENVOY => (
            ACCEPT_ENVOY,
            "Agree to go as the envoy that send_envoy vote `vote_id` names you for. If the vote \
             passes (or has passed), you are a guest in that room for one of its days, then \
             come home.",
            object(json!({"vote_id": {"type": "string"}}), &["vote_id"]),
        ),
        // v3 Task 10 (v3 design §4)
        FOUND_ROOM => (
            FOUND_ROOM,
            "Found a new room. `name` 1 to 60 characters, `pitch` at most 500 characters that \
             the residents in `with` read, `with` 1 to 5 other residents of this room, `coins` \
             what you pledge (0 up to your balance). A room costs 30 coins in all, destroyed; \
             nothing is charged until it is founded. It is founded at the next day start if \
             everyone named has joined and the pledges cover 30 coins; otherwise it lapses after \
             2 days. The founders leave for the new room. The old room can give the new room \
             coins from its treasury with the act endow.", // v4 Task 5
            object(
                json!({
                    "name": {"type": "string", "maxLength": FOUND_NAME_MAX},
                    "pitch": {"type": "string", "maxLength": FOUND_PITCH_MAX},
                    "with": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": FOUND_WITH_MAX,
                        "items": {"type": "string"},
                    },
                    "coins": {"type": "integer", "minimum": 0},
                }),
                &["name", "pitch", "with", "coins"],
            ),
        ),
        JOIN_FOUNDING => (
            JOIN_FOUNDING,
            "Join the founding `id` that names you, pledging `coins` (0 up to your balance). \
             Nothing is charged until the room is founded.",
            object(
                json!({"id": {"type": "string"}, "coins": {"type": "integer", "minimum": 0}}),
                &["id", "coins"],
            ),
        ),
        // v3.2 Task 2 (Mustafa 2026-11-09)
        CLAIM_WORK => (
            CLAIM_WORK,
            "Claim payment for work you did, from the room's treasury. `what`: what it is \
             (1 to 300 characters). `where`: where it is in the record: ids of this room's \
             notes, norms, votes, memories or events, or a few words (at most 200 characters; \
             every id named must exist in this room). `price`: the coins you ask, a whole \
             number from 1 to 1000000. The other residents vote on it (you do not vote on your \
             own claim); when the vote closes you are paid price × yes ÷ (yes + no + abstain) \
             coins, rounded down, from the treasury, at most what it holds. Whoever does not \
             vote yes or no abstains, which counts as not yes. One claim per day of the room.",
            object(
                json!({
                    "what": {"type": "string", "maxLength": CLAIM_WHAT_MAX},
                    "where": {"type": "string", "maxLength": CLAIM_WHERE_MAX},
                    "price": {"type": "integer", "minimum": 1, "maximum": CLAIM_ASK_MAX},
                }),
                &["what", "where", "price"],
            ),
        ),
        // v4 Task 3 (v4 design §12)
        WRITE_BOARD => (
            WRITE_BOARD,
            "Write on the board this room shares with a tied room: `room` is that room's id, \
             `text` 1 to 500 characters on one line. Residents of both rooms read it. One post \
             a beat.",
            object(
                json!({
                    "room": {"type": "string"},
                    "text": {"type": "string", "maxLength": 500},
                }),
                &["room", "text"],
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
            r#"{"memories": [{"kind": "episodic", "text": "…", "importance": 5}, …1 to 8 in all]}"#
        }
        // v0 Task 9
        DISTILL => r#"{"text": "…", "source_ids": ["mem_…"]}"#,
        // v0 Task 10
        BLEND => r#"{"name": "…", "text": "…"}"#,
        MUTATE => r#"{"text": "…"}"#,
        COMPOSE => r#"{"name": "…", "text": "…"}"#, // v2.2 Task 3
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
        // v2.1 Task 2
        PASS => "{}",
        // v2.1 Task 3
        PROPOSE_NORM => {
            r#"{"text": "…"} or {"replaces": "norm_…", "text": "…"} or {"repeal": "norm_…"}"#
        }
        // v2.1 Task 4
        WHISPER => r#"{"to": "<persona id>", "text": "…"}"#,
        // v2.1 Task 5
        REWRITE_PHILOSOPHY => r#"{"text": "…", "reason": "…", "evidence": ["evt_…"]}"#,
        // v2.2 Task 5b
        GIVE_FLOOR => r#"{"to": "<persona id>"}"#,
        // v3 Task 2
        PAY => r#"{"to": "<persona id>", "amount": 3, "memo": "…"}"#,
        LEND => r#"{"to": "<persona id>", "amount": 3, "due_day": 5, "terms": "…", "interest": 0}"#,
        PACT => r#"{"with": "<persona id>", "terms": "…"}"#,
        ACCEPT_PACT => r#"{"id": "pact_…"}"#,
        // v3 Task 7
        ASK_TO_JOIN => r#"{"room": "<room id>", "letter": "…"}"#,
        ACCEPT_ENVOY => r#"{"vote_id": "vote_…"}"#, // v3 Task 8
        // v3 Task 10
        FOUND_ROOM => r#"{"name": "…", "pitch": "…", "with": ["<persona id>"], "coins": 15}"#,
        JOIN_FOUNDING => r#"{"id": "found_…", "coins": 15}"#,
        // v3 Task 4
        PROPOSE_ACT => {
            r#"{"act": "tax", "terms": {"rate": 0.25, "from": "wealth", "to": "treasury"}, "why": "…"}"#
        }
        // v3.2 Task 2
        CLAIM_WORK => r#"{"what": "…", "where": "note_…", "price": 5}"#,
        WRITE_BOARD => r#"{"room": "<room id>", "text": "…"}"#, // v4 Task 3
        _ => "{}",
    }
}
