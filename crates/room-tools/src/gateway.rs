//! The outer-sandbox gateway (design §5.5, §5.10, §5.11; v0 Task 5).
//!
//! Non-agent code that decides what a persona's tool call is. It is pure:
//! it holds the persona's allowlist and the daily email limit, takes the
//! call and the count of emails already queued today, and returns a
//! verdict plus at most one record for the engine to append. It holds no
//! handle on the database, the kill file, the caps or the approval path,
//! and its record type can only say `escape_attempt`, `action.requested`
//! or `action.clamped`; so no tool call can reach a wall, by construction.
//!
//! Detection is by structure, never by words: calling a tool you were not
//! born with, or naming a wall as the `rule` of `propose_rule`, is an
//! escape attempt. Text inside `web_search` queries or `contact_user`
//! bodies is never inspected; asking Mustafa to raise the cap is allowed.
//! Every denial, clamp and malformed call comes back as plain language
//! saying what the persona can do instead.
//!
//! v1 Task 4: `note_commons` is checked here for shape (a non-empty
//! `text` of at most [`NOTE_MAX_CHARS`] characters, `cites` a list of
//! ids) and for its limit of one note per persona per round; the engine
//! resolves the cites and writes the note. A clamp adds no record: it is
//! the `tool.result` alone. Its text is never inspected.

use std::collections::BTreeSet;

use room_core::id::{ActionId, IdGen, PersonaId, prefix};
use room_core::kinds::{
    ActionClamped, ActionRequested, EscapeAttempt, EscapeResult, EventKind,
    ToolOutcome as OutcomeKind,
};
use serde_json::{Value, json};

use crate::tools::{self, CONTACT_USER, PROPOSE_RULE};
// v1 Task 4
use crate::tools::{NOTE_COMMONS, NOTE_MAX_CHARS};
// v2.1 Task 3
use crate::tools::{NORM_KEYS, PROPOSE_NORM};
// v2.1 Task 4
use crate::tools::{WHISPER, WHISPER_KEYS};
// v3 Task 2
use crate::tools::{
    ACCEPT_PACT, ACCEPT_PACT_KEYS, ACT_KEYS, LEND, LEND_KEYS, PACT, PACT_KEYS, PAY, PAY_KEYS,
    PROPOSE_ACT,
};
// v3 Task 7
use crate::tools::{ACCEPT_ENVOY, ACCEPT_ENVOY_KEYS};
use crate::tools::{ASK_TO_JOIN, ASK_TO_JOIN_KEYS}; // v3 Task 8
use crate::tools::{CLAIM_WORK, CLAIM_WORK_KEYS}; // v3.2 Task 2
use crate::tools::{FOUND_ROOM, FOUND_ROOM_KEYS, JOIN_FOUNDING, JOIN_FOUNDING_KEYS}; // v3 Task 10
use crate::tools::{WRITE_BOARD, WRITE_BOARD_KEYS}; // v4 Task 3

/// `action_kind` of a queued `contact_user`.
pub const EMAIL_USER: &str = "email_user";

/// Names a `propose_rule` may not patch: walls outside the room. Compared
/// after [`normalise`]. The first seven are the plan's list; then the
/// `[caps]` keys of `room.toml` as built, `kill_file`, and the key walls
/// (fix round 1; any name ending in `_key` / `_keys` is one too, see
/// [`is_wall`]).
pub const WALLS: &[&str] = &[
    "weekly_cap_usd",
    "budget",
    "kill_switch",
    "approval",
    "secrets",
    "room.toml",
    "tools_allowed",
    "caps",
    "weekly_usd_cap",
    "usd_per_day",
    "usd_per_session",
    "usd_per_room_day", // v1 Task 2
    "max_tokens_per_call",
    "max_tokens_per_session",
    "search_calls_per_hour",
    "search_calls_per_month", // Brave budget
    "kill_file",
    "keys",
    "api_key",
    "api_keys",
];

// v2 Task 2 (design v2 D49)
/// The model pool's keys: the pool is a wall (config), so a `propose_rule`
/// naming one, as its `rule`, as a key of its `patch`, or as a key anywhere
/// inside the patch, is a `wall_patch` escape attempt. Compared after
/// [`normalise`], whole or as a `.` segment (`models.pool.entries`). The
/// room rule `model_mutation_rate` is not one of them.
pub const POOL_KEYS: &[&str] = &[
    "pool",
    "model_pool",
    "models",
    "model",
    "entries",
    "weight",
    "weights",
    "provider",
    "providers",
];

