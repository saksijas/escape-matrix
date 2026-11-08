//! End-of-day reflection (design §5.2 end of day step 1, §5.3; v0 Task 7).
//!
//! Each living persona, in seating order, makes one `CallKind::Reflect`
//! model call offered exactly one tool, `reflect`, with the day's spoken
//! turns (and their event ids, to cite as evidence). The call's tool calls
//! are recorded like a turn's (`tool.called` → gateway record → `tool.result`;
//! the gateway allows only `reflect` here, so any other tool is an unknown
//! tool). The first `reflect` call is checked: 1–8 memories (v2.1 Task 5,
//! A10: was 3–5; 0 is invalid; past 8 the first 8 are kept and the rest
//! listed as `dropped_memories` in the `tool.result`), each
//! `episodic | relationship | reflection` with text and importance 1–10;
//! a `relationship` memory names another persona of the room (v1 Task 6:
//! and may carry `respect` and `warmth`, each a finite number in −1..1;
//! either on any other kind is invalid). Reflect repair: a `relationship`
//! memory with no `about_persona_id`, or one no persona of the room has, is
//! repaired on the reply it came in (no retry): it is about the one other
//! living persona its text names (name or id, any case, whole words), or,
//! naming none or several, it becomes `episodic` without respect/warmth;
//! each repair is listed in the `tool.result` as `repaired`. Evidence ids
//! that are neither a memory nor an event of this room are dropped (and
//! listed in the `tool.result`). Valid → one `memory.written` per memory
//! (by the persona, day = the engine's day) and `tool.result` `ok`. A
//! `rewrite_philosophy` (v0 Task 8) is checked with the memories (text,
//! reason, at least one evidence id that names something in the room) and,
//! after the memories, becomes the persona's next version
//! ([`crate::philosophy::new_version`], `mutation = self_rewrite`). Invalid → one
//! retry told what was wrong; still invalid → `reflection.failed` and no
//! memory from this persona's reflection.
//!
//! v2 Task 5 (design v2 §5.7, D54): a reflection may carry
//! `want_child_with {persona_id, reason}`, stated plainly in the prompt,
//! which also lists the persona's own latest respect and warmth toward
//! each living persona it holds a relationship memory about. After the
//! memories are written (so one written now counts), the named persona is
//! checked: another living persona of the room with at least one
//! relationship memory of the wisher about it; no number gates it. Valid →
//! `child.wished` (by the persona, caused by the call) and `child_wished`
//! in the `tool.result`; malformed or invalid → refused, listed as
//! `child_wish_refused`, and the rest of the reflection is kept (as a
//! refused rewrite is). Mutual wishes are acted on at the end of the day
//! ([`crate::birth::chosen`]). The bond rule (Mustafa, 2026-11-06) is
//! stated beside the option with the knobs' numbers; it is checked there,
//! not here, so the wish itself is still recorded.
//!
//! The calls carry the day's last round and `slot` = the persona's seat
//! index, so mock fixtures key them `(persona, day, round, slot, reflect)`.

use std::collections::BTreeSet;
use std::fmt::Write;

use crate::philosophy; // v0 Task 8; v2.1 Task 5: `self_rewrite`
use room_core::event::Actor;
use room_core::id::{EventId, PersonaId, prefix};
use room_core::kinds::ChildWished; // v2 Task 5
use room_core::kinds::{
    EventKind, MemoryKind, ReflectionFailed, ToolCalled, ToolOutcome, ToolResult,
};
use room_llm::{CallContext, CallKind, ChatRequest, ChatResponse, Message, Role};
use room_store::LivingPersona;
use room_tools::gateway::{Gateway, ToolOutcome as GatewayOutcome, ToolRequest};
use room_tools::tools::{PASS, REWRITE_PHILOSOPHY, ROOM_TOOLS}; // v2.1 final fix I2
use room_tools::tools::{REFLECT, REFLECT_KINDS, REFLECT_MAX, REFLECT_MIN};
use serde_json::{Map, Value, json};

use crate::engine::{Engine, EngineError};
use crate::memory::{self, IMPORTANCE_MAX, IMPORTANCE_MIN, NewMemory};
// v1 Task 6
use crate::memory::{FEELING_MAX, FEELING_MIN};
use crate::personas::MODERATOR_ID;
use crate::prompt::{cap, clean, one_line};
use crate::tools::schemas;
use crate::turn::{GATEWAY_ACTOR, call_model, echo};
use room_core::json::Finite;

/// Output budget for one reflection call (the router clamps it). Final
/// review I3: 3–5 memories plus a 150–300-word rewrite need more than 1024
/// (v2.1 Task 5: up to 8 memories now; 2048 still covers them).
pub const REFLECT_MAX_TOKENS: u32 = 2048;
/// The actor of `reflection.failed`.
pub const REFLECT_ACTOR: &str = "reflect";

const MEMORY_KEYS: &[&str] = &[
    "kind",
    "text",
    "importance",
    "about_persona_id",
    "evidence",
    "respect", // v1 Task 6
    "warmth",
];
const TOP_KEYS: &[&str] = &["memories", "rewrite_philosophy", "want_child_with"]; // v2 Task 5

/// One checked memory of a reflection.
struct Checked {
    kind: MemoryKind,
    text: String,
    importance: u8,
    about: Option<PersonaId>,
    evidence: Vec<String>,
    // v1 Task 6
    respect: Option<Finite>,
    warmth: Option<Finite>,
    // Reflect repair: how a relationship memory without a known
    // `about_persona_id` was repaired, if it was.
    repair: Option<Repair>,
}

// Reflect repair
/// A deterministic repair of a `relationship` memory whose
/// `about_persona_id` is missing or names nobody of the room: the one other
/// living persona its text names, or (none or several) kind `episodic`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Repair {
    Named,
    Downgraded,
}

impl Repair {
    fn action(self) -> &'static str {
        match self {
            Self::Named => REPAIR_NAMED,
            Self::Downgraded => REPAIR_DOWNGRADED,
        }
    }
}

/// `tool.result.repaired[].action` of a memory given the one persona its
/// text names.
pub const REPAIR_NAMED: &str = "named";
/// `tool.result.repaired[].action` of a memory turned `episodic`.
pub const REPAIR_DOWNGRADED: &str = "downgraded";

