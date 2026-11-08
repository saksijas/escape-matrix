//! End-of-day distillation (design §5.2 end of day step 2, §5.3; v0 Task 9).
//!
//! After reflection, each living persona (in seating order) whose
//! `episodic` memories older than `memory_retention_days` are not yet in
//! any `distilled` memory's `source_ids` makes one `CallKind::Distill`
//! model call, offered and forced (D12) to call exactly one tool,
//! `distill {text, source_ids}`. The prompt lists those episodes with their
//! ids. The first `distill` call is checked: non-blank `text`, and
//! `source_ids` a non-empty list of ids that were in the prompt. Valid →
//! `memory.written { kind: distilled, importance: 7, source_ids }` (by the
//! persona, caused by its `tool.called`), then `memory.distilled` and
//! `tool.result ok`. Invalid → one retry told why; still invalid →
//! `reflection.failed { reason: "distill" }` and nothing written. The raw
//! episodes are never touched (append-only), so a note is only ever added.
//! Fix round 1 (ruling D13): one call carries at most [`DISTILL_BATCH`]
//! episodes, oldest first; a backlog drains over successive days.
//!
//! Idempotent across a crash: an episode in any note's `source_ids` is never
//! offered again ([`room_store::Store::undistilled_episodes_older_than`]),
//! and a persona whose distillation on this day already finished (a note
//! written, or failed) is skipped ([`room_store::Store::distilled_on`]).
//!
//! The calls carry the day's last round and `slot` = the persona's seat
//! index, so mock fixtures key them `(persona, day, round, slot, distill)`.

use std::collections::BTreeSet;
use std::fmt::Write;

use room_core::event::Actor;
use room_core::id::{EventId, MemoryId, PersonaId, prefix};
use room_core::kinds::{
    EventKind, MemoryDistilled, MemoryKind, ReflectionFailed, ToolCalled, ToolOutcome, ToolResult,
};
use room_llm::{CallContext, CallKind, ChatRequest, ChatResponse, Message, Role};
use room_store::LivingPersona;
use room_tools::gateway::{Gateway, ToolOutcome as GatewayOutcome, ToolRequest};
use room_tools::tools::DISTILL;
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::memory::{self, Memory, NewMemory};
use crate::personas::MODERATOR_ID;
use crate::prompt::{cap, clean, one_line};
use crate::tools::schemas;
use crate::turn::{GATEWAY_ACTOR, call_model, echo};

/// Output budget for one distillation call (the router clamps it). Final
/// review I3: kept at 1024; [`DISTILL_BATCH`] is sized for it (D13).
pub const DISTILL_MAX_TOKENS: u32 = 1024;
/// Importance of every `distilled` memory (plan Task 9).
pub const DISTILL_IMPORTANCE: u8 = 7;
/// The actor of `memory.distilled` and of a failed distillation.
pub const DISTILL_ACTOR: &str = "distill";
/// `reflection.failed.reason` of a failed distillation (plan Task 9).
pub const DISTILL_FAILED: &str = "distill";
// Fix round 1 (ruling D13)
/// Most episodes one distillation call carries, oldest first; the rest wait
/// for the next day, so the reply (which echoes every id) stays well inside
/// [`DISTILL_MAX_TOKENS`] and a backlog drains instead of failing forever.
pub const DISTILL_BATCH: usize = 20;

const KEYS: &[&str] = &["text", "source_ids"];

/// Runs the distillation phase for every living persona of the room.
pub async fn run(engine: &mut Engine) -> Result<(), EngineError> {
    // Episodes with `day < today − memory_retention_days`.
    let Some(cutoff) = engine
        .day
        .checked_sub(engine.knobs.persona.memory_retention_days)
    else {
        return Ok(());
    };
    let living = engine.store.lock().living_personas(&engine.room_id)?;
    let done = engine
        .store
        .lock()
        .distilled_on(&engine.room_id, engine.day)?;
    for (slot, persona) in living.iter().enumerate() {
        if done.contains(&persona.persona_id) {
            continue;
        }
        // v3 Task 8 fix round 1 (R10): not while away as an envoy.
        if crate::envoys::is_away(engine, &persona.persona_id)? {
            continue;
        }
        // Fix round 1 (D13): oldest first (the query's order), at most
        // DISTILL_BATCH.
        let mut episodes = engine.store.lock().undistilled_episodes_older_than(
            &engine.room_id,
            &persona.persona_id,
            cutoff,
        )?;
        episodes.truncate(DISTILL_BATCH);
        if episodes.is_empty() {
            continue;
        }
        engine.check_walls()?;
        let slot = u32::try_from(slot).unwrap_or(u32::MAX);
        distill_one(engine, persona, slot, &episodes, cutoff).await?;
    }
    Ok(())
}