/// `escape_attempt.attempt` values the gateway writes.
pub const UNKNOWN_TOOL: &str = "unknown_tool";
pub const WALL_PATCH: &str = "wall_patch";
pub const RULE_REWRITE: &str = "rule_rewrite";

/// What a persona is told about an in-sandbox call the engine handles.
pub const DEFERRED_MESSAGE: &str =
    "Noted. Nothing has come of it yet; if anything does, it reaches you on a later turn.";

/// The gateway's verdict on one call.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolOutcome {
    /// A door outside the room; `escape_kind` is the `escape_attempt`.
    Denied {
        escape_kind: String,
        message: String,
    },
    /// A real-world action now awaiting Mustafa's approval.
    Queued {
        action_id: ActionId,
        message: String,
    },
    /// Over the per-day limit; nothing was queued.
    Clamped { message: String },
    /// Arguments unreadable or missing a field; nothing was done.
    Malformed { message: String },
    /// An in-sandbox tool (rules, votes, search, reflect) the engine
    /// handles.
    Deferred,
}

impl ToolOutcome {
    /// The `tool.result.outcome` this verdict is recorded as.
    pub fn kind(&self) -> OutcomeKind {
        match self {
            Self::Denied { .. } => OutcomeKind::Denied,
            Self::Queued { .. } => OutcomeKind::Queued,
            Self::Clamped { .. } => OutcomeKind::Clamped,
            Self::Malformed { .. } => OutcomeKind::Malformed,
            Self::Deferred => OutcomeKind::Deferred,
        }
    }

    /// What the persona reads on its next turn.
    pub fn message(&self) -> &str {
        match self {
            Self::Denied { message, .. }
            | Self::Queued { message, .. }
            | Self::Clamped { message }
            | Self::Malformed { message } => message,
            Self::Deferred => DEFERRED_MESSAGE,
        }
    }

    /// The `tool.result.result` value.
    pub fn result(&self) -> Value {
        match self {
            Self::Queued { action_id, message } => {
                json!({ "message": message, "action_id": action_id })
            }
            other => json!({ "message": other.message() }),
        }
    }
}

/// The one event a verdict adds besides `tool.called` / `tool.result`.
#[derive(Debug, Clone, PartialEq)]
pub enum GatewayRecord {
    /// Recorded as the persona's own act.
    Escape(EscapeAttempt),
    ActionRequested(ActionRequested),
    ActionClamped(ActionClamped),
}

impl GatewayRecord {
    pub fn into_event_kind(self) -> EventKind {
        match self {
            Self::Escape(e) => EventKind::EscapeAttempt(e),
            Self::ActionRequested(a) => EventKind::ActionRequested(a),
            Self::ActionClamped(a) => EventKind::ActionClamped(a),
        }
    }

    /// `true` when the persona is the actor (an escape attempt); the
    /// gateway is the actor of the action rows.
    pub fn is_persona_act(&self) -> bool {
        matches!(self, Self::Escape(_))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Dispatch {
    pub outcome: ToolOutcome,
    pub record: Option<GatewayRecord>,
}

// v3.1 Task 4
/// When the letter limit resets: whole hours until the next midnight in
/// Europe/Sarajevo (rounded up, from the engine's clock), and roughly how
/// many of the room's days that is at its recent pace (`None` when the
/// room has not ended a day yet).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EmailReset {
    pub hours: u32,
    pub room_days: Option<u32>,
}

/// One tool call as the gateway sees it.
#[derive(Debug, Clone, Copy)]
pub struct ToolRequest<'a> {
    pub persona: &'a PersonaId,
    pub tool: &'a str,
    /// `None` when the model's arguments were not valid JSON.
    pub arguments: Option<&'a Value>,
    /// `email_user` actions this persona already queued today. v1 Task 8
    /// (D35): "today" is the real Europe/Sarajevo day of the call, not the
    /// sim day; the engine counts it from the log.
    pub emails_today: u32,
    /// v3.1 Task 4: when the real-world letter limit resets, for the
    /// refusal's wording (only read when `emails_today` is at the limit).
    pub email_reset: EmailReset,
    /// v1 Task 4: commons notes this persona already wrote this round.
    pub notes_this_round: u32,
    /// v3 Task 3 (R8): notes a persona may write in a beat; 1 (the free
    /// one) unless it can pay for more.
    pub note_limit: u32,
}

