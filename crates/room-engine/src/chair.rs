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
