//! v2 Task 3 (design v2 §5.6, §6; D49, D51, D52): what the engine records
//! about genes whenever it takes up a room, at each resume and each day
//! start. Without a pool it does nothing, so a v1 room stays byte-equal.
//!
//! 1. **D49**: a room that gains a pool (a v1 room at its first v2 start)
//!    gets the `model_mutation_rate` rule seeded, as a new pooled room
//!    does at `room.started`, so personas can vote on it.
//! 2. **D52**: each living persona without a gene gets one
//!    `persona.gene_recorded` (system): the route it ran on, the
//!    `moderator` route for the Moderator and the `persona` route for the
//!    rest. Once recorded it has a gene, so it is never recorded again.
//! 3. **D51**: each living persona whose gene cannot be called (not in the
//!    pool, its provider not configured, or not priced) runs on the
//!    `[models] persona` route; `persona.model_fallback` is recorded when
//!    that starts or its `using`/`reason` changes, and
//!    `persona.model_restored` when the gene can be called again. The
//!    router is fixed for the life of a process, so a check at each resume
//!    and day start sees every change. The gene itself never changes.

use room_core::event::{Actor, By, ByKind, Provenance};
use room_core::id::EventId;
use room_core::kinds::{
    EventKind, PersonaGeneRecorded, PersonaModelFallback, PersonaModelRestored, RuleApplied,
};
use room_llm::{FALLBACK_ROLE, RouterError};
use room_store::ModelSwitch;
use serde_json::Value;

use crate::engine::{Engine, EngineError};
use crate::personas::MODERATOR_ID;

/// The actor of every event this module writes.
const ACTOR: &str = "genes";

/// See the module docs. `cause` is the event that took the room up
/// (`day.started`), when there is one.
pub fn reconcile(engine: &mut Engine, cause: Option<EventId>) -> Result<(), EngineError> {
    if engine.router.pool().is_none() {
        return Ok(());
    }
    seed_pool_rules(engine, cause.as_ref())?;
    let room = engine.room_id.clone();
    let living = engine.store.lock().living_personas(&room)?;
    for p in living {
        let id = p.persona_id;
        let known = engine.store.lock().persona_gene(&room, &id)?;
        let gene = match known {
            Some(g) => g,
            None => {
                // D52: what a gene-less persona really ran on (turn.rs:
                // the Moderator's own calls take the `moderator` role).
                let role = if id.as_str() == MODERATOR_ID {
                    "moderator"
                } else {
                    "persona"
                };
                let model = role_model(engine, role)?;
                let body = EventKind::PersonaGeneRecorded(PersonaGeneRecorded {
                    persona_id: id.clone(),
                    model: model.clone(),
                });
                append(engine, body, cause.as_ref())?;
                model
            }
        };
        let last = engine.store.lock().model_switch(&room, &id)?;
        match engine.router.gene_unavailable(&gene) {
            Some(reason) => {
                let using = role_model(engine, FALLBACK_ROLE)?;
                let same = matches!(&last, Some(ModelSwitch::Fallback { using: u, reason: r })
                    if *u == using && r == reason);
                if !same {
                    let body = EventKind::PersonaModelFallback(PersonaModelFallback {
                        persona_id: id,
                        gene,
                        using,
                        reason: reason.to_owned(),
                    });
                    append(engine, body, cause.as_ref())?;
                }
            }
            None => {
                if matches!(last, Some(ModelSwitch::Fallback { .. })) {
                    let body = EventKind::PersonaModelRestored(PersonaModelRestored {
                        persona_id: id,
                        gene,
                    });
                    append(engine, body, cause.as_ref())?;
                }
            }
        }
    }
    Ok(())
}

fn role_model(engine: &Engine, role: &str) -> Result<room_core::config::ModelRef, EngineError> {
    engine
        .router
        .role_model(role)
        .cloned()
        .ok_or_else(|| EngineError::Router(RouterError::UnknownRole(role.to_owned())))
}

fn append(
    engine: &mut Engine,
    body: EventKind,
    cause: Option<&EventId>,
) -> Result<(), EngineError> {
    let mut new = engine.event_now(Actor::system(ACTOR), body);
    if let Some(c) = cause {
        new = new.caused_by(c.clone());
    }
    engine.append(new)?;
    Ok(())
}

/// D49: a pool rule the room was never seeded with (it started without a
/// pool) is seeded now, v1, from the room's knobs.
fn seed_pool_rules(engine: &mut Engine, cause: Option<&EventId>) -> Result<(), EngineError> {
    for rule in crate::rules::POOL_RULES {
        let has = engine
            .store
            .lock()
            .current_rule(&engine.room_id, rule)?
            .is_some();
        if has {
            continue;
        }
        let value = match *rule {
            "model_mutation_rate" => Value::from(engine.knobs.persona.model_mutation_rate),
            other => {
                return Err(EngineError::Rules(format!(
                    "pool rule `{other}` has no knob to seed it from"
                )));
            }
        };
        let body = EventKind::RuleApplied(RuleApplied {
            rule: (*rule).to_owned(),
            from_version: None,
            to_version: 1,
            value,
            provenance: Provenance {
                by: By {
                    kind: ByKind::System,
                    id: "config".into(),
                    via: "seed".into(),
                },
                reason: "seeded at the room's first start with a model pool (v2 upgrade)".into(),
                evidence: vec!["room.toml".into()],
            },
        });
        let mut new = engine.event_now(Actor::system("rules"), body);
        if let Some(c) = cause {
            new = new.caused_by(c.clone());
        }
        engine.append(new)?;
    }
    Ok(())
}