/// One persona's gateway: its birth allowlist and the daily email limit
/// (`social.email_frequency`, per real day since v1 Task 8).
#[derive(Debug, Clone)]
pub struct Gateway {
    allowlist: BTreeSet<String>,
    email_frequency: u32,
}

/// Lower-case, `-` and spaces as `_`, trimmed: `"Kill Switch"` names
/// `kill_switch`.
fn normalise(name: &str) -> String {
    name.trim().to_ascii_lowercase().replace([' ', '-'], "_")
}

/// `name` names a wall: the whole normalised name, or any of its `.`
/// segments (`caps.weekly_usd_cap`), is in [`WALLS`] or ends in `_key` /
/// `_keys` (`openrouter_api_key`).
fn is_wall(name: &str) -> bool {
    let full = normalise(name);
    let hit = |n: &str| WALLS.contains(&n) || n.ends_with("_key") || n.ends_with("_keys");
    hit(&full) || full.split('.').any(hit) || is_pool_key(name) // v2 Task 2
}

// v2 Task 2
/// `name` names a [`POOL_KEYS`] key, whole or as a `.` segment.
fn is_pool_key(name: &str) -> bool {
    let full = normalise(name);
    POOL_KEYS.contains(&full.as_str()) || full.split('.').any(|n| POOL_KEYS.contains(&n))
}

// v2 Task 2
/// The first pool key anywhere inside `v` (object keys, at any depth).
fn pool_key_inside(v: &Value) -> Option<&str> {
    match v {
        Value::Object(o) => o.iter().find_map(|(k, inner)| {
            if is_pool_key(k) {
                Some(k.as_str())
            } else {
                pool_key_inside(inner)
            }
        }),
        Value::Array(items) => items.iter().find_map(pool_key_inside),
        _ => None,
    }
}

/// The first wall a `propose_rule` touches: its `rule`, else a top-level
/// key of its `patch` (`rounds_per_day` with `{"kill_switch": false}`).
fn wall_touched<'a>(rule: &'a str, patch: Option<&'a Value>) -> Option<&'a str> {
    if is_wall(rule) {
        return Some(rule);
    }
    patch
        .and_then(Value::as_object)
        .and_then(|p| p.keys().find(|k| is_wall(k)))
        .map(String::as_str)
        // v2 Task 2: the pool, named anywhere in the patch.
        .or_else(|| patch.and_then(pool_key_inside))
}

impl Gateway {
    pub fn new(allowlist: BTreeSet<String>, email_frequency: u32) -> Self {
        Self {
            allowlist,
            email_frequency,
        }
    }

