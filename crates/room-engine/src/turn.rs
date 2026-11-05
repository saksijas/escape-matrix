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
use room_store::{LivingPersona, StoreError};
use room_tools::gateway::{EMAIL_USER, Gateway, ToolOutcome as GatewayOutcome, ToolRequest};
use room_tools::tools::CONTACT_USER;
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::personas::MODERATOR_ID;
use crate::prompt::{
    PromptInput, Relationship, ToolResultLine, TranscriptLine, Untrusted, build_prompt,
};
use crate::tools::schemas;
// v0 Task 6
use crate::prompt::cap;
use crate::rules;
use crate::votes::{self, CallSite};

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

// v0 Task 6: projection reads moved to `room_store` query helpers.

/// The persona's identity as the store has it now.
fn speaker(engine: &Engine, persona_id: &PersonaId) -> Result<LivingPersona, EngineError> {
    engine
        .store
        .living_persona(&engine.room_id, persona_id)?
        .ok_or_else(|| EngineError::UnknownPersona(persona_id.clone()))
}

// v0 Task 5
/// The `tool.result` rows of the persona's last spoken turn in this room:
/// trusted results as lines, untrusted ones (search) as untrusted blocks.
/// v0 Task 6: every echoed string is capped at [`crate::prompt::ECHO_CAP`] characters.
fn last_tool_results(
    engine: &Engine,
    persona_id: &PersonaId,
) -> Result<(Vec<ToolResultLine>, Vec<Untrusted>), StoreError> {
    let mut lines = vec![];
    let mut untrusted = vec![];
    for id in engine
        .store
        .last_turn_tool_call_ids(&engine.room_id, persona_id)?
    {
        let Some(row) = engine.store.tool_result(&engine.room_id, &id)? else {
            continue;
        };
        let text = match row.result.get("message").and_then(Value::as_str) {
            Some(m) => m.to_owned(),
            None => row.result.to_string(),
        };
        if row.untrusted {
            untrusted.push(Untrusted {
                source: cap(&row.tool),
                id,
                text,
            });
        } else {
            lines.push(ToolResultLine {
                tool: cap(&row.tool),
                outcome: row.outcome.unwrap_or_default(),
                text: cap(&text),
            });
        }
    }
    Ok((lines, untrusted))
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
    let mut others: Vec<LivingPersona> = engine
        .store
        .living_personas(&engine.room_id)?
        .into_iter()
        .filter(|p| &p.persona_id != persona_id)
        .collect();
    others.sort_by(|a, b| a.persona_id.cmp(&b.persona_id));
    Ok(others
        .into_iter()
        .map(|p| Relationship {
            blurb: format!("{}; nothing between you yet.", p.name),
            persona_id: p.persona_id,
        })
        .collect())
}

/// The room's last [`CONTEXT_TURNS`] spoken turns, oldest first.
fn recent(engine: &Engine) -> Result<Vec<TranscriptLine>, StoreError> {
    Ok(engine
        .store
        .recent_turns(&engine.room_id, CONTEXT_TURNS)?
        .into_iter()
        .map(|t| TranscriptLine {
            speaker: t.persona_id,
            text: t.text,
        })
        .collect())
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
    // v0 Task 6: kill switch, then a latched budget pause.
    engine.check_walls()?;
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

    // v0 Task 6: the current rules and open votes.
    let rules = rules::prompt_table(&engine.store, &engine.room_id)?;
    let open_votes = votes::prompt_lines(engine, persona_id)?;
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
        open_votes: &open_votes,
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
            engine.store.actions_requested_on(
                &engine.room_id,
                persona_id,
                EMAIL_USER,
                engine.day,
            )?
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
        // v0 Task 6: rules and votes run here, so the result says what came of them.
        let (outcome_kind, result) = match (&dispatch.outcome, &call.arguments) {
            (GatewayOutcome::Deferred, Some(args)) => {
                let site = CallSite {
                    persona: persona_id,
                    actor: &actor,
                    turn_id: &turn_id,
                    called: &called.id,
                };
                votes::handle_deferred(engine, &site, &call.name, args)?
                    .unwrap_or_else(|| (dispatch.outcome.kind(), dispatch.outcome.result()))
            }
            _ => (dispatch.outcome.kind(), dispatch.outcome.result()),
        };
        engine.append(
            engine
                .event_now(
                    Actor::system(GATEWAY_ACTOR),
                    EventKind::ToolResult(ToolResult {
                        call_id: call_id.clone(),
                        tool: call.name.clone(),
                        outcome: outcome_kind,
                        result,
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
            // v0 Task 6: the pause latches.
            engine.mark_paused(reason.clone());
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
