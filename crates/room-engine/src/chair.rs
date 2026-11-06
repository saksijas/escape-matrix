//! The chair rule: who speaks when in a round (design §5.2, §5.11; v0
//! Task 6).
//!
//! Round-robin in seating order starting after the Moderator, Moderator
//! last. Every `challenge_every`-th round the chair adds one challenge
//! turn, just before the Moderator, for a random non-moderator other than
//! the last speaker, told to challenge that speaker.

use room_core::id::PersonaId;
use serde::Deserialize;

use crate::rng::Rng;

/// The `chair` rule's value (design §5.11 schema).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChairRule {
    pub moderator_id: String,
    pub moderator_last: bool,
    /// `0` = no challenge turns.
    pub challenge_every: u32,
}

/// One turn of a round, in order; its index is the turn's `slot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub persona_id: PersonaId,
    /// A challenge turn: the persona to challenge.
    pub challenge: Option<PersonaId>,
}

/// The order of one round.
pub struct Order;

impl Order {
    /// The slots of `round` for `living` (seating order). `rng` is the
    /// round's draw, `Rng::for_draw(rng_seed, &["challenge", day, round])`.
    pub fn compute(rule: &ChairRule, living: &[PersonaId], round: u32, rng: &mut Rng) -> Vec<Slot> {
        let is_mod = |p: &PersonaId| p.as_str() == rule.moderator_id;
        let slot = |p: &PersonaId| Slot {
            persona_id: p.clone(),
            challenge: None,
        };
        let mut order: Vec<Slot> = if rule.moderator_last {
            living.iter().filter(|p| !is_mod(p)).map(slot).collect()
        } else {
            living.iter().map(slot).collect()
        };

        let challenge_round = rule.challenge_every > 0 && round % rule.challenge_every == 0;
        let last = order.last().map(|s| s.persona_id.clone());
        if let (true, Some(last)) = (challenge_round, last) {
            let pool: Vec<&PersonaId> = living
                .iter()
                .filter(|p| !is_mod(p) && **p != last)
                .collect();
            if !pool.is_empty() {
                let i = usize::try_from(rng.below(pool.len() as u64)).expect("index fits usize");
                order.push(Slot {
                    persona_id: pool[i].clone(),
                    challenge: Some(last),
                });
            }
        }

        if rule.moderator_last {
            if let Some(m) = living.iter().find(|p| is_mod(p)) {
                order.push(slot(m));
            }
        }
        order
    }
}

// v2.1 Task 2 (design v2.1 A5)
/// The round's order split where extra turns go: the slots the chair's
/// order gives (the challenge slot included, in its place), and the
/// Moderator's closing slot when the rule makes it speak last. Extra turns
/// (`floor.granted`) come after the first and before the second, so the
/// Moderator still speaks last and `challenge_every` keeps its slot. With
/// `moderator_last = false` (or no living Moderator) nothing is split off
/// and extra turns close the round. Slot numbers are unchanged for the
/// order's own slots; extra turns take the next ones, and the closing slot
/// the one after them.
pub fn split_closing(rule: &ChairRule, mut order: Vec<Slot>) -> (Vec<Slot>, Option<Slot>) {
    let closes = rule.moderator_last
        && order
            .last()
            .is_some_and(|s| s.persona_id.as_str() == rule.moderator_id && s.challenge.is_none());
    let closing = if closes { order.pop() } else { None };
    (order, closing)
}

// v0 Task 10
/// `by` of a chair hand-off.
pub const HANDOFF_VIA: &str = "handoff";

// v0 Task 10
/// Chair hand-off (design §5.4): when the chair's `moderator_id` is no
/// longer living, the rule passes to the living persona with the highest
/// `relational_shift` today (ties: seating order) as a new `rule.applied`
/// by `{system, chair, handoff}`, caused by the old chair's retirement.
/// Its philosophy and model role are unchanged (D9). Returns the new chair,
/// or `None` when the chair is living (or nobody is). Idempotent: once
/// applied, the chair is living again.
pub fn hand_off(
    engine: &mut crate::engine::Engine,
) -> Result<Option<PersonaId>, crate::engine::EngineError> {
    use room_core::event::{Actor, By, ByKind, Provenance};
    use room_core::kinds::{EventKind, RuleApplied};

    let room = engine.room_id.clone();
    let Some((version, value)) = engine.store.lock().current_rule(&room, "chair")? else {
        return Ok(None);
    };
    let rule: ChairRule = crate::rules::get(&engine.store.lock(), &room, "chair")?;
    let living = engine.store.lock().living_personas(&room)?;
    if living
        .iter()
        .any(|p| p.persona_id.as_str() == rule.moderator_id)
    {
        return Ok(None);
    }
    let mut best: Option<(f64, PersonaId, Option<room_core::id::EventId>)> = None;
    for p in &living {
        let row = engine
            .store
            .lock()
            .vitality_on(&room, &p.persona_id, engine.day)?;
        let shift = row.as_ref().map_or(0.0, |r| r.relational_shift);
        if best.as_ref().is_none_or(|(b, _, _)| shift > *b) {
            best = Some((shift, p.persona_id.clone(), row.map(|r| r.event_id)));
        }
    }
    let Some((shift, chair, vitality)) = best else {
        return Ok(None);
    };
    let mut new_value = value;
    new_value["moderator_id"] = serde_json::Value::String(chair.to_string());
    let ids: Vec<PersonaId> = living.iter().map(|p| p.persona_id.clone()).collect();
    let new_value =
        crate::rules::validate_patch("chair", &serde_json::json!({ "value": new_value }), &ids)
            .map_err(crate::engine::EngineError::Rules)?;
    let retired = engine
        .store
        .lock()
        .retired_personas(&room)?
        .into_iter()
        .rev()
        .find(|r| r.persona_id.as_str() == rule.moderator_id);
    let mut evidence: Vec<String> = retired.iter().map(|r| r.event_id.to_string()).collect();
    evidence.extend(vitality.map(|v| v.to_string()));
    let body = EventKind::RuleApplied(RuleApplied {
        rule: "chair".into(),
        from_version: Some(version),
        to_version: version + 1,
        value: new_value,
        provenance: Provenance {
            by: By {
                kind: ByKind::System,
                id: "chair".into(),
                via: HANDOFF_VIA.into(),
            },
            reason: format!(
                "the chair {} is retired; it passes to {chair}, the living persona with the \
                 highest relational_shift today ({shift:.3})",
                rule.moderator_id
            ),
            evidence,
        },
    });
    let mut e = engine.event_now(Actor::system("chair"), body);
    if let Some(r) = retired {
        e = e.caused_by(r.event_id);
    }
    engine.append(e)?;
    Ok(Some(chair))
}