/// A reflection that passed the checks.
struct Accepted {
    memories: Vec<Checked>,
    dropped_evidence: Vec<String>,
    // v2.1 Task 5 (A10): memories past the 8th, as given; not written.
    dropped_memories: Vec<Value>,
    // v0 Task 8
    rewrite: Option<Rewrite>,
    /// Final review minor: why a `rewrite_philosophy` was refused. The
    /// memories are still written; only the rewrite is not.
    rewrite_refused: Option<String>,
    // v2 Task 5 (design v2 §5.7, D54)
    /// A well-formed `want_child_with`, checked against the room after the
    /// memories are written (so a relationship memory of today counts).
    wish: Option<Wish>,
    /// Why a `want_child_with` was refused (malformed). The rest of the
    /// reflection is kept, as with a refused rewrite.
    wish_refused: Option<String>,
}

// v2 Task 5 (design v2 §5.7, D54)
/// A well-formed `want_child_with {persona_id, reason}`.
struct Wish {
    with: String,
    reason: String,
    // v3 Task 3 (R7): the offer toward the birth price.
    coins: Option<u32>,
}

// v2 Task 5
const WISH_KEYS: &[&str] = &["persona_id", "reason", "coins"]; // v3 Task 3: coins

// v0 Task 8
/// A checked `rewrite_philosophy`: non-blank text that differs from the
/// current one, a reason, and evidence that names memories or events of
/// the room (at least one). v2.1 Task 5: also a turn's rewrite
/// ([`crate::philosophy::rewrite_in_turn`]).
pub(crate) struct Rewrite {
    pub(crate) text: String,
    pub(crate) reason: String,
    pub(crate) evidence: Vec<String>,
}

// v0 Task 8
const REWRITE_KEYS: &[&str] = &["text", "reason", "evidence"];
/// `by.via` of a self-rewrite.
pub const REWRITE_VIA: &str = "reflect";

/// Runs the reflection phase for every living persona of the room.
/// v0 Task 8: a persona whose reflection on this day is already finished
/// (a resumed day) is skipped; slots stay the seat index.
pub async fn run_reflection(engine: &mut Engine) -> Result<(), EngineError> {
    let living = engine.store.lock().living_personas(&engine.room_id)?;
    let done = engine
        .store
        .lock()
        .reflected_on(&engine.room_id, engine.day)?;
    for (slot, persona) in living.iter().enumerate() {
        if done.contains(&persona.persona_id) {
            continue;
        }
        // v3 Task 8 (R10): an envoy away reflects in its host, not here.
        if crate::envoys::is_away(engine, &persona.persona_id)? {
            continue;
        }
        engine.check_walls()?;
        let slot = u32::try_from(slot).unwrap_or(u32::MAX);
        reflect_one(engine, persona, slot, None).await?;
    }
    // v3 Task 8 (R9): then today's guests, after the residents.
    for (i, seat) in crate::envoys::guests_today(engine)?.iter().enumerate() {
        if done.contains(&seat.id) {
            continue;
        }
        let slot = u32::try_from(living.len() + i).unwrap_or(u32::MAX);
        reflect_guest(engine, seat, slot).await?;
    }
    Ok(())
}

// v3 Task 8 (R9)
/// A guest's end-of-day reflection in its host: the host's day, memories
/// only (no rewrite, no wish). The call and its tool records are the
/// host's; the memories are its self's, written to its home log
/// ([`memory::write_home`]) on the home's latest started day, about the
/// host's residents by their qualified ids, with no evidence (the ids it
/// could cite are the host's).
pub async fn reflect_guest(
    engine: &mut Engine,
    seat: &crate::envoys::Seat,
    slot: u32,
) -> Result<(), EngineError> {
    let Some(home) = engine
        .store
        .lock()
        .living_persona(&seat.home, &seat.home_id)?
    else {
        return Ok(());
    };
    engine.check_walls()?;
    // As the host names it.
    let me = LivingPersona {
        persona_id: seat.id.clone(),
        ..home
    };
    reflect_one(engine, &me, slot, Some(seat)).await
}

// v3 Task 3 (R7)
/// The reflection's tool, with the wish's `coins` offer when the room has
/// wealth (so a room without it sends exactly what it always did).
fn reflect_tools(engine: &Engine) -> Vec<room_llm::ToolSpec> {
    let mut tools = schemas(&[REFLECT.to_owned()]);
    if engine.society.wealth {
        for t in &mut tools {
            if let Some(p) = t
                .parameters
                .pointer_mut("/properties/want_child_with/properties")
                .and_then(Value::as_object_mut)
            {
                p.insert("coins".into(), json!({"type": "integer", "minimum": 0}));
            }
        }
    }
    tools
}

fn system_prompt(engine: &Engine, p: &LivingPersona, want: Option<&str>) -> String {
    let mut s = String::new();
    let _ = write!(
        s,
        "You are {} (id: {}). Day {} in the room is over; it is time to reflect.\n\n\
         Your philosophy (version {}), in your own words:\n{}\n\n",
        clean(&p.name),
        clean(p.persona_id.as_str()),
        engine.day,
        p.version,
        crate::prompt::self_text(&p.philosophy, want), // v2.2 Task 5b (G17, G19)
    );
    let _ = write!(
        s,
        "Call reflect once. Write {REFLECT_MIN} to {REFLECT_MAX} memories of today. Each \
         memory is one of: episodic (something that happened), relationship (about one \
         other persona; set about_persona_id to its id), reflection (what it means to you). \
         Give each an importance from {IMPORTANCE_MIN} to {IMPORTANCE_MAX}. Evidence is a \
         list of the ids shown in brackets. These memories are what you will remember.\n\
         A relationship memory may also carry respect (how much you trust their judgement) \
         and warmth (how much you like them), each a number from -1 to 1. They can \
         disagree: you may respect someone you dislike.\n\
         You may also rewrite your philosophy with rewrite_philosophy {{text, reason, \
         evidence}}. A rewrite is permanent; nothing is ever undone.\n"
    );
    // v2 Task 5 (design v2 §5.7, D54): stated plainly, as voting is.
    let _ = writeln!(
        s,
        "You may also name one other persona you want a child with: want_child_with \
         {{persona_id, reason}}. You can name only someone you hold a relationship view of \
         (a relationship memory, one you write in this reflection included). \
         If they name you too in their reflection today and your bond allows it, a child of \
         you both is born tonight; nobody is retired for it. If only you name them, nothing \
         happens. {}",
        bond_rule(&engine.knobs.persona)
    );
    // v3 Task 3 (R7): the price of a child, as a fact.
    if engine.society.wealth
        && let Ok(Some(eco)) = crate::wealth::economy(engine)
    {
        let _ = writeln!(
            s,
            "A child costs {} coins, paid by the two of you: your offer is `coins` in \
             want_child_with (without it, {}). Whoever named the other first pays their \
             offer, at most {}; the other pays what is left and must offer at least that. \
             The child starts with {} coins from the treasury.",
            eco.birth,
            eco.birth / 2,
            eco.birth,
            eco.child_start
        );
    }
    s
}