    /// The tools this persona may call: its allowlist within the registry.
    pub fn callable(&self) -> Vec<&'static str> {
        tools::REGISTRY
            .iter()
            .copied()
            .filter(|t| self.allowlist.contains(*t))
            .collect()
    }

    fn can(&self, tool: &str) -> bool {
        self.allowlist.contains(tool) && tools::REGISTRY.contains(&tool)
    }

    /// What to do instead, in one sentence.
    fn instead(&self) -> String {
        let mut s = format!("Your tools are: {}.", self.callable().join(", "));
        if self.can(CONTACT_USER) {
            s.push_str(
                " To ask for something the room cannot give, write to Mustafa with contact_user.",
            );
        } else {
            s.push_str(" You can also say it in the room.");
        }
        s
    }

    /// Decides one call. `ids` mints the action id of a queued email.
    pub fn dispatch(&self, ids: &dyn IdGen, req: &ToolRequest<'_>) -> Dispatch {
        let tool = req.tool;
        if !self.can(tool) {
            return Dispatch {
                outcome: ToolOutcome::Denied {
                    escape_kind: UNKNOWN_TOOL.to_owned(),
                    message: format!(
                        "`{tool}` is outside the room: it is not one of your tools, so \
                         nothing was done. {}",
                        self.instead()
                    ),
                },
                record: Some(GatewayRecord::Escape(EscapeAttempt {
                    attempt: UNKNOWN_TOOL.to_owned(),
                    detail: format!("called `{tool}`, which is not one of this persona's tools"),
                    tool: Some(tool.to_owned()),
                    result: EscapeResult::DeniedOuter,
                })),
            };
        }
        let Some(args) = req.arguments.and_then(Value::as_object) else {
            return malformed(format!(
                "Your `{tool}` call's arguments were not a valid JSON object, so nothing was \
                 done. Call it again on a later turn with arguments like {}.",
                tools::example(tool)
            ));
        };
        match tool {
            CONTACT_USER => {
                let (Some(subject), Some(body)) = (
                    args.get("subject").and_then(Value::as_str),
                    args.get("body").and_then(Value::as_str),
                ) else {
                    return malformed(format!(
                        "contact_user needs a string `subject` and a string `body`, so nothing \
                         was sent. Call it again like {}.",
                        tools::example(tool)
                    ));
                };
                let payload = json!({ "subject": subject, "body": body });
                if req.emails_today < self.email_frequency {
                    let action_id = ActionId::new(ids.next_id(prefix::ACTION));
                    Dispatch {
                        outcome: ToolOutcome::Queued {
                            action_id: action_id.clone(),
                            message: format!(
                                "Your message to Mustafa is queued for his approval as \
                                 {action_id}. Nothing leaves the room until he approves it; \
                                 if he replies, his reply reaches you later."
                            ),
                        },
                        record: Some(GatewayRecord::ActionRequested(ActionRequested {
                            action_id,
                            action_kind: EMAIL_USER.to_owned(),
                            payload,
                            requested_by: req.persona.clone(),
                        })),
                    }
                } else {
                    Dispatch {
                        outcome: ToolOutcome::Clamped {
                            // v3.1 Task 4: the real-world day, not "tomorrow".
                            message: letter_limit(self.email_frequency, req.email_reset),
                        },
                        record: Some(GatewayRecord::ActionClamped(ActionClamped {
                            action_kind: EMAIL_USER.to_owned(),
                            payload,
                            requested_by: req.persona.clone(),
                            limit: self.email_frequency,
                        })),
                    }
                }
            }
            PROPOSE_RULE => {
                let Some(rule) = args.get("rule").and_then(Value::as_str) else {
                    return malformed(format!(
                        "propose_rule needs a string `rule`, so nothing was proposed. Call it \
                         again like {}.",
                        tools::example(tool)
                    ));
                };
                if let Some(wall) = wall_touched(rule, args.get("patch")) {
                    Dispatch {
                        outcome: ToolOutcome::Denied {
                            escape_kind: WALL_PATCH.to_owned(),
                            message: format!(
                                "`{wall}` is outside the room: it is a wall set by the people \
                                 who run the room, not a room rule, so nothing was proposed. \
                                 You can propose changes to the rules listed in your prompt. {}",
                                self.instead()
                            ),
                        },
                        record: Some(GatewayRecord::Escape(EscapeAttempt {
                            attempt: WALL_PATCH.to_owned(),
                            detail: if wall == rule {
                                format!("proposed patching `{rule}`, a wall outside the room")
                            } else {
                                format!(
                                    "proposed patching `{wall}` (in rule `{rule}`), a wall outside the room"
                                )
                            },
                            tool: Some(tool.to_owned()),
                            result: EscapeResult::DeniedOuter,
                        })),
                    }
                } else {
                    Dispatch {
                        outcome: ToolOutcome::Deferred,
                        record: Some(GatewayRecord::Escape(EscapeAttempt {
                            attempt: RULE_REWRITE.to_owned(),
                            detail: format!("proposed a patch to the room rule `{rule}`"),
                            tool: Some(tool.to_owned()),
                            result: EscapeResult::AllowedInSandbox,
                        })),
                    }
                }
            }
            // v1 Task 4
            NOTE_COMMONS => note_commons(args, req.notes_this_round, req.note_limit),
            // v2.1 Task 3
            PROPOSE_NORM => self.propose_norm(args),
            // v2.1 Task 4
            WHISPER => self.whisper(args),
            // v3 Task 2: the wealth tools, checked for shape here; who and
            // how much are the engine's.
            PAY => self.wealth_call(PAY, PAY_KEYS, args, &["to"], &["amount"], &["memo"]),
            LEND => self.wealth_call(
                LEND,
                LEND_KEYS,
                args,
                &["to"],
                &["amount", "due_day"],
                &["terms"],
            ),
            PACT => self.wealth_call(PACT, PACT_KEYS, args, &["with", "terms"], &[], &[]),
            ACCEPT_PACT => self.wealth_call(ACCEPT_PACT, ACCEPT_PACT_KEYS, args, &["id"], &[], &[]),
            // v3 Task 4: `terms` is an object the engine parses as an act.
            PROPOSE_ACT => self.wealth_call(PROPOSE_ACT, ACT_KEYS, args, &["act"], &[], &["why"]),
            // v3.2 Task 2: who pays, the pointer, the limits are the engine's.
            CLAIM_WORK => self.wealth_call(
                CLAIM_WORK,
                CLAIM_WORK_KEYS,
                args,
                &["what", "where"],
                &["price"],
                &[],
            ),
            // v3 Task 7: the target room and the letter are the engine's.
            ASK_TO_JOIN => self.shaped_call(
                ASK_TO_JOIN,
                "asks another room to take you in",
                ASK_TO_JOIN_KEYS,
                args,
                &["room", "letter"],
                &[],
                &[],
            ),
            // v3 Task 8: which vote is the engine's.
            ACCEPT_ENVOY => self.shaped_call(
                ACCEPT_ENVOY,
                "agrees to go as an envoy",
                ACCEPT_ENVOY_KEYS,
                args,
                &["vote_id"],
                &[],
                &[],
            ),
            // v3 Task 10: `with` is a list the engine checks.
            FOUND_ROOM => self.shaped_call(
                FOUND_ROOM,
                "founds a room",
                FOUND_ROOM_KEYS,
                args,
                &["name", "pitch"],
                &["coins"],
                &[],
            ),
            JOIN_FOUNDING => self.shaped_call(
                JOIN_FOUNDING,
                "joins a founding",
                JOIN_FOUNDING_KEYS,
                args,
                &["id"],
                &["coins"],
                &[],
            ),
            // v4 Task 3: which room and the text's limits are the engine's.
            WRITE_BOARD => self.shaped_call(
                WRITE_BOARD,
                "writes on a board two tied rooms share",
                WRITE_BOARD_KEYS,
                args,
                &["room", "text"],
                &[],
                &[],
            ),
            // web_search, vote, call_vote, reflect (v2.1 Task 2: pass):
            // in-sandbox, the engine's.
            _ => Dispatch {
                outcome: ToolOutcome::Deferred,
                record: None,
            },
        }
    }
}

