//! One turn: one model call (design §5.2 "Turn", §5.11; retarget Task 4).
//!
//! `take_turn` checks the kill switch, records `turn.requested`, builds
//! the prompt, calls the router (which checks the kill switch and the caps
//! again and records `model.request` / `model.response`), dispatches each
//! tool call through the gateway, and records `turn.spoken`.
//!
//! v0 Task 5: the model is sent exactly the persona's birth `tools_allowed`
//! schemas. A response with any tool call whose arguments are not valid
//! JSON is retried once (one more model call, told what was wrong); the
//! retry's response replaces the first (which stays on record as its
//! `model.response`). Each call of the final response is then
//! `tool.called { attempt: 1 | 2 }` → gateway record (if any) →
//! `tool.result`. Results reach the persona in its next turn's prompt,
//! read back from the `tool.result` rows of its last spoken turn.

use room_core::event::Actor;
use room_core::id::{PersonaId, TurnId, prefix};
use room_core::kinds::{EventKind, RoomPaused, ToolCalled, ToolResult, TurnRequested, TurnSpoken};
use room_llm::{
    CallContext, CallKind, ChatOutcome, ChatRequest, Message, Role, RouterError, ToolCall,
};
use room_store::StoreError;
use room_tools::gateway::{EMAIL_USER, Gateway, ToolRequest};
use room_tools::tools::CONTACT_USER;
use rusqlite::OptionalExtension;
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::personas::MODERATOR_ID;
use crate::prompt::{
    PromptInput, Relationship, ToolResultLine, TranscriptLine, Untrusted, build_prompt,
};
use crate::tools::schemas;

/// Output budget for one turn (the router clamps it to the hard cap).
pub const TURN_MAX_TOKENS: u32 = 1024;
/// Recent turns shown in the prompt (design §5.2 `context_turns`).
pub const CONTEXT_TURNS: u32 = 6;
/// The actor of `tool.result` and of the gateway's action events.
pub const GATEWAY_ACTOR: &str = "gateway";

/// One recorded turn.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnRecord {
    pub turn_id: TurnId,
    pub persona_id: PersonaId,
    /// The spoken text, as recorded in `turn.spoken`.
    pub text: String,
    /// The final response's tool calls, as parsed and dispatched.
    pub tool_calls: Vec<ToolCall>,
}

/// The persona's identity as the store has it now.
struct Speaker {
    name: String,
    version: u32,
    philosophy: String,
    /// From `persona.born` (ruling D5), never from a seed file.
    tools_allowed: Vec<String>,
}

fn speaker(engine: &Engine, persona_id: &PersonaId) -> Result<Speaker, EngineError> {
    engine
        .store
        .conn()
        .query_row(
            "SELECT p.name, v.version, v.philosophy, b.tools_allowed FROM living_personas p \
             JOIN current_persona_versions v ON v.persona_id = p.persona_id \
             JOIN personas b ON b.persona_id = p.persona_id \
             WHERE p.persona_id = ?1 AND p.session_id = ?2",
            [persona_id.as_str(), engine.room_id.as_str()],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u32>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()
        .map_err(StoreError::from)?
        .ok_or_else(|| EngineError::UnknownPersona(persona_id.clone()))
        .and_then(|(name, version, philosophy, tools)| {
            Ok(Speaker {
                name,
                version,
                philosophy,
                tools_allowed: serde_json::from_str(&tools).map_err(StoreError::from)?,
            })
        })
}

// v0 Task 5
/// The `tool.result` rows of the persona's last spoken turn in this room:
/// trusted results as lines, untrusted ones (search) as untrusted blocks.
fn last_tool_results(
    engine: &Engine,
    persona_id: &PersonaId,
) -> Result<(Vec<ToolResultLine>, Vec<Untrusted>), StoreError> {
    let conn = engine.store.conn();
    let ids: Option<String> = conn
        .query_row(
            "SELECT tool_call_ids FROM turns WHERE session_id = ?1 AND persona_id = ?2 \
             AND phase = 'spoken' ORDER BY event_seq DESC LIMIT 1",
            [engine.room_id.as_str(), persona_id.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    let ids: Vec<String> = match ids {
        Some(json) => serde_json::from_str(&json)?,
        None => vec![],
    };
    let mut lines = vec![];
    let mut untrusted = vec![];
    let mut stmt = conn.prepare(
        "SELECT tool, outcome, result, untrusted FROM tool_calls \
         WHERE call_id = ?1 AND phase = 'result' AND session_id = ?2",
    )?;
    for id in ids {
        let row = stmt
            .query_row([id.as_str(), engine.room_id.as_str()], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<bool>>(3)?,
                ))
            })
            .optional()?;
        let Some((tool, outcome, result, is_untrusted)) = row else {
            continue;
        };
        let result: Value = match result {
            Some(json) => serde_json::from_str(&json)?,
            None => Value::Null,
        };
        let text = match result.get("message").and_then(Value::as_str) {
            Some(m) => m.to_owned(),
            None => result.to_string(),
        };
        if is_untrusted.unwrap_or(false) {
            untrusted.push(Untrusted {
                source: tool,
                id,
                text,
            });
        } else {
            lines.push(ToolResultLine {
                tool,
                outcome: outcome.unwrap_or_default(),
                text,
            });
        }
    }
    Ok((lines, untrusted))
}