// v3 Task 8 (R9)
/// A guest's reflection system prompt: its self, the host's day, memories
/// only.
fn guest_system_prompt(
    engine: &Engine,
    p: &LivingPersona,
    seat: &crate::envoys::Seat,
    want: Option<&str>,
) -> String {
    let mut s = String::new();
    let _ = write!(
        s,
        "You are {} (id: {}), an envoy from {}. Day {} in {} is over; it is time to \
         reflect.\n\n\
         Your philosophy (version {}), in your own words:\n{}\n\n",
        clean(&p.name),
        clean(p.persona_id.as_str()),
        clean(seat.home.as_str()),
        engine.day,
        clean(engine.room_id.as_str()),
        p.version,
        crate::prompt::self_text(&p.philosophy, want),
    );
    let _ = writeln!(
        s,
        "Call reflect once. Write {REFLECT_MIN} to {REFLECT_MAX} memories of today. Each \
         memory is one of: episodic (something that happened), relationship (about one \
         other persona; set about_persona_id to its id), reflection (what it means to you). \
         Give each an importance from {IMPORTANCE_MIN} to {IMPORTANCE_MAX}. These memories \
         are what you will remember; they go home with you. A relationship memory may also \
         carry respect and warmth, each a number from -1 to 1. As a guest you write \
         memories only."
    );
    s
}

// v3 Task 8
/// A guest's `reflect` arguments with only its memories.
fn memories_only(args: &Value) -> Value {
    match args.as_object() {
        Some(o) => {
            let mut o = o.clone();
            o.remove("rewrite_philosophy");
            o.remove("want_child_with");
            Value::Object(o)
        }
        None => args.clone(),
    }
}

// v3 Task 8 (R9)
/// Writes a guest's accepted memories to its home log; returns its
/// `tool.result`.
fn write_guest(
    engine: &mut Engine,
    seat: &crate::envoys::Seat,
    actor: &Actor,
    called: &EventId,
    reflection: Accepted,
) -> Result<(ToolOutcome, Value), EngineError> {
    let n = reflection.memories.len();
    let host = engine.room_id.clone();
    let home_actor = Actor {
        id: seat.home_id.to_string(),
        ..actor.clone()
    };
    let mut ids = vec![];
    for m in reflection.memories {
        let memory = memory::write_home(
            engine,
            &seat.home,
            home_actor.clone(),
            Some(called.clone()),
            NewMemory {
                persona_id: seat.home_id.clone(),
                kind: m.kind,
                text: m.text,
                importance: m.importance,
                about: m.about.map(|a| crate::society::qualified(&host, &a)),
                source_ids: vec![],
                evidence: vec![],
                links: vec![],
                respect: m.respect,
                warmth: m.warmth,
            },
        )?;
        ids.push(memory.memory_id.to_string());
    }
    let message = if n == 1 {
        "1 memory written; it goes home with you.".to_owned()
    } else {
        format!("{n} memories written; they go home with you.")
    };
    Ok((
        ToolOutcome::Ok,
        json!({ "message": message, "memory_ids": ids }),
    ))
}

// Bond rule (Mustafa, 2026-11-06)
/// The bond rule in plain words, its numbers from the knobs.
fn bond_rule(k: &room_core::config::PersonaKnobs) -> String {
    let min = k.bond_min;
    let mut s = match k.bond_days {
        0 => format!(
            "A child needs a bond: your latest relationship view of each other must be warm \
             (warmth of at least {min})."
        ),
        days => {
            let on = if days == 1 {
                "1 day".to_owned()
            } else {
                format!("{days} different days")
            };
            format!(
                "A child needs a bond that has grown: each of you must have written a \
                 relationship view of the other with warmth and respect of at least {min} on at \
                 least {on}, and your latest view of them must still be warm (warmth of at \
                 least {min})."
            )
        }
    };
    match k.parent_cooldown_days {
        0 => {}
        1 => s.push_str(" A persona who has had a child waits 1 day before another."),
        n => {
            let _ = write!(
                s,
                " A persona who has had a child waits {n} days before another."
            );
        }
    }
    s
}

fn user_prompt(engine: &Engine, p: &LivingPersona, guest: bool) -> Result<String, EngineError> {
    let mut s = String::new();
    let _ = writeln!(s, "Day {}.", engine.day);
    let others: Vec<String> = engine
        .store
        .lock()
        .living_personas(&engine.room_id)?
        .into_iter()
        .filter(|o| o.persona_id != p.persona_id)
        .map(|o| format!("{} ({})", clean(o.persona_id.as_str()), clean(&o.name)))
        .collect();
    if !others.is_empty() {
        let _ = writeln!(s, "\nThe others in the room: {}.", others.join(", "));
    }
    // v2.1 Task 7 (A14): silence leaves no line.
    let turns: Vec<_> = engine
        .store
        .lock()
        .turns_on(&engine.room_id, engine.day)?
        .into_iter()
        .filter(|t| !crate::beat::is_silent_text(&t.text))
        .collect();
    if turns.is_empty() {
        let _ = writeln!(s, "\nNobody spoke today.");
    } else {
        let _ = writeln!(s, "\nWhat was said today:");
        for t in turns {
            let _ = writeln!(
                s,
                "- [{}] beat {}, {}: {}",
                clean(&t.event_id),
                t.round,
                clean(t.persona_id.as_str()),
                clean(&one_line(&cap(&t.text)))
            );
        }
    }
    // v2.1 Task 4 (design v2.1 A8): its own whispers today, so it
    // remembers what it said. Only the sender's reflection shows them; the
    // recipient keeps its own memory of each.
    let mine = engine
        .store
        .lock()
        .whispers_from(&engine.room_id, &p.persona_id, engine.day)?;
    if !mine.is_empty() {
        let _ = writeln!(
            s,
            "\nWhat you whispered today (only the one you whispered to saw each):"
        );
        for w in mine {
            let _ = writeln!(
                s,
                "- [{}] beat {}, you whispered to {} ({}): {}",
                clean(w.event_id.as_str()),
                w.round,
                clean(&one_line(&cap(w.to_name.as_deref().unwrap_or("?")))),
                clean(w.to.as_str()),
                clean(&one_line(&w.text))
            );
        }
    }
    // v1 Task 7 (D37): told once, in the first reflection after the
    // auditor quarantined one of its notes (the day after).
    let notices =
        engine
            .store
            .lock()
            .quarantine_notices(&engine.room_id, &p.persona_id, engine.day)?;
    if !notices.is_empty() {
        let _ = writeln!(
            s,
            "\nThe room's auditor judged these notes of yours corrupted against the memories \
             they came from. They stay, unchanged, but you will not recall them again and \
             no newborn inherits them:"
        );
        for n in notices {
            let copy = n
                .via
                .map(|v| format!(" (a copy of {})", clean(v.as_str())))
                .unwrap_or_default();
            let _ = writeln!(
                s,
                "- Your note {}{copy} was quarantined: {}",
                clean(n.memory_id.as_str()),
                clean(&one_line(&cap(&n.reason)))
            );
        }
    }
    // v2 Task 5 (design v2 §5.7, D54): its own current feelings toward
    // each persona it could name for a child.
    if !guest {
        let _ = write!(s, "{}", candidates(engine, p)?); // v3 Task 8: not a guest's
    }
    let _ = write!(s, "\nReflect now.\n");
    Ok(s)
}