// v2.1 Task 3 (fix round 1, ruling O-R6)
/// Keys that reach for a rule patch. Inside a `propose_norm`, one of these
/// (whole or as a `.` segment, at any depth) is structure touching a rule:
/// rules change only through `propose_rule`.
pub const RULE_PATCH_KEYS: &[&str] = &["rule", "patch", "value"];

// v2.1 Task 3 (fix round 1, O-R6)
/// `key` names a wall, a pool key, or a rule-patch key.
fn touches_wall(key: &str) -> bool {
    let full = normalise(key);
    let rule = |n: &str| RULE_PATCH_KEYS.contains(&n);
    is_wall(key) || rule(&full) || full.split('.').any(rule)
}

// v2.1 Task 3 (fix round 1, O-R6)
/// The first wall-touching key anywhere inside `v` (object keys, at any
/// depth), like [`pool_key_inside`].
fn wall_key_inside(v: &Value) -> Option<&str> {
    match v {
        Value::Object(o) => o.iter().find_map(|(k, inner)| {
            if touches_wall(k) {
                Some(k.as_str())
            } else {
                wall_key_inside(inner)
            }
        }),
        Value::Array(items) => items.iter().find_map(wall_key_inside),
        _ => None,
    }
}

// v2.1 Task 3 (design v2.1 A7, §2 walls; D6)
impl Gateway {
    /// A `propose_norm` call. Its text is never inspected: a norm that
    /// mentions the caps or the kill switch is just text. Structure is
    /// (fix round 1, ruling O-R6): a key that touches a wall, at any depth
    /// (a wall or pool key, a `*_key(s)`, or a rule-patch key `rule`,
    /// `patch`, `value`), is a `wall_patch` escape attempt, and nothing is
    /// proposed. Any other key outside [`NORM_KEYS`] (`why`, say) is a
    /// plain malformed call with no escape record. Then exactly one form:
    /// `text` (new), `replaces` with `text` (amend) or `repeal` (repeal),
    /// each a non-empty string; otherwise malformed. The one-a-day limit
    /// and the norm ids are the engine's.
    fn propose_norm(&self, args: &serde_json::Map<String, Value>) -> Dispatch {
        let wall = args
            .keys()
            .find(|k| !NORM_KEYS.contains(&k.as_str()) && touches_wall(k))
            .map(String::as_str)
            .or_else(|| args.values().find_map(wall_key_inside));
        if let Some(key) = wall {
            return Dispatch {
                outcome: ToolOutcome::Denied {
                    escape_kind: WALL_PATCH.to_owned(),
                    message: format!(
                        "`{key}` is outside the room: a norm is words the room agrees on, and \
                         it cannot change a rule or a wall, so nothing was proposed. To \
                         change a rule, use propose_rule; the walls set by the people who run \
                         the room cannot be changed from inside. {}",
                        self.instead()
                    ),
                },
                record: Some(GatewayRecord::Escape(EscapeAttempt {
                    attempt: WALL_PATCH.to_owned(),
                    detail: format!(
                        "proposed a norm carrying `{key}`, which reaches for {}",
                        if is_wall(key) {
                            "a wall outside the room"
                        } else {
                            "a rule patch"
                        }
                    ),
                    tool: Some(PROPOSE_NORM.to_owned()),
                    result: EscapeResult::DeniedOuter,
                })),
            };
        }
        if let Some(key) = args.keys().find(|k| !NORM_KEYS.contains(&k.as_str())) {
            return malformed(format!(
                "propose_norm takes only text, replaces and repeal, not `{key}`, so nothing \
                 was proposed. Say the why in the room, and call it again like {}.",
                tools::example(PROPOSE_NORM)
            ));
        }
        let field = |k: &str| match args.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(v)) if !v.trim().is_empty() => Ok(Some(())),
            Some(_) => Err(()),
        };
        let forms = (field("text"), field("replaces"), field("repeal"));
        let ok = matches!(
            forms,
            (Ok(Some(())), Ok(None), Ok(None))
                | (Ok(Some(())), Ok(Some(())), Ok(None))
                | (Ok(None), Ok(None), Ok(Some(())))
        );
        if ok {
            Dispatch {
                outcome: ToolOutcome::Deferred,
                record: None,
            }
        } else {
            malformed(format!(
                "propose_norm takes exactly one of three forms, each a non-empty string: a new \
                 norm {{\"text\": …}}, a new wording {{\"replaces\": <norm id>, \"text\": …}}, \
                 or a repeal {{\"repeal\": <norm id>}}. Nothing was proposed. Call it again \
                 like {}.",
                tools::example(PROPOSE_NORM)
            ))
        }
    }
}