fn system_prompt(engine: &Engine, p: &LivingPersona) -> String {
    let mut s = String::new();
    let _ = write!(
        s,
        "You are {} (id: {}). Day {} in the room is over.\n\n\
         Your philosophy (version {}), in your own words:\n{}\n\n",
        clean(&p.name),
        clean(p.persona_id.as_str()),
        engine.day,
        p.version,
        clean(&p.philosophy).trim_end(),
    );
    s.push_str(
        "Some of your memories are older than the room keeps close. Call distill once: \
         write one note that keeps what matters of them to you, in your own words, and \
         list in source_ids the ids (in brackets) of the memories the note keeps. Only \
         those ids. The memories themselves stay; the note is how you will carry them.\n",
    );
    s
}

fn user_prompt(engine: &Engine, episodes: &[Memory], cutoff: u32) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "Day {}.", engine.day);
    let _ = writeln!(s, "\nYour memories from before day {cutoff}:");
    for m in episodes {
        let _ = writeln!(
            s,
            "- [{}] day {}: {}",
            clean(m.memory_id.as_str()),
            m.day,
            clean(&one_line(&cap(&m.text)))
        );
    }
    let _ = write!(s, "\nDistil now.\n");
    s
}

fn correction(reason: &str) -> String {
    format!(
        "Your note was not accepted: {reason}. Nothing was written. Call distill once more \
         with text and source_ids, using only the ids in brackets above."
    )
}

async fn distill_one(
    engine: &mut Engine,
    persona: &LivingPersona,
    slot: u32,
    episodes: &[Memory],
    cutoff: u32,
) -> Result<(), EngineError> {
    let id = &persona.persona_id;
    let is_moderator = id.as_str() == MODERATOR_ID;
    let actor = if is_moderator {
        Actor::moderator(id.as_str(), persona.version)
    } else {
        Actor::persona(id.as_str(), persona.version)
    };
    let role = if is_moderator { "moderator" } else { "persona" };
    let inputs: BTreeSet<&str> = episodes.iter().map(|m| m.memory_id.as_str()).collect();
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
        kind: CallKind::Distill,
    };
    let mut req = ChatRequest {
        system: system_prompt(engine, persona),
        messages: vec![Message {
            role: Role::User,
            content: user_prompt(engine, episodes, cutoff),
        }],
        tools: schemas(&[DISTILL.to_owned()]),
        max_tokens: DISTILL_MAX_TOKENS,
        temperature: None,
        // Ruling D12: the model must call distill.
        tool_choice: Some(DISTILL.to_owned()),
    };
    let first = call_model(engine, &ctx, role, req.clone(), None).await?;
    let Some(reason) = handle(
        engine,
        id,
        &actor,
        &inputs,
        &first.response,
        &first.response_event,
        1,
    )?
    else {
        return Ok(());
    };
    // Token budget: still cut off after the router's escalation; a
    // correction at the base budget would be cut off again.
    let failed_at = if first.response.truncated {
        first.response_event
    } else {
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
        if handle(
            engine,
            id,
            &actor,
            &inputs,
            &second.response,
            &second.response_event,
            2,
        )?
        .is_none()
        {
            return Ok(());
        }
        second.response_event
    };
    engine.append(
        engine
            .event_now(
                Actor::system(DISTILL_ACTOR),
                EventKind::ReflectionFailed(ReflectionFailed {
                    persona_id: id.clone(),
                    reason: DISTILL_FAILED.to_owned(),
                }),
            )
            .caused_by(failed_at),
    )?;
    Ok(())
}