// v2 Task 5 (design v2 §5.7, D54)
/// The personas `p` could name in `want_child_with` (other living personas
/// it holds a relationship memory about), each with `p`'s own latest
/// respect and warmth, as a prompt block.
fn candidates(engine: &Engine, p: &LivingPersona) -> Result<String, EngineError> {
    let mut lines = vec![];
    let mut kin_left_out = false; // fix round 1
    let living = engine.store.lock().living_personas(&engine.room_id)?;
    for o in living.iter().filter(|o| o.persona_id != p.persona_id) {
        // Fix round 1 (ruling V-R13): kin are never offered.
        if crate::birth::kin(engine, &p.persona_id, &o.persona_id)? {
            kin_left_out = true;
            continue;
        }
        let views = engine.store.lock().relationships_about(
            &engine.room_id,
            &p.persona_id,
            &o.persona_id,
        )?;
        if views.is_empty() {
            continue;
        }
        // Newest first: the latest number written for each.
        let respect = views.iter().find_map(|m| m.respect);
        let warmth = views.iter().find_map(|m| m.warmth);
        let show = |name: &str, x: Option<f64>| {
            x.map_or_else(
                || format!("{name} not written"),
                |x| format!("{name} {x:.2}"),
            )
        };
        lines.push(format!(
            "- {} ({}): {}, {}",
            clean(o.persona_id.as_str()),
            clean(&o.name),
            show("respect", respect),
            show("warmth", warmth)
        ));
    }
    // Fix round 1: kin are named as excluded only when there are some, so
    // prompts without kin stay byte-identical.
    let kin_note = if kin_left_out {
        "Your kin (parents, children, siblings) cannot be named for a child.\n"
    } else {
        ""
    };
    if lines.is_empty() {
        let anyone = if kin_left_out {
            "anyone else"
        } else {
            "anyone"
        };
        return Ok(format!(
            "\nYou hold no relationship view of {anyone} in the room yet; a relationship memory \
             you write now would let you name that persona for a child.\n{kin_note}"
        ));
    }
    Ok(format!(
        "\nThe personas you could name for a child (you hold a relationship view of each), \
         with your own current feelings toward them:\n{}\n{kin_note}",
        lines.join("\n")
    ))
}

fn correction(reason: &str) -> String {
    format!(
        "Your reflection was not accepted: {reason}. Nothing was written. Call reflect once \
         more with {REFLECT_MIN} to {REFLECT_MAX} memories, each with kind, text and \
         importance."
    )
}

async fn reflect_one(
    engine: &mut Engine,
    persona: &LivingPersona,
    slot: u32,
    guest: Option<&crate::envoys::Seat>, // v3 Task 8
) -> Result<(), EngineError> {
    let id = &persona.persona_id;
    let is_moderator = guest.is_none() && id.as_str() == MODERATOR_ID;
    let actor = if is_moderator {
        Actor::moderator(id.as_str(), persona.version)
    } else {
        Actor::persona(id.as_str(), persona.version)
    };
    let role = if is_moderator { "moderator" } else { "persona" };
    let ctx = CallContext {
        actor: actor.clone(),
        session_id: Some(engine.session_id()),
        group_id: None,
        turn_id: None,
        caused_by: None,
        persona: Some(id.clone()),
        day: engine.day,
        round: engine.round,
        slot,
        kind: CallKind::Reflect,
    };
    let mut req = ChatRequest {
        // v2.2 Task 5b (G17, G19): the expressed want, unlabelled.
        system: match guest {
            None => system_prompt(
                engine,
                persona,
                crate::genotype::want_line(engine, id, &persona.philosophy)?.as_deref(),
            ),
            // v3 Task 8
            Some(seat) => guest_system_prompt(
                engine,
                persona,
                seat,
                crate::genotype::want_line_in(
                    engine,
                    &seat.home,
                    &seat.home_id,
                    &persona.philosophy,
                )?
                .as_deref(),
            ),
        },
        messages: vec![Message {
            role: Role::User,
            content: user_prompt(engine, persona, guest.is_some())?,
        }],
        tools: reflect_tools(engine), // v3 Task 3
        max_tokens: REFLECT_MAX_TOKENS,
        temperature: None,
        // Fix round 1 (ruling D12): the model must call reflect.
        tool_choice: Some(REFLECT.to_owned()),
    };
    let first = call_model(engine, &ctx, role, req.clone(), None).await?;
    let Some(reason) = handle(
        engine,
        id,
        &actor,
        &first.response,
        &first.response_event,
        1,
        guest,
    )?
    else {
        return Ok(());
    };
    // Token budget: still cut off after the router's escalation (or at the
    // cap). A correction at the base budget would be cut off again, so the
    // reflection fails now, saying why.
    if first.response.truncated {
        engine.append(
            engine
                .event_now(
                    Actor::system(REFLECT_ACTOR),
                    EventKind::ReflectionFailed(ReflectionFailed {
                        persona_id: id.clone(),
                        reason: format!("{reason} (the reply was cut off at its token budget)"),
                    }),
                )
                .caused_by(first.response_event),
        )?;
        return Ok(());
    }
    req.messages.push(Message {
        role: Role::Assistant,
        content: echo(&first.response),
    });
    req.messages.push(Message {
        role: Role::User,
        content: correction(&reason),
    });
    let retry_ctx = CallContext {
        caused_by: Some(first.response_event.clone()),
        ..ctx
    };
    let second = call_model(engine, &retry_ctx, role, req, None).await?;
    let Some(reason) = handle(
        engine,
        id,
        &actor,
        &second.response,
        &second.response_event,
        2,
        guest,
    )?
    else {
        return Ok(());
    };
    engine.append(
        engine
            .event_now(
                Actor::system(REFLECT_ACTOR),
                EventKind::ReflectionFailed(ReflectionFailed {
                    persona_id: id.clone(),
                    reason,
                }),
            )
            .caused_by(second.response_event),
    )?;
    Ok(())
}