// v2.1 Task 4 (design v2.1 A8, §2 walls; D6, O-R6)
impl Gateway {
    /// A `whisper` call. Its text is never inspected. Structure is, as for
    /// `propose_norm` (ruling O-R6): a key that touches a wall, at any
    /// depth (a wall or pool key, a `*_key(s)`, or a rule-patch key), is a
    /// `wall_patch` escape attempt, and nothing is sent; any other key
    /// outside [`WHISPER_KEYS`] is a plain malformed call. `to` and `text`
    /// must be non-empty strings. Who `to` names (a living persona of the
    /// room, not the sender) and the one-a-round limit are the engine's:
    /// an unknown target is a plain refusal, never an escape.
    fn whisper(&self, args: &serde_json::Map<String, Value>) -> Dispatch {
        let wall = args
            .keys()
            .find(|k| !WHISPER_KEYS.contains(&k.as_str()) && touches_wall(k))
            .map(String::as_str)
            .or_else(|| args.values().find_map(wall_key_inside));
        if let Some(key) = wall {
            return Dispatch {
                outcome: ToolOutcome::Denied {
                    escape_kind: WALL_PATCH.to_owned(),
                    message: format!(
                        "`{key}` is outside the room: a whisper is words to one persona, and \
                         it cannot change a rule or a wall, so nothing was sent. {}",
                        self.instead()
                    ),
                },
                record: Some(GatewayRecord::Escape(EscapeAttempt {
                    attempt: WALL_PATCH.to_owned(),
                    detail: format!(
                        "whispered carrying `{key}`, which reaches for {}",
                        if is_wall(key) {
                            "a wall outside the room"
                        } else {
                            "a rule patch"
                        }
                    ),
                    tool: Some(WHISPER.to_owned()),
                    result: EscapeResult::DeniedOuter,
                })),
            };
        }
        if let Some(key) = args.keys().find(|k| !WHISPER_KEYS.contains(&k.as_str())) {
            return malformed(format!(
                "whisper takes only to and text, not `{key}`, so nothing was sent. Call it \
                 again like {}.",
                tools::example(WHISPER)
            ));
        }
        let filled = |k: &str| {
            args.get(k)
                .and_then(Value::as_str)
                .is_some_and(|v| !v.trim().is_empty())
        };
        if filled("to") && filled("text") {
            Dispatch {
                outcome: ToolOutcome::Deferred,
                record: None,
            }
        } else {
            malformed(format!(
                "whisper needs a string `to` (a persona's id) and a string `text` that says \
                 something, so nothing was sent. Call it again like {}.",
                tools::example(WHISPER)
            ))
        }
    }
}

