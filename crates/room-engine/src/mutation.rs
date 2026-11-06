//! Random mutation (design §5.4; v0 Task 10).
//!
//! One operator, drawn from the current `mutation_operators` rule by
//! `Rng::for_draw(rng_seed, ["mutation-op", day, persona])`, is applied by
//! one `CallKind::Mutate` model call forced (D12) to call `mutate {text}`.
//! `adopt_foreign_value` also shows an excerpt of a random library seed's
//! philosophy (never one of the persona's own lineage, [`lineage`]). The new text becomes the next
//! version: `by = {mutation, <op>, random}`, reason `random mutation: <op>`,
//! no evidence (allowed for random mutations only), `mutation =
//! random:<op>`. It is permanent like every version.
//!
//! An answer that is not one valid `mutate` call is retried once, told why;
//! still invalid → `reflection.failed { reason: "mutate" }` and the persona
//! keeps its text. Router errors (kill, pause, HTTP) propagate.
//!
//! This module also holds [`forced_call`], the one-tool structured call the
//! birth's blend shares.

use std::fmt::Write;

use room_core::event::{Actor, By, ByKind, Provenance};
use room_core::id::{EventId, PersonaId, prefix};
use room_core::kinds::{
    EventKind, Mutation, ReflectionFailed, ToolCalled, ToolOutcome, ToolResult,
};
use room_llm::{CallContext, CallKind, ChatRequest, ChatResponse, Message, Role};
use room_tools::tools::MUTATE;
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::philosophy::{NewVersion, PersonaVersion, new_version};
use crate::prompt::{cap, clean};
use crate::rng::Rng;
use crate::rules;
use crate::tools::schemas;
use crate::turn::{call_model, echo};

/// The actor of a mutation's calls, version and failure.
pub const MUTATION_ACTOR: &str = "mutation";
/// `by.via` of a random mutation's version.
pub const RANDOM_VIA: &str = "random";
/// `reflection.failed.reason` of a failed mutation.
pub const MUTATE_FAILED: &str = "mutate";
/// Output budget of one blend or mutate call (the router clamps it).
/// Final review I3: a whole philosophy, so 2048.
pub const STRUCTURED_MAX_TOKENS: u32 = 2048;

/// What each operator asks the model to do.
pub fn instruction(op: &str) -> &'static str {
    match op {
        "invert_stance" => {
            "invert_stance: take one central stance of this philosophy and turn it into its \
             opposite, then rewrite the whole philosophy so it holds together around the \
             inverted stance."
        }
        "adopt_foreign_value" => {
            "adopt_foreign_value: take one value from the foreign philosophy below and make it \
             this persona's own, rewriting the whole philosophy so the value fits."
        }
        "drop_belief" => {
            "drop_belief: remove one belief of this philosophy entirely, and rewrite the rest \
             so nothing depends on it any more."
        }
        "amplify" => {
            "amplify: take one belief of this philosophy and make it far stronger and more \
             central than it is, rewriting the whole philosophy around it."
        }
        _ => "change this philosophy in one clear way.",
    }
}

/// A forced-tool answer that passed its check.
pub(crate) struct Accepted<T> {
    pub value: T,
    /// The accepted call's `tool.called` event.
    pub called: EventId,
}

/// How a forced-tool call ended (router errors aside).
pub(crate) enum Structured<T> {
    Accepted(Accepted<T>),
    /// Both attempts failed (each reason is in its `tool.result`);
    /// `response` is the second `model.response`. Token budget: or the
    /// first, when it was still cut off at its token budget (no correction
    /// is sent).
    Failed {
        response: EventId,
    },
}

/// One structured call: `req` offers and forces `tool`; every tool call of
/// the answer is recorded (`tool.called` by `actor`, then `tool.result`);
/// the first `tool` call is checked. No accepted call → one retry with the
/// answer echoed and the reason, then [`Structured::Failed`].
pub(crate) async fn forced_call<T>(
    engine: &mut Engine,
    ctx: CallContext,
    mut req: ChatRequest,
    tool: &str,
    actor: &Actor,
    check: impl Fn(&Value) -> Result<T, String>,
) -> Result<Structured<T>, EngineError> {
    let first = call_model(engine, &ctx, "persona", req.clone(), None).await?;
    let reason = match record(
        engine,
        tool,
        actor,
        &first.response,
        &first.response_event,
        1,
        &check,
    )? {
        Ok(a) => return Ok(Structured::Accepted(a)),
        Err(reason) => reason,
    };
    // Token budget: still cut off after the router's escalation; a
    // correction at the base budget would be cut off again.
    if first.response.truncated {
        return Ok(Structured::Failed {
            response: first.response_event,
        });
    }
    req.messages.push(Message {
        role: Role::Assistant,
        content: echo(&first.response),
    });
    req.messages.push(Message {
        role: Role::User,
        content: format!(
            "Your answer was not accepted: {reason}. Nothing was written. Call {tool} once \
             more, with every field filled in."
        ),
    });
    let retry = CallContext {
        caused_by: Some(first.response_event.clone()),
        ..ctx
    };
    let second = call_model(engine, &retry, "persona", req, None).await?;
    match record(
        engine,
        tool,
        actor,
        &second.response,
        &second.response_event,
        2,
        &check,
    )? {
        Ok(a) => Ok(Structured::Accepted(a)),
        Err(_) => Ok(Structured::Failed {
            response: second.response_event,
        }),
    }
}