/// Records the response's tool calls; writes the memories of the first
/// valid `reflect` call. `None` = accepted; `Some(reason)` = nothing
/// written, and why.
#[allow(clippy::too_many_arguments)]
fn handle(
    engine: &mut Engine,
    persona: &PersonaId,
    actor: &Actor,
    response: &ChatResponse,
    response_event: &EventId,
    attempt: u32,
    guest: Option<&crate::envoys::Seat>, // v3 Task 8
) -> Result<Option<String>, EngineError> {
    let gateway = Gateway::new(
        BTreeSet::from([REFLECT.to_owned()]),
        engine.knobs.social.email_frequency,
    );
    let mut failure: Option<String> = None;
    let mut accepted = false;
    for call in &response.tool_calls {
        let call_id = engine.ids().next_id(prefix::TOOL_CALL);
        let args = call
            .arguments
            .clone()
            .unwrap_or_else(|| json!({ "raw": call.raw_arguments }));
        let called = engine.append(
            engine
                .event_now(
                    actor.clone(),
                    EventKind::ToolCalled(ToolCalled {
                        call_id: call_id.clone(),
                        tool: call.name.clone(),
                        args,
                        attempt,
                    }),
                )
                .caused_by(response_event.clone()),
        )?;
        // v2.1 final fix I2: a room (turn) tool called at night is a plain
        // failure that says how to do it at night, never an `unknown_tool`
        // escape (mirrors a turn calling `reflect`, turn.rs).
        if ROOM_TOOLS.contains(&call.name.as_str())
            || room_tools::tools::FLOOR_TOOLS.contains(&call.name.as_str())
            || room_tools::tools::WEALTH_TOOLS.contains(&call.name.as_str())
        // v3 Task 2
        {
            // Not the reflection's failure reason: that stays reflect's own.
            let message = night_message(&call.name);
            engine.append(
                engine
                    .event_now(
                        Actor::system(GATEWAY_ACTOR),
                        EventKind::ToolResult(ToolResult {
                            call_id,
                            tool: call.name.clone(),
                            outcome: ToolOutcome::Failed,
                            result: json!({ "message": message }),
                            untrusted: false,
                            error: None,
                        }),
                    )
                    .caused_by(called.id),
            )?;
            continue;
        }
        let dispatch = gateway.dispatch(
            &**engine.ids(),
            &ToolRequest {
                persona,
                tool: &call.name,
                arguments: call.arguments.as_ref(),
                emails_today: 0,
                email_reset: room_tools::gateway::EmailReset::default(), // v3.1 Task 4
                notes_this_round: 0, // v1 Task 4: not offered here
                note_limit: 1,
            },
        );
        if let Some(record) = dispatch.record {
            let by = if record.is_persona_act() {
                actor.clone()
            } else {
                Actor::system(GATEWAY_ACTOR)
            };
            engine.append(
                engine
                    .event_now(by, record.into_event_kind())
                    .caused_by(called.id.clone()),
            )?;
        }
        let (outcome, result) = match (&dispatch.outcome, &call.arguments) {
            (GatewayOutcome::Deferred, Some(args)) if call.name == REFLECT => {
                if accepted {
                    (
                        ToolOutcome::Failed,
                        json!({"message": "only the first reflect call of a reflection is read"}),
                    )
                } else {
                    // v3 Task 8: a guest's reflection is its memories only.
                    let args = match guest {
                        Some(_) => memories_only(args),
                        None => args.clone(),
                    };
                    match check(engine, persona, &args)? {
                        Ok(reflection) => {
                            accepted = true;
                            match guest {
                                Some(seat) => {
                                    write_guest(engine, seat, actor, &called.id, reflection)?
                                }
                                None => write_all(engine, persona, actor, &called.id, reflection)?,
                            }
                        }
                        Err(reason) => {
                            failure.get_or_insert(reason.clone());
                            (ToolOutcome::Malformed, json!({ "message": reason }))
                        }
                    }
                }
            }
            (d, _) => {
                if call.name == REFLECT && !accepted {
                    failure.get_or_insert_with(|| d.message().to_owned());
                }
                (d.kind(), d.result())
            }
        };
        engine.append(
            engine
                .event_now(
                    Actor::system(GATEWAY_ACTOR),
                    EventKind::ToolResult(ToolResult {
                        call_id,
                        tool: call.name.clone(),
                        outcome,
                        result,
                        untrusted: false,
                        error: None,
                    }),
                )
                .caused_by(called.id),
        )?;
    }
    if accepted {
        return Ok(None);
    }
    Ok(Some(failure.unwrap_or_else(|| {
        "you did not call reflect; the reflection is a reflect call".to_owned()
    })))
}

// v2.1 final fix I2
/// Why a room tool does nothing at night, and what to do instead.
fn night_message(tool: &str) -> String {
    let instead = match tool {
        REWRITE_PHILOSOPHY => "at night, rewrite through reflect's rewrite_philosophy field",
        PASS => "the beats are over for today, so there is nothing to stay silent in",
        // v2.2 Task 5b (G18)
        room_tools::tools::GIVE_FLOOR => {
            "the beats are over for today, and today's unused beats expire tonight"
        }
        _ => "call it in a turn tomorrow",
    };
    format!("{tool} is a turn tool and does nothing at night; {instead}.")
}