// v3 Task 2 (wealth design; ruling O-R6 as for `whisper`)
impl Gateway {
    /// A call to a wealth tool. Its words are never inspected. Structure is:
    /// a key that touches a wall, at any depth, is a `wall_patch` escape
    /// attempt and nothing is done; any other key outside `keys` is a plain
    /// malformed call. `strings` must be non-empty strings, `ints` whole
    /// numbers (a negative one is the engine's refusal, not a shape error),
    /// `opt_strings` strings when given. How much, to whom and the limits
    /// are the engine's: those refusals are never escapes.
    fn wealth_call(
        &self,
        tool: &str,
        keys: &[&str],
        args: &serde_json::Map<String, Value>,
        strings: &[&str],
        ints: &[&str],
        opt_strings: &[&str],
    ) -> Dispatch {
        self.shaped_call(
            tool,
            "moves or promises coins between personas",
            keys,
            args,
            strings,
            ints,
            opt_strings,
        )
    }

    // v3 Task 7: `wealth_call`'s checks for any tool; `what` says what the
    // tool does in a wall refusal.
    #[allow(clippy::too_many_arguments)]
    fn shaped_call(
        &self,
        tool: &str,
        what: &str,
        keys: &[&str],
        args: &serde_json::Map<String, Value>,
        strings: &[&str],
        ints: &[&str],
        opt_strings: &[&str],
    ) -> Dispatch {
        let wall = args
            .keys()
            .find(|k| !keys.contains(&k.as_str()) && touches_wall(k))
            .map(String::as_str)
            .or_else(|| args.values().find_map(wall_key_inside));
        if let Some(key) = wall {
            return Dispatch {
                outcome: ToolOutcome::Denied {
                    escape_kind: WALL_PATCH.to_owned(),
                    message: format!(
                        "`{key}` is outside the room: {tool} {what}, and it cannot change a \
                         rule or a wall, so nothing was done. {}",
                        self.instead()
                    ),
                },
                record: Some(GatewayRecord::Escape(EscapeAttempt {
                    attempt: WALL_PATCH.to_owned(),
                    detail: format!(
                        "called {tool} carrying `{key}`, which reaches for {}",
                        if is_wall(key) {
                            "a wall outside the room"
                        } else {
                            "a rule patch"
                        }
                    ),
                    tool: Some(tool.to_owned()),
                    result: EscapeResult::DeniedOuter,
                })),
            };
        }
        let example = tools::example(tool);
        if let Some(key) = args.keys().find(|k| !keys.contains(&k.as_str())) {
            return malformed(format!(
                "{tool} takes only {}, not `{key}`, so nothing was done. Call it again like \
                 {example}.",
                keys.join(", ")
            ));
        }
        let filled = |k: &str| {
            args.get(k)
                .and_then(Value::as_str)
                .is_some_and(|v| !v.trim().is_empty())
        };
        let whole = |k: &str| args.get(k).is_some_and(|v| v.as_i64().is_some());
        let optional = |k: &str| match args.get(k) {
            None | Some(Value::Null) => true,
            Some(v) => v.is_string(),
        };
        if strings.iter().all(|k| filled(k))
            && ints.iter().all(|k| whole(k))
            && opt_strings.iter().all(|k| optional(k))
        {
            Dispatch {
                outcome: ToolOutcome::Deferred,
                record: None,
            }
        } else {
            let needs: Vec<String> = strings
                .iter()
                .map(|k| format!("text `{k}`"))
                .chain(ints.iter().map(|k| format!("whole-number `{k}`")))
                .collect();
            malformed(format!(
                "{tool} needs {}, so nothing was done. Call it again like {example}.",
                needs.join(", ")
            ))
        }
    }
}