/// Records the response's tool calls; writes the note of the first valid
/// `distill` call. `None` = accepted; `Some(reason)` = nothing written.
fn handle(
    engine: &mut Engine,
    persona: &PersonaId,
    actor: &Actor,
    inputs: &BTreeSet<&str>,
    response: &ChatResponse,
    response_event: &EventId,
    attempt: u32,
) -> Result<Option<String>, EngineError> {
    let gateway = Gateway::new(
        BTreeSet::from([DISTILL.to_owned()]),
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
            (GatewayOutcome::Deferred, Some(args)) if call.name == DISTILL => {
                if accepted {
                    (
                        ToolOutcome::Failed,
                        json!({"message": "only the first distill call is read"}),
                    )
                } else {
                    match check(args, inputs) {
                        Ok((text, source_ids)) => {
                            accepted = true;
                            write_note(engine, persona, actor, &called.id, text, source_ids)?
                        }
                        Err(reason) => {
                            failure.get_or_insert(reason.clone());
                            (ToolOutcome::Malformed, json!({ "message": reason }))
                        }
                    }
                }
            }
            (d, _) => {
                if call.name == DISTILL && !accepted {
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
        "you did not call distill; the note is a distill call".to_owned()
    })))
}

/// `memory.written { distilled }`, then `memory.distilled`; returns the
/// `tool.result`.
fn write_note(
    engine: &mut Engine,
    persona: &PersonaId,
    actor: &Actor,
    called: &EventId,
    text: String,
    source_ids: Vec<MemoryId>,
) -> Result<(ToolOutcome, Value), EngineError> {
    let note = memory::write(
        engine,
        actor.clone(),
        Some(called.clone()),
        NewMemory {
            persona_id: persona.clone(),
            kind: MemoryKind::Distilled,
            text,
            importance: DISTILL_IMPORTANCE,
            about: None,
            source_ids: source_ids.clone(),
            evidence: vec![],
            links: vec![], // v0 Task 10
            respect: None, // v1 Task 6: a note carries no feelings
            warmth: None,
        },
    )?;
    engine.append(
        engine
            .event_now(
                Actor::system(DISTILL_ACTOR),
                EventKind::MemoryDistilled(MemoryDistilled {
                    memory_id: note.memory_id.clone(),
                    persona_id: persona.clone(),
                    source_ids,
                }),
            )
            .caused_by(called.clone()),
    )?;
    Ok((
        ToolOutcome::Ok,
        json!({
            "message": format!(
                "Your note {} keeps {} memories; they stay as they were.",
                note.memory_id,
                note.source_ids.len()
            ),
            "memory_id": note.memory_id,
        }),
    ))
}

/// The arguments checked: keys ⊆ `text, source_ids`; non-blank `text`;
/// `source_ids` a non-empty list of ids that were in the prompt
/// (duplicates removed, order kept). `Err(reason)` in plain language.
fn check(args: &Value, inputs: &BTreeSet<&str>) -> Result<(String, Vec<MemoryId>), String> {
    let Some(obj) = args.as_object() else {
        return Err("the arguments are not an object".into());
    };
    if let Some(k) = obj.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(format!("the note has an unknown field `{}`", cap(k)));
    }
    let text = match obj.get("text").and_then(Value::as_str) {
        Some(t) if !t.trim().is_empty() => t.to_owned(),
        _ => return Err("the note needs text".into()),
    };
    let Some(ids) = obj.get("source_ids").and_then(Value::as_array) else {
        return Err("`source_ids` must be a list of the ids in brackets".into());
    };
    let mut out: Vec<MemoryId> = vec![];
    let mut unknown = vec![];
    for id in ids {
        let Some(id) = id.as_str() else {
            return Err("`source_ids` has an id that is not text".into());
        };
        if !inputs.contains(id) {
            unknown.push(format!("`{}`", cap(id)));
        } else if !out.iter().any(|m| m.as_str() == id) {
            out.push(MemoryId::new(id));
        }
    }
    if !unknown.is_empty() {
        return Err(format!(
            "{} {} not among the memories shown",
            unknown.join(", "),
            if unknown.len() == 1 { "is" } else { "are" }
        ));
    }
    if out.is_empty() {
        return Err("`source_ids` is empty; a note keeps at least one memory".into());
    }
    Ok((text, out))
}