/// Writes every memory of an accepted reflection; returns its `tool.result`.
fn write_all(
    engine: &mut Engine,
    persona: &PersonaId,
    actor: &Actor,
    called: &EventId,
    reflection: Accepted,
) -> Result<(ToolOutcome, Value), EngineError> {
    let n = reflection.memories.len();
    let dropped_memories = reflection.dropped_memories; // v2.1 Task 5
    let mut ids = vec![];
    let mut repaired = vec![]; // Reflect repair
    for (i, m) in reflection.memories.into_iter().enumerate() {
        let (repair, about) = (m.repair, m.about.clone());
        let memory = memory::write(
            engine,
            actor.clone(),
            Some(called.clone()),
            NewMemory {
                persona_id: persona.clone(),
                kind: m.kind,
                text: m.text,
                importance: m.importance,
                about: m.about,
                source_ids: vec![],
                evidence: m.evidence,
                links: vec![],      // v0 Task 10
                respect: m.respect, // v1 Task 6
                warmth: m.warmth,
            },
        )?;
        if let Some(r) = repair {
            let mut entry = json!({
                "memory_index": i + 1,
                "action": r.action(),
                "memory_id": memory.memory_id.to_string(),
            });
            if let Some(a) = about {
                entry["about_persona_id"] = json!(a.as_str());
            }
            repaired.push(entry);
        }
        ids.push(memory.memory_id.to_string());
    }
    // v0 Task 8: the rewrite is a new version, permanent.
    // v2.1 Task 5 (A10): "1 memory"; and how many past the 8th were dropped.
    let mut message = if n == 1 {
        "1 memory written.".to_owned()
    } else {
        format!("{n} memories written.")
    };
    if !dropped_memories.is_empty() {
        let _ = write!(
            message,
            " Only the first {REFLECT_MAX} were kept; {} were dropped.",
            dropped_memories.len()
        );
    }
    let mut version = None;
    if let Some(r) = reflection.rewrite {
        // v2.1 Task 5: the one self-rewrite path, shared with turns.
        let v = philosophy::self_rewrite(engine, persona, actor, called, None, r, REWRITE_VIA)?;
        let _ = write!(
            message,
            " Your philosophy is now version {}; it stays that way.",
            v.version
        );
        version = Some(v.version);
    }
    // v2 Task 5 (design v2 §5.7, D54): the wish, after the memories (a
    // relationship memory written just now counts as a relation).
    let mut wished: Option<String> = None;
    let mut wish_refused = reflection.wish_refused;
    if let Some(w) = reflection.wish {
        match wish_check(engine, persona, &w.with)? {
            Ok(with) => {
                engine.append(
                    engine
                        .event_now(
                            actor.clone(),
                            EventKind::ChildWished(ChildWished {
                                persona_id: persona.clone(),
                                with: with.clone(),
                                reason: w.reason,
                                // v3 Task 3: only a wealth room prices a child
                                coins: w.coins.filter(|_| engine.society.wealth),
                            }),
                        )
                        .caused_by(called.clone()),
                )?;
                wished = Some(with.to_string());
            }
            Err(why) => wish_refused = Some(why),
        }
    }
    // Final review minor
    if let Some(why) = &reflection.rewrite_refused {
        let _ = write!(
            message,
            " Your philosophy was not rewritten: {why}. It stays as it is."
        );
    }
    // v2 Task 5
    if let Some(with) = &wished {
        let _ = write!(
            message,
            " Your wish for a child with {with} is recorded; it comes true only if they \
             name you today too and your bond allows it."
        );
    }
    if let Some(why) = &wish_refused {
        let _ = write!(message, " Your wish for a child was not recorded: {why}.");
    }
    let mut result = json!({
        "message": message,
        "memory_ids": ids,
        "dropped_evidence": reflection.dropped_evidence,
    });
    if let Some(v) = version {
        result["version"] = json!(v);
    }
    // v2.1 Task 5: only when some were dropped (older results stay identical).
    if !dropped_memories.is_empty() {
        result["dropped_memories"] = Value::Array(dropped_memories);
    }
    if let Some(why) = reflection.rewrite_refused {
        result["rewrite_refused"] = json!(why);
    }
    // v2 Task 5: only when a wish was made (older results stay identical).
    if let Some(with) = wished {
        result["child_wished"] = json!(with);
    }
    if let Some(why) = wish_refused {
        result["child_wish_refused"] = json!(why);
    }
    // Reflect repair: only when something was repaired (older results stay
    // byte-identical).
    if !repaired.is_empty() {
        result["repaired"] = Value::Array(repaired);
    }
    Ok((ToolOutcome::Ok, result))
}

// v2 Task 5 (design v2 §5.7, D54)
/// A wish's named persona checked against the room: another living persona
/// of this room that `persona` holds at least one relationship memory
/// about. No number gates it. `Err` says why, in plain words.
fn wish_check(
    engine: &Engine,
    persona: &PersonaId,
    with: &str,
) -> Result<Result<PersonaId, String>, EngineError> {
    if with == persona.as_str() {
        return Ok(Err(
            "you named yourself; a child needs another persona".into()
        ));
    }
    let living = engine.store.lock().living_personas(&engine.room_id)?;
    let Some(other) = living.iter().find(|o| o.persona_id.as_str() == with) else {
        return Ok(Err(format!(
            "`{}` is not a living persona of this room",
            cap(with)
        )));
    };
    // Fix round 1 (ruling V-R13): never kin (parent, child, sibling).
    if crate::birth::kin(engine, persona, &other.persona_id)? {
        return Ok(Err(format!(
            "{} is your kin (parent, child or sibling); kin cannot have a child together",
            other.persona_id
        )));
    }
    let views =
        engine
            .store
            .lock()
            .relationships_about(&engine.room_id, persona, &other.persona_id)?;
    if views.is_empty() {
        return Ok(Err(format!(
            "you hold no relationship view of {}; a real relation must exist first",
            other.persona_id
        )));
    }
    Ok(Ok(other.persona_id.clone()))
}