// v1 Task 7: shared with the drift auditor.
pub(crate) fn record<T>(
    engine: &mut Engine,
    tool: &str,
    actor: &Actor,
    response: &ChatResponse,
    response_event: &EventId,
    attempt: u32,
    check: &impl Fn(&Value) -> Result<T, String>,
) -> Result<Result<Accepted<T>, String>, EngineError> {
    let mut accepted: Option<Accepted<T>> = None;
    let mut failure: Option<String> = None;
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
        let (outcome, message) = if call.name != tool {
            (
                ToolOutcome::Denied,
                format!(
                    "`{}` is not offered here; the only tool is {tool}",
                    cap(&call.name)
                ),
            )
        } else if accepted.is_some() {
            (
                ToolOutcome::Failed,
                format!("only the first {tool} call is read"),
            )
        } else {
            match call.arguments.as_ref().map(check) {
                None => {
                    let r = "the arguments are not valid JSON".to_owned();
                    failure.get_or_insert(r.clone());
                    (ToolOutcome::Malformed, r)
                }
                Some(Err(r)) => {
                    failure.get_or_insert(r.clone());
                    (ToolOutcome::Malformed, r)
                }
                Some(Ok(value)) => {
                    accepted = Some(Accepted {
                        value,
                        called: called.id.clone(),
                    });
                    (ToolOutcome::Ok, "accepted".to_owned())
                }
            }
        };
        engine.append(
            engine
                .event_now(
                    actor.clone(),
                    EventKind::ToolResult(ToolResult {
                        call_id,
                        tool: call.name.clone(),
                        outcome,
                        result: json!({ "message": message }),
                        untrusted: false,
                        error: None,
                    }),
                )
                .caused_by(called.id),
        )?;
    }
    Ok(accepted.ok_or_else(|| {
        failure.unwrap_or_else(|| format!("you did not call {tool}; the answer is a {tool} call"))
    }))
}

/// `text` of an object with exactly the keys in `keys` (all strings,
/// non-blank); `Err(reason)` in plain language.
pub(crate) fn text_fields(args: &Value, keys: &[&str]) -> Result<Vec<String>, String> {
    let Some(obj) = args.as_object() else {
        return Err("the arguments are not an object".into());
    };
    if let Some(k) = obj.keys().find(|k| !keys.contains(&k.as_str())) {
        return Err(format!("unknown field `{}`", cap(k)));
    }
    keys.iter()
        .map(|k| match obj.get(*k).and_then(Value::as_str) {
            Some(t) if !t.trim().is_empty() => Ok(t.to_owned()),
            _ => Err(format!("`{k}` must be non-blank text")),
        })
        .collect()
}

// v0 Task 10 fix round 1
/// `persona` and every ancestor of it in this room (parents, their
/// parents, …), from the `personas` rows, plus each one's library seeds
/// (v2 Task 2).
pub fn lineage(
    store: &room_store::Store,
    room: &room_core::id::RoomId,
    persona: &PersonaId,
) -> Result<std::collections::BTreeSet<PersonaId>, EngineError> {
    let mut seen = std::collections::BTreeSet::from([persona.clone()]);
    let mut todo = vec![persona.clone()];
    while let Some(p) = todo.pop() {
        // v2 Task 2 (D53): a mixed newcomer's own seeds are its lineage.
        seen.extend(store.born_seeds(room, &p)?);
        if let Some(row) = store.persona_row(room, &p)? {
            for parent in row.parents {
                if seen.insert(parent.clone()) {
                    todo.push(parent);
                }
            }
        }
    }
    Ok(seen)
}