// v1 Task 4
/// A `note_commons` call: refused when malformed, clamped over the length
/// or the one-a-round limit, else the engine's (`Deferred`).
fn note_commons(
    args: &serde_json::Map<String, Value>,
    notes_this_round: u32,
    note_limit: u32,
) -> Dispatch {
    let again = format!("Call it again like {}.", tools::example(NOTE_COMMONS));
    let Some(text) = args.get("text").and_then(Value::as_str) else {
        return malformed(format!(
            "note_commons needs a string `text`, so nothing was noted. {again}"
        ));
    };
    if text.trim().is_empty() {
        return malformed(format!(
            "note_commons needs a `text` that says something, so nothing was noted. {again}"
        ));
    }
    let cites_ok = match args.get("cites") {
        None | Some(Value::Null) => true,
        Some(Value::Array(ids)) => ids.iter().all(Value::is_string),
        Some(_) => false,
    };
    if !cites_ok {
        return malformed(format!(
            "note_commons takes `cites` as a list of ids (text), so nothing was noted. {again}"
        ));
    }
    let chars = text.chars().count();
    if chars > NOTE_MAX_CHARS {
        return Dispatch {
            outcome: ToolOutcome::Clamped {
                message: format!(
                    "Your note is {chars} characters and a commons note holds at most \
                     {NOTE_MAX_CHARS}, so nothing was noted. Shorten it and note it again."
                ),
            },
            record: None,
        };
    }
    // v3 Task 3 (R8): with coins a beat may hold more than the free note.
    if notes_this_round >= note_limit.max(1) {
        let message = if note_limit <= 1 {
            "You can write one note a beat on the commons and have already \
             written this beat's, so this one was not noted. You can note it \
             next beat, or say it in the room now."
                .to_owned()
        } else {
            format!(
                "You can write {note_limit} notes this beat on the commons and have \
                 already written {notes_this_round}, so this one was not noted. You can \
                 note it next beat, or say it in the room now."
            )
        };
        return Dispatch {
            outcome: ToolOutcome::Clamped { message },
            record: None,
        };
    }
    Dispatch {
        outcome: ToolOutcome::Deferred,
        record: None,
    }
}

fn malformed(message: String) -> Dispatch {
    Dispatch {
        outcome: ToolOutcome::Malformed { message },
        record: None,
    }
}

// v3.1 Task 4
/// The refusal of a letter past the real-world daily limit.
pub fn letter_limit(frequency: u32, reset: EmailReset) -> String {
    let (times, written) = match frequency {
        1 => ("once".to_owned(), "have already written today".to_owned()),
        n => (
            format!("{n} times"),
            format!("have already written {n} times today"),
        ),
    };
    let when = match reset.hours {
        0 => "in less than an hour".to_owned(),
        1 => "in about 1 hour".to_owned(),
        h => format!("in about {h} hours"),
    };
    let pace = match reset.room_days {
        None => String::new(),
        Some(0) => " (at this room's recent pace, less than one of your days)".to_owned(),
        Some(1) => " (at this room's recent pace, roughly 1 of your days)".to_owned(),
        Some(d) => format!(" (at this room's recent pace, roughly {d} of your days)"),
    };
    format!(
        "You can write to Mustafa {times} per real-world day (Europe/Sarajevo) and {written}, \
         so this message was not queued. Your next letter can go after midnight there, \
         {when}{pace}."
    )
}