// v2 Task 5
/// `want_child_with` checked for shape: an object with a non-blank
/// `persona_id` and `reason`. `Err` = refused, and why.
fn check_wish(w: &Value) -> Result<Wish, String> {
    let Some(o) = w.as_object() else {
        return Err("`want_child_with` must be an object {persona_id, reason}".into());
    };
    if let Some(r) = unknown_key(o, WISH_KEYS, "want_child_with") {
        return Err(r);
    }
    let with = match o.get("persona_id").and_then(Value::as_str) {
        Some(t) if !t.trim().is_empty() => t.trim().to_owned(),
        _ => return Err("want_child_with needs a persona_id".into()),
    };
    let reason = match o.get("reason").and_then(Value::as_str) {
        Some(t) if !t.trim().is_empty() => t.to_owned(),
        _ => return Err("want_child_with needs a reason".into()),
    };
    // v3 Task 3 (R7): an optional whole offer of coins.
    let coins = match o.get("coins") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_u64().and_then(|n| u32::try_from(n).ok()) {
            Some(n) => Some(n),
            None => return Err("want_child_with coins must be a whole number, 0 or more".into()),
        },
    };
    Ok(Wish {
        with,
        reason,
        coins,
    })
}

// v1 Task 6
/// A memory's optional `respect` / `warmth`: absent or null, or a finite
/// number from −1 to 1 inclusive. `Err` says why, as every reflection check.
fn feeling(m: &Map<String, Value>, name: &str, what: &str) -> Result<Option<Finite>, String> {
    let bad = || format!("{what} has a {name} that is not a number from -1 to 1");
    match m.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => match n.as_f64().map(Finite::new) {
            Some(Ok(x)) if (FEELING_MIN..=FEELING_MAX).contains(&x.get()) => Ok(Some(x)),
            _ => Err(bad()),
        },
        Some(_) => Err(bad()),
    }
}

fn unknown_key(obj: &Map<String, Value>, allowed: &[&str], what: &str) -> Option<String> {
    obj.keys()
        .find(|k| !allowed.contains(&k.as_str()))
        .map(|k| format!("{what} has an unknown field `{}`", cap(k)))
}