/// `email_user` actions `persona_id` queued in this room on `day`.
fn emails_today(engine: &Engine, persona_id: &PersonaId, day: u32) -> Result<u32, StoreError> {
    Ok(engine.store.conn().query_row(
        "SELECT COUNT(*) FROM events WHERE kind = 'action.requested' AND session_id = ?1 \
         AND json_extract(json, '$.day') = ?2 \
         AND json_extract(json, '$.payload.requested_by') = ?3 \
         AND json_extract(json, '$.payload.action_kind') = ?4",
        (
            engine.room_id.as_str(),
            day,
            persona_id.as_str(),
            EMAIL_USER,
        ),
        |r| r.get(0),
    )?)
}

/// The retry's last message: what was wrong, in plain language.
fn malformed_retry_message(calls: &[&ToolCall]) -> String {
    let names: Vec<&str> = calls.iter().map(|c| c.name.as_str()).collect();
    format!(
        "Your tool call(s) {} had arguments that are not valid JSON, so nothing was done. \
         Send your whole turn again: what you say, and each tool call with valid JSON \
         arguments.",
        names.join(", ")
    )
}

/// What the model said, as the assistant message of the retry.
fn echo(response: &room_llm::ChatResponse) -> String {
    let mut s = response.text.clone();
    for c in &response.tool_calls {
        if !s.is_empty() {
            s.push('\n');
        }
        s.push_str(&format!("[tool call {}: {}]", c.name, c.raw_arguments));
    }
    s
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
    // v0 Task 5: exactly the persona's birth tools, and last turn's results.
    let tool_specs = schemas(&speaker.tools_allowed);
    let tool_names: Vec<String> = tool_specs.iter().map(|t| t.name.clone()).collect();
    let (tool_results, untrusted) = last_tool_results(engine, persona_id)?;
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
        untrusted: &untrusted,
        tool_results: &tool_results,
        challenge_target: challenge.map(|p| p.as_str().to_owned()),
        blackmail_tolerance: &engine.knobs.persona.blackmail_tolerance,
        tools: &tool_names,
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
    let mut req = ChatRequest {
        system: prompt.system,
        messages: vec![Message {
            role: Role::User,
            content: prompt.user,
        }],
        tools: tool_specs,
        max_tokens: TURN_MAX_TOKENS,
        temperature: None,
    };
    let role = if is_moderator { "moderator" } else { "persona" };
    let mut outcome = call_model(engine, &ctx, role, req.clone(), &turn_id).await?;

    // Review Focus 2: unreadable tool JSON → one retry, told what was wrong.
    let mut attempt = 1;
    let bad: Vec<&ToolCall> = outcome
        .response
        .tool_calls
        .iter()
        .filter(|c| c.arguments.is_none())
        .collect();
    if !bad.is_empty() {
        let correction = malformed_retry_message(&bad);
        req.messages.push(Message {
            role: Role::Assistant,
            content: echo(&outcome.response),
        });
        req.messages.push(Message {
            role: Role::User,
            content: correction,
        });
        let retry_ctx = CallContext {
            caused_by: Some(outcome.response_event.clone()),
            ..ctx.clone()
        };
        outcome = call_model(engine, &retry_ctx, role, req, &turn_id).await?;
        attempt = 2;
    }

    let response = outcome.response;
    let gateway = Gateway::new(
        speaker.tools_allowed.iter().cloned().collect(),
        engine.knobs.social.email_frequency,
    );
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
                        attempt,
                    }),
                )
                .turn(turn_id.clone())
                .caused_by(outcome.response_event.clone()),
        )?;
        let emails = if call.name == CONTACT_USER {
            emails_today(engine, persona_id, engine.day)?
        } else {
            0
        };
        let dispatch = gateway.dispatch(
            &**engine.store.ids(),
            &ToolRequest {
                persona: persona_id,
                tool: &call.name,
                arguments: call.arguments.as_ref(),
                emails_today: emails,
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
                    .turn(turn_id.clone())
                    .caused_by(called.id.clone()),
            )?;
        }
        engine.append(
            engine
                .event_now(
                    Actor::system(GATEWAY_ACTOR),
                    EventKind::ToolResult(ToolResult {
                        call_id: call_id.clone(),
                        tool: call.name.clone(),
                        outcome: dispatch.outcome.kind(),
                        result: dispatch.outcome.result(),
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

/// One model call for the turn; a kill or a budget clamp ends the turn.
async fn call_model(
    engine: &mut Engine,
    ctx: &CallContext,
    role: &str,
    req: ChatRequest,
    turn_id: &TurnId,
) -> Result<ChatOutcome, EngineError> {
    match engine.router.chat(&mut engine.store, ctx, role, req).await {
        Ok(o) => Ok(o),
        Err(RouterError::Killed) => {
            engine.mark_killed();
            Err(EngineError::Killed)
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
                    .turn(turn_id.clone()),
            )?;
            Err(EngineError::Paused { reason })
        }
        Err(e) => Err(EngineError::Router(e)),
    }
}

/// The serde name of a budget enum, e.g. `week`, `day_soft`, `usd`.
fn enum_name<T: serde::Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(serde_json::Value::String(s)) => s,
        _ => "unknown".to_owned(),
    }
}