/// Applies one random mutation to living `persona` (caused by
/// `caused_by`). `Ok(None)` when no operator is allowed or the call failed
/// twice (`reflection.failed { reason: "mutate" }` recorded).
pub async fn random(
    engine: &mut Engine,
    persona: &PersonaId,
    caused_by: Option<EventId>,
) -> Result<Option<PersonaVersion>, EngineError> {
    let Some(p) = engine
        .store
        .lock()
        .living_persona(&engine.room_id, persona)?
    else {
        return Err(EngineError::UnknownPersona(persona.clone()));
    };
    let ops: Vec<String> = rules::get(&engine.store.lock(), &engine.room_id, "mutation_operators")?;
    if ops.is_empty() {
        return Ok(None);
    }
    let day = engine.day.to_string();
    let mut rng = Rng::for_draw(engine.rng_seed, &["mutation-op", &day, persona.as_str()]);
    let op = ops[usize::try_from(rng.below(ops.len() as u64)).expect("index fits usize")].clone();
    // v0 Task 10: the foreign value comes from a library seed (never the
    // persona's own); with no library at hand (a resumed engine without
    // `paths.seeds`), from another living persona's philosophy, so the
    // drawn operator never changes with the process's state.
    let foreign: Option<(String, String)> = if op == "adopt_foreign_value" {
        // Fix round 1: never its own lineage (a clone's original seed, a
        // child's parents and their ancestors).
        let own = lineage(&engine.store.lock(), &engine.room_id, persona)?;
        let mut pool: Vec<(String, String)> = engine
            .seed_library()?
            .into_iter()
            .filter(|s| !own.contains(&s.id))
            .map(|s| (s.name, s.philosophy))
            .collect();
        if pool.is_empty() {
            pool = engine
                .store
                .lock()
                .living_personas(&engine.room_id)?
                .into_iter()
                .filter(|o| !own.contains(&o.persona_id))
                .map(|o| (o.name, o.philosophy))
                .collect();
        }
        (!pool.is_empty()).then(|| {
            let i = usize::try_from(rng.below(pool.len() as u64)).expect("index fits usize");
            pool[i].clone()
        })
    } else {
        None
    };
    engine.check_walls()?;

    let mut system = String::new();
    let _ = write!(
        system,
        "You apply one random mutation to the philosophy of a persona in the room. The \
         persona did not choose it, and it is permanent. The mutation:\n{}\n\n\
         Call mutate once with the whole new philosophy, first person, in the persona's own \
         voice, about as long as it is now.",
        instruction(&op)
    );
    let mut user = String::new();
    let _ = write!(
        user,
        "The philosophy of {} (id: {}), version {}:\n{}\n",
        clean(&p.name),
        clean(p.persona_id.as_str()),
        p.version,
        clean(&p.philosophy).trim_end()
    );
    if let Some((name, text)) = &foreign {
        let _ = write!(
            user,
            "\nThe foreign philosophy, from {}:\n{}\n",
            clean(name),
            clean(&cap(text))
        );
    }
    user.push_str("\nMutate now.\n");
    let actor = Actor::system(MUTATION_ACTOR);
    let ctx = CallContext {
        actor: actor.clone(),
        session_id: Some(engine.session_id()),
        group_id: None,
        turn_id: None,
        caused_by: caused_by.clone(),
        persona: Some(persona.clone()),
        day: engine.day,
        round: engine.round,
        slot: 0,
        kind: CallKind::Mutate,
    };
    let req = ChatRequest {
        system,
        messages: vec![Message {
            role: Role::User,
            content: user,
        }],
        tools: schemas(&[MUTATE.to_owned()]),
        max_tokens: STRUCTURED_MAX_TOKENS,
        temperature: None,
        // Ruling D12: the model must call mutate.
        tool_choice: Some(MUTATE.to_owned()),
    };
    let current = p.philosophy.clone();
    let check = |args: &Value| {
        let mut f = text_fields(args, &["text"])?;
        let text = f.remove(0);
        if text == current {
            return Err("the text is the philosophy as it is; a mutation changes it".into());
        }
        Ok(text)
    };
    match forced_call(engine, ctx, req, MUTATE, &actor, check).await? {
        Structured::Accepted(a) => {
            let v = new_version(
                engine,
                actor,
                Some(a.called),
                NewVersion {
                    persona_id: persona.clone(),
                    text: a.value,
                    provenance: Provenance {
                        by: By {
                            kind: ByKind::Mutation,
                            id: op.clone(),
                            via: RANDOM_VIA.into(),
                        },
                        reason: format!("random mutation: {op}"),
                        evidence: vec![],
                    },
                    mutation: Mutation::Random(op),
                },
            )?;
            Ok(Some(v))
        }
        Structured::Failed { response, .. } => {
            engine.append(
                engine
                    .event_now(
                        actor,
                        EventKind::ReflectionFailed(ReflectionFailed {
                            persona_id: persona.clone(),
                            reason: MUTATE_FAILED.to_owned(),
                        }),
                    )
                    .caused_by(response),
            )?;
            Ok(None)
        }
    }
}