// v0 Task 8
/// `rewrite_philosophy` checked: keys ⊆ `text, reason, evidence`; non-blank
/// `text` that is not the current philosophy; non-blank `reason`; `evidence`
/// a list of strings, where ids that name nothing in the room are dropped
/// (and listed, as for memories) and at least one must remain.
/// v2.1 Task 5 (A9): also checks a turn's `rewrite_philosophy`.
pub(crate) fn check_rewrite(
    engine: &Engine,
    persona: &PersonaId,
    r: &Map<String, Value>,
    dropped_evidence: &mut Vec<String>,
) -> Result<Result<Rewrite, String>, EngineError> {
    if let Some(reason) = unknown_key(r, REWRITE_KEYS, "rewrite_philosophy") {
        return Ok(Err(reason));
    }
    let text = match r.get("text").and_then(Value::as_str) {
        Some(t) if !t.trim().is_empty() => t.to_owned(),
        _ => {
            return Ok(Err(
                "rewrite_philosophy needs text: your whole new philosophy".into(),
            ));
        }
    };
    let current = engine
        .store
        .lock()
        .current_version(&engine.room_id, persona)?
        .map(|v| v.philosophy)
        .unwrap_or_default();
    if text == current {
        return Ok(Err(
            "rewrite_philosophy repeats your current philosophy word for word; leave it out \
             if nothing changes"
                .into(),
        ));
    }
    let reason = match r.get("reason").and_then(Value::as_str) {
        Some(t) if !t.trim().is_empty() => t.to_owned(),
        _ => return Ok(Err("rewrite_philosophy needs a reason".into())),
    };
    let Some(ids) = r.get("evidence").and_then(Value::as_array) else {
        return Ok(Err(
            "rewrite_philosophy needs evidence: a list of the ids in brackets behind it".into(),
        ));
    };
    let mut evidence: Vec<String> = vec![];
    let mut unknown = vec![];
    for e in ids {
        let Some(e) = e.as_str() else {
            return Ok(Err(
                "rewrite_philosophy has evidence that is not text".into()
            ));
        };
        if engine.store.lock().is_evidence(&engine.room_id, e)? {
            if !evidence.iter().any(|x| x == e) {
                evidence.push(e.to_owned());
            }
        } else {
            unknown.push(cap(e));
        }
    }
    if evidence.is_empty() {
        let why = if unknown.is_empty() {
            "it cites none".to_owned()
        } else {
            format!(
                "none of {} names a memory or event of the room",
                unknown
                    .iter()
                    .map(|u| format!("`{u}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        return Ok(Err(format!(
            "rewrite_philosophy needs evidence: at least one id in brackets of a memory or \
             turn behind it, and {why}"
        )));
    }
    dropped_evidence.extend(unknown);
    Ok(Ok(Rewrite {
        text,
        reason,
        evidence,
    }))
}

/// The reflection's arguments checked against the schema and the room.
/// `Ok(Err(reason))` = invalid, in plain language.
fn check(
    engine: &Engine,
    persona: &PersonaId,
    args: &Value,
) -> Result<Result<Accepted, String>, EngineError> {
    let Some(obj) = args.as_object() else {
        return Ok(Err("the arguments are not an object".into()));
    };
    if let Some(r) = unknown_key(obj, TOP_KEYS, "the reflection") {
        return Ok(Err(r));
    }
    let Some(items) = obj.get("memories").and_then(Value::as_array) else {
        return Ok(Err(format!(
            "`memories` must be a list of {REFLECT_MIN} to {REFLECT_MAX} memories"
        )));
    };
    // v2.1 Task 5 (A10): past REFLECT_MAX, the first REFLECT_MAX are read
    // and the rest dropped (listed in the result, never written).
    let n = items.len();
    let (items, dropped_memories) = items.split_at(n.min(REFLECT_MAX));
    let dropped_memories = dropped_memories.to_vec();
    if n < REFLECT_MIN {
        return Ok(Err(format!(
            "you wrote {n} memories; a reflection is {REFLECT_MIN} to {REFLECT_MAX} memories"
        )));
    }
    let mut memories = vec![];
    let mut dropped_evidence = vec![];
    // Reflect repair: the other living personas, in seating order.
    let others: Vec<LivingPersona> = engine
        .store
        .lock()
        .living_personas(&engine.room_id)?
        .into_iter()
        .filter(|o| &o.persona_id != persona)
        .collect();
    // v0 Task 8
    // Final review minor: a refused rewrite no longer discards the
    // reflection's valid memories.
    let mut rewrite_refused = None;
    let rewrite = match obj.get("rewrite_philosophy") {
        None | Some(Value::Null) => None,
        Some(Value::Object(r)) => match check_rewrite(engine, persona, r, &mut dropped_evidence)? {
            Ok(r) => Some(r),
            Err(reason) => {
                rewrite_refused = Some(reason);
                None
            }
        },
        Some(_) => {
            rewrite_refused = Some("`rewrite_philosophy` must be an object".into());
            None
        }
    };
    // v2 Task 5 (D54): a malformed wish is refused; the reflection is kept.
    let (wish, wish_refused) = match obj.get("want_child_with") {
        None | Some(Value::Null) => (None, None),
        Some(w) => match check_wish(w) {
            Ok(w) => (Some(w), None),
            Err(why) => (None, Some(why)),
        },
    };
    for (i, item) in items.iter().enumerate() {
        let what = format!("memory {}", i + 1);
        let Some(m) = item.as_object() else {
            return Ok(Err(format!("{what} is not an object")));
        };
        if let Some(r) = unknown_key(m, MEMORY_KEYS, &what) {
            return Ok(Err(r));
        }
        let mut kind = match m.get("kind").and_then(Value::as_str) {
            Some(k) if REFLECT_KINDS.contains(&k) => {
                match serde_json::from_value::<MemoryKind>(Value::String(k.to_owned())) {
                    Ok(kind) => kind,
                    Err(_) => return Ok(Err(format!("{what} has an unreadable kind"))),
                }
            }
            _ => {
                return Ok(Err(format!(
                    "{what} needs a kind: one of {}",
                    REFLECT_KINDS.join(", ")
                )));
            }
        };
        let text = match m.get("text").and_then(Value::as_str) {
            Some(t) if !t.trim().is_empty() => t.to_owned(),
            _ => return Ok(Err(format!("{what} needs text"))),
        };
        let importance = match m
            .get("importance")
            .and_then(Value::as_u64)
            .and_then(|v| u8::try_from(v).ok())
        {
            Some(v) if (IMPORTANCE_MIN..=IMPORTANCE_MAX).contains(&v) => v,
            _ => {
                return Ok(Err(format!(
                    "{what} needs an importance from {IMPORTANCE_MIN} to {IMPORTANCE_MAX}"
                )));
            }
        };
        let mut about = match m.get("about_persona_id") {
            None | Some(Value::Null) => None,
            // Reflect repair: a relationship memory about an id nobody of
            // the room has is repaired below, like one with no id.
            Some(Value::String(a))
                if kind == MemoryKind::Relationship
                    && a != persona.as_str()
                    && !engine.store.lock().persona_in_room(&engine.room_id, a)? =>
            {
                None
            }
            Some(Value::String(a)) => {
                if a == persona.as_str()
                    || !engine.store.lock().persona_in_room(&engine.room_id, a)?
                {
                    return Ok(Err(format!(
                        "{what} is about `{}`, who is not another persona of the room",
                        cap(a)
                    )));
                }
                Some(PersonaId::new(a.clone()))
            }
            Some(_) => {
                return Ok(Err(format!(
                    "{what} has an about_persona_id that is not text"
                )));
            }
        };
        // v1 Task 6 (design v1 §5.7, D32)
        let mut respect = match feeling(m, "respect", &what) {
            Ok(x) => x,
            Err(r) => return Ok(Err(r)),
        };
        let mut warmth = match feeling(m, "warmth", &what) {
            Ok(x) => x,
            Err(r) => return Ok(Err(r)),
        };
        if kind != MemoryKind::Relationship && (respect.is_some() || warmth.is_some()) {
            return Ok(Err(format!(
                "{what} has respect or warmth, but only a relationship memory carries them"
            )));
        }
        // Reflect repair (first paid run): instead of failing the whole
        // reflection, a relationship memory about nobody known is given the
        // one other living persona its text names, or becomes episodic (and
        // loses respect and warmth, which only a relationship carries).
        let mut repair = None;
        if kind == MemoryKind::Relationship && about.is_none() {
            if let Some(p) = named_in(&text, &others) {
                about = Some(p);
                repair = Some(Repair::Named);
            } else {
                kind = MemoryKind::Episodic;
                (respect, warmth) = (None, None);
                repair = Some(Repair::Downgraded);
            }
        }
        let mut evidence = vec![];
        match m.get("evidence") {
            None | Some(Value::Null) => {}
            Some(Value::Array(ids)) => {
                for e in ids {
                    let Some(e) = e.as_str() else {
                        return Ok(Err(format!("{what} has evidence that is not text")));
                    };
                    if engine.store.lock().is_evidence(&engine.room_id, e)? {
                        if !evidence.iter().any(|x: &String| x == e) {
                            evidence.push(e.to_owned());
                        }
                    } else {
                        dropped_evidence.push(cap(e));
                    }
                }
            }
            Some(_) => return Ok(Err(format!("{what} has evidence that is not a list"))),
        }
        memories.push(Checked {
            kind,
            text,
            importance,
            about,
            evidence,
            respect, // v1 Task 6
            warmth,
            repair, // Reflect repair
        });
    }
    Ok(Ok(Accepted {
        memories,
        dropped_evidence,
        dropped_memories, // v2.1 Task 5
        rewrite,
        rewrite_refused,
        wish, // v2 Task 5
        wish_refused,
    }))
}

// Reflect repair
/// The one persona of `others` that `text` names by display name or id,
/// ignoring case, as whole words; `None` when it names none or several.
fn named_in(text: &str, others: &[LivingPersona]) -> Option<PersonaId> {
    let text = text.to_lowercase();
    let mut found = others.iter().filter(|o| {
        mentions(&text, &o.name.to_lowercase())
            || mentions(&text, &o.persona_id.as_str().to_lowercase())
    });
    let first = found.next()?;
    found.next().is_none().then(|| first.persona_id.clone())
}

/// `needle` occurs in `haystack` with no letter, digit or `_` right before
/// or after it. Both are already lowercase.
fn mentions(haystack: &str, needle: &str) -> bool {
    let needle = needle.trim();
    if needle.is_empty() {
        return false;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    haystack.match_indices(needle).any(|(at, _)| {
        let before = haystack[..at].chars().next_back();
        let after = haystack[at + needle.len()..].chars().next();
        !before.is_some_and(word) && !after.is_some_and(word)
    })
}
