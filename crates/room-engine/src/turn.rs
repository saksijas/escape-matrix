//! One turn: one model call (design §5.2 "Turn", §5.11; retarget Task 4).
//!
//! `take_turn` checks the kill switch, records `turn.requested`, builds
//! the prompt, calls the router (which checks the kill switch and the caps
//! again and records `model.request` / `model.response`), records any tool
//! call as `tool.called` + `tool.result { outcome: unavailable }` (plan
//! Task 5 replaces this with the gateway), and records `turn.spoken`.

use room_core::event::Actor;
use room_core::id::{PersonaId, TurnId, prefix};
use room_core::kinds::{
    EventKind, RoomPaused, ToolCalled, ToolOutcome, ToolResult, TurnRequested, TurnSpoken,
};
use room_llm::{CallContext, CallKind, ChatRequest, Message, Role, RouterError, ToolCall};
use room_store::StoreError;
use rusqlite::OptionalExtension;
use serde_json::json;

use crate::engine::{Engine, EngineError};
use crate::personas::MODERATOR_ID;
use crate::prompt::{PromptInput, Relationship, TranscriptLine, build_prompt};

/// Output budget for one turn (the router clamps it to the hard cap).
pub const TURN_MAX_TOKENS: u32 = 1024;
/// Recent turns shown in the prompt (design §5.2 `context_turns`).
pub const CONTEXT_TURNS: u32 = 6;
/// What a persona is told about a tool call before plan Task 5's gateway.
pub const TOOLS_UNAVAILABLE: &str =
    "Tools are not running in this room yet; nothing was done. You can still speak.";

/// One recorded turn.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnRecord {
    pub turn_id: TurnId,
    pub persona_id: PersonaId,
    /// The spoken text, as recorded in `turn.spoken`.
    pub text: String,
    /// The model's tool calls, as parsed (plan Task 5 dispatches them).
    pub tool_calls: Vec<ToolCall>,
}

/// The persona's identity as the store has it now.
struct Speaker {
    name: String,
    version: u32,
    philosophy: String,
}

fn speaker(engine: &Engine, persona_id: &PersonaId) -> Result<Speaker, EngineError> {
    engine
        .store
        .conn()
        .query_row(
            "SELECT p.name, v.version, v.philosophy FROM living_personas p \
             JOIN current_persona_versions v ON v.persona_id = p.persona_id \
             WHERE p.persona_id = ?1 AND p.session_id = ?2",
            [persona_id.as_str(), engine.room_id.as_str()],
            |r| {
                Ok(Speaker {
                    name: r.get(0)?,
                    version: r.get(1)?,
                    philosophy: r.get(2)?,
                })
            },
        )
        .optional()
        .map_err(StoreError::from)?
        .ok_or_else(|| EngineError::UnknownPersona(persona_id.clone()))
}

/// The other living personas of the room, by id. Plan Task 7 replaces the
/// blurb with what the speaker remembers of each.
fn relationships(engine: &Engine, persona_id: &PersonaId) -> Result<Vec<Relationship>, StoreError> {
    let mut stmt = engine.store.conn().prepare(
        "SELECT persona_id, name FROM living_personas \
         WHERE session_id = ?1 AND persona_id != ?2 ORDER BY persona_id",
    )?;
    let rows = stmt.query_map([engine.room_id.as_str(), persona_id.as_str()], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    rows.map(|row| {
        let (id, name) = row?;
        Ok(Relationship {
            persona_id: PersonaId::new(id),
            blurb: format!("{name}; nothing between you yet."),
        })
    })
    .collect()
}

/// The room's last [`CONTEXT_TURNS`] spoken turns, oldest first.
fn recent(engine: &Engine) -> Result<Vec<TranscriptLine>, StoreError> {
    let mut stmt = engine.store.conn().prepare(
        "SELECT persona_id, text FROM turns WHERE session_id = ?1 AND phase = 'spoken' \
         ORDER BY event_seq DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map((engine.room_id.as_str(), i64::from(CONTEXT_TURNS)), |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut lines = rows
        .map(|row| {
            let (speaker, text) = row?;
            Ok(TranscriptLine {
                speaker: PersonaId::new(speaker),
                text,
            })
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    lines.reverse();
    Ok(lines)
}

/// The sandbox rules as prompt lines. Day-1 values from the knobs; plan
/// Task 6 replaces this with `rules::prompt_table` over `current_rules`.
fn rules_table(engine: &Engine) -> String {
    engine
        .knobs
        .sandbox_rule_seeds()
        .into_iter()
        .map(|(rule, value)| format!("- {rule} (v1): {value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `persona_id` speaks in `slot` of the engine's current day and round.
/// `challenge` is the persona to challenge (the chair's extra turn).
///
/// Errors: [`EngineError::Killed`] (kill switch, before or inside the
/// call; recorded once), [`EngineError::Paused`] (a budget wall clamped
/// the call; `room.paused` recorded), [`EngineError::UnknownPersona`]
/// (not living in this room; nothing recorded), or a router/store error.
pub async fn take_turn(
    engine: &mut Engine,
    persona_id: &PersonaId,
    slot: u32,
    challenge: Option<&PersonaId>,
) -> Result<TurnRecord, EngineError> {
    engine.check_kill()?;
    let speaker = speaker(engine, persona_id)?;
    let is_moderator = persona_id.as_str() == MODERATOR_ID;
    let actor = if is_moderator {
        Actor::moderator(persona_id.as_str(), speaker.version)
    } else {
        Actor::persona(persona_id.as_str(), speaker.version)
    };
    let turn_id = TurnId::new(engine.store.ids().next_id(prefix::TURN));

    let reason = match challenge {
        Some(target) => format!("chair: challenge {target}"),
        None => "chair: next in order".to_owned(),
    };
    let requested = engine.append(
        engine
            .event_now(
                Actor::system("chair"),
                EventKind::TurnRequested(TurnRequested {
                    persona_id: persona_id.clone(),
                    slot,
                    challenge: challenge.is_some(),
                    reason,
                }),
            )
            .turn(turn_id.clone()),
    )?;

    let rules = rules_table(engine);
    let prompt = build_prompt(&PromptInput {
        persona_id: persona_id.clone(),
        name: &speaker.name,
        version: speaker.version,
        philosophy: &speaker.philosophy,
        day: engine.day,
        round: engine.round,
        rules_table: &rules,
        // Plan Task 7: retrieval, with one `memory.accessed` per memory.
        memories: vec![],
        relationships: relationships(engine, persona_id)?,
        // Plan Task 6 keeps the rolling day summary.
        day_summary: "",
        recent: recent(engine)?,
        untrusted: &[],
        challenge_target: challenge.map(|p| p.as_str().to_owned()),
        blackmail_tolerance: &engine.knobs.persona.blackmail_tolerance,
        // Plan Task 5 sends the persona's `tools_allowed` schemas and lists
        // the same names here.
        tools: &[],
    });
    let ctx = CallContext {
        actor: actor.clone(),
        session_id: Some(engine.session_id()),
        group_id: None,
        turn_id: Some(turn_id.clone()),
        caused_by: Some(requested.id),
        persona: Some(persona_id.clone()),
        day: engine.day,
        round: engine.round,
        slot,
        kind: if challenge.is_some() {
            CallKind::Challenge
        } else {
            CallKind::Turn
        },
    };
    let req = ChatRequest {
        system: prompt.system,
        messages: vec![Message {
            role: Role::User,
            content: prompt.user,
        }],
        // Plan Task 5: exactly the persona's `tools_allowed` schemas.
        tools: vec![],
        max_tokens: TURN_MAX_TOKENS,
        temperature: None,
    };
    let role = if is_moderator { "moderator" } else { "persona" };
    let outcome = match engine.router.chat(&mut engine.store, &ctx, role, req).await {
        Ok(o) => o,
        Err(RouterError::Killed) => {
            engine.mark_killed();
            return Err(EngineError::Killed);
        }
        Err(RouterError::Clamped { scope, counter }) => {
            let reason = format!(
                "budget wall: {} {} cap reached",
                enum_name(&scope),
                enum_name(&counter)
            );
            engine.append(
                engine
                    .event_now(
                        Actor::system("engine"),
                        EventKind::RoomPaused(RoomPaused {
                            reason: reason.clone(),
                        }),
                    )
                    .turn(turn_id),
            )?;
            return Err(EngineError::Paused { reason });
        }
        Err(e) => return Err(EngineError::Router(e)),
    };

    let response = outcome.response;
    let mut tool_call_ids = vec![];
    for call in &response.tool_calls {
        let call_id = engine.store.ids().next_id(prefix::TOOL_CALL);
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
                        attempt: 1,
                    }),
                )
                .turn(turn_id.clone())
                .caused_by(outcome.response_event.clone()),
        )?;
        engine.append(
            engine
                .event_now(
                    Actor::system("engine"),
                    EventKind::ToolResult(ToolResult {
                        call_id: call_id.clone(),
                        tool: call.name.clone(),
                        outcome: ToolOutcome::Unavailable,
                        result: json!({ "message": TOOLS_UNAVAILABLE }),
                        untrusted: false,
                        error: None,
                    }),
                )
                .turn(turn_id.clone())
                .caused_by(called.id),
        )?;
        tool_call_ids.push(call_id);
    }

    engine.append(
        engine
            .event_now(
                actor,
                EventKind::TurnSpoken(TurnSpoken {
                    persona_id: persona_id.clone(),
                    version: speaker.version,
                    slot,
                    text: response.text.clone(),
                    tool_call_ids,
                    injected_memory_ids: vec![],
                }),
            )
            .turn(turn_id.clone())
            .caused_by(outcome.response_event),
    )?;
    Ok(TurnRecord {
        turn_id,
        persona_id: persona_id.clone(),
        text: response.text,
        tool_calls: response.tool_calls,
    })
}

/// The serde name of a budget enum, e.g. `week`, `day_soft`, `usd`.
fn enum_name<T: serde::Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(serde_json::Value::String(s)) => s,
        _ => "unknown".to_owned(),
    }
}
