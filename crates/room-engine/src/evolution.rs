//! The evolution tick: end of day step 3 (design §5.2, §5.4; v0 Task 10).
//!
//! In order, on the engine's day:
//! 1. **Vitality** for every living persona not born today
//!    ([`crate::vitality`]), one `vitality.computed` each.
//! 2. **Stagnation** (the window is the `stagnation` rule's `days`, kept
//!    equal to `stagnation_days` by [`crate::rules::mirror_window`]): a
//!    persona whose last `stagnation.days` vitality rows
//!    (consecutive days ending today) all have `rewrite_delta <
//!    rewrite_delta_lt` and `memory_novelty < memory_novelty_lt` is
//!    *nominated* (v2 Task 4, D45, D50): `stagnation.nominated {persona_id,
//!    signal}`, then one supervisor judgement ([`crate::supervisor`]).
//!    Only `stagnant` retires it: `persona.retired { reason: "stagnation" }`
//!    caused by the `supervisor.judged`, the same tick. `evolving`, a
//!    failure or a clamp: it lives, and may be nominated again on a later
//!    day. (Before v2 the rule alone retired, via `stagnation.flagged`,
//!    which old logs keep.) No reprieve of a retirement.
//! 3. **Chair hand-off** ([`crate::chair::hand_off`]) if the chair retired.
//! 4. **Births** while living < `population` ([`crate::birth::one`]), each
//!    caused by the oldest retirement not yet replaced. None possible → the
//!    room carries on short (ruling D14), recorded once a day as
//!    `rule.rejected { rule: "population", reason: "population not reached: …" }`.
//!
//!    4c. v2 Task 5 (D54) **Chosen births** ([`crate::birth::chosen`]): a
//!    mutual `child.wished` of today, both parents living, gives at most
//!    one child a day while living < `population_max`; otherwise
//!    `child.wish_lapsed`. Here, not earlier: a parent retired in step 2
//!    is no parent, and the refill (4b) keeps `population` first, so a
//!    chosen child is extra and never takes the room past `population_max`.
//! 5. **Forced mutation**: each living persona not born today, with
//!    probability `mutation_rate` (`Rng::for_draw(rng_seed, ["mutation",
//!    day, persona])`), gets [`crate::mutation::random`].
//!
//! Idempotent across a crash mid-tick (a resumed day goes straight back to
//! the tick, see `day.rs`): a vitality row per (persona, day) is never
//! computed twice (and a unique index refuses it); a nomination already
//! recorded is reused, a supervisor outcome already recorded is read back
//! (never asked again), and the retire-once trigger forbids a second
//! retirement;
//! births are counted against `population` and keyed by the retirement they
//! replace; a child born before the crash without its mutation gets it; a
//! persona mutated (or failed) today is not mutated again.

use room_core::event::Actor;
use room_core::id::PersonaId;
use room_core::json::Finite;
use room_core::kinds::{BirthKind, EventKind, PersonaRetired, RuleRejected};
use room_core::kinds::{SignalDay, StagnationSignal}; // v2 Task 4
use serde::Deserialize;
use serde_json::json;

use crate::engine::{Engine, EngineError};
use crate::rng::Rng;
use crate::supervisor::{self, Stagnant, Verdict}; // v2 Task 4
use crate::vitality::{self, EVOLUTION_ACTOR};
use crate::{birth, chair, mutation, rules};

/// The `stagnation` rule's value (design §5.11).
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StagnationRule {
    pub rewrite_delta_lt: f64,
    pub memory_novelty_lt: f64,
    pub days: u32,
}

/// `rule.rejected.reason` prefix of a population shortfall (fix round 1).
pub const SHORT_PREFIX: &str = "population not reached";

/// `persona.retired.reason` of a stagnation retirement.
pub const STAGNATION_REASON: &str = "stagnation";

fn born_today(engine: &Engine, persona: &PersonaId) -> Result<bool, EngineError> {
    Ok(engine
        .store
        .lock()
        .persona_row(&engine.room_id, persona)?
        .is_some_and(|r| r.birth_day == Some(engine.day)))
}

// v2 Task 4
fn finite(x: f64) -> Finite {
    Finite::new(x).unwrap_or_else(|_| Finite::new(0.0).expect("0 is finite"))
}

// v2 Task 4 (D45)
/// Retires `persona` for stagnation: only with the supervisor's `stagnant`
/// verdict, which causes it. The retire-once trigger forbids a second.
fn retire(engine: &mut Engine, persona: &PersonaId, verdict: &Stagnant) -> Result<(), EngineError> {
    engine.append(
        engine
            .event_now(
                Actor::system(EVOLUTION_ACTOR),
                EventKind::PersonaRetired(PersonaRetired {
                    persona_id: persona.clone(),
                    reason: STAGNATION_REASON.into(),
                    day: engine.day,
                }),
            )
            .caused_by(verdict.judged().clone()),
    )?;
    Ok(())
}

/// Runs the tick for the engine's day.
pub async fn tick(engine: &mut Engine) -> Result<(), EngineError> {
    let room = engine.room_id.clone();
    let day = engine.day;
    let living = engine.store.lock().living_personas(&room)?;
    let ids: Vec<_> = living.iter().map(|p| p.persona_id.clone()).collect();

    // 1. Vitality.
    for id in &ids {
        if born_today(engine, id)? || engine.store.lock().vitality_on(&room, id, day)?.is_some() {
            continue;
        }
        let v = vitality::compute(&engine.store.lock(), &engine.room_id, id, day, &ids)?;
        vitality::record(engine, id, &v)?;
    }

    // 2. v2 Task 4 (design v2 §5.4; D45, D50): stagnation nominates, the
    // supervisor judges, and only both together retire, the same tick.
    let rule: StagnationRule = rules::get(&engine.store.lock(), &room, "stagnation")?;
    for id in &ids {
        let Some(from) = (day + 1).checked_sub(rule.days) else {
            continue;
        };
        if rule.days == 0 || from == 0 {
            continue;
        }
        let rows = engine.store.lock().vitality_window(&room, id, from, day)?;
        let consecutive = rows.len() == rule.days as usize
            && rows.iter().zip(from..=day).all(|(r, d)| r.day == d);
        let stagnant = rows.iter().all(|r| {
            r.rewrite_delta < rule.rewrite_delta_lt && r.memory_novelty < rule.memory_novelty_lt
        });
        if !(consecutive && stagnant) {
            continue;
        }
        let last = rows.last().map(|r| r.event_id.clone()).expect("days > 0");
        let signal = StagnationSignal {
            days: rule.days,
            rewrite_delta_lt: finite(rule.rewrite_delta_lt),
            memory_novelty_lt: finite(rule.memory_novelty_lt),
            window: rows
                .iter()
                .map(|r| SignalDay {
                    day: r.day,
                    rewrite_delta: finite(r.rewrite_delta),
                    memory_novelty: finite(r.memory_novelty),
                })
                .collect(),
        };
        let nomination = supervisor::nominate(engine, id, signal, last)?;
        if let Verdict::Stagnant(verdict) = supervisor::judge(engine, &nomination).await? {
            retire(engine, id, &verdict)?;
        }
    }

    // 3. The chair passes on if its holder retired.
    chair::hand_off(engine)?;

    // 4a. A child (or, v2 Task 2, a mixed newcomer) born before a crash,
    // without its mutation yet.
    let fetched = engine.store.lock().living_personas(&room)?;
    for p in fetched {
        let Some(row) = engine.store.lock().persona_row(&room, &p.persona_id)? else {
            continue;
        };
        // v2 Task 2 (D53): a mixed newcomer (v1 is a blend) too.
        let blended = row.birth_kind == BirthKind::Child
            || (row.birth_kind == BirthKind::Immigrant
                && p.version == 1
                && engine
                    .store
                    .lock()
                    .current_version(&room, &p.persona_id)?
                    .is_some_and(|v| v.mutation == room_core::kinds::Mutation::Blend));
        if blended
            && row.birth_day == Some(day)
            && p.version == 1
            && !engine.store.lock().mutated_on(&room, &p.persona_id, day)?
        {
            mutation::random(engine, &p.persona_id, None).await?;
        }
    }

    // 4b. Births keep the population. Fix round 1 (ruling D14): when no
    // birth is possible the room carries on below `population`; the shortfall
    // is recorded once a day as `rule.rejected { population }`. Only fewer
    // than two living collapses the room (the day loop's check).
    let population: u32 = rules::get(&engine.store.lock(), &room, "population")?;
    loop {
        let living = engine.store.lock().living_personas(&room)?.len();
        if living >= population as usize {
            break;
        }
        let cause = engine
            .store
            .lock()
            .unreplaced_retirements(&room)?
            .into_iter()
            .next();
        if birth::one(engine, cause).await?.is_none() {
            if !engine.store.lock().population_short_on(&room, day)? {
                let body = EventKind::RuleRejected(RuleRejected {
                    rule: "population".into(),
                    patch: json!({ "value": population }),
                    reason: format!(
                        "{SHORT_PREFIX}: {living} living of {population}; no two parents, no \
                         retired persona left to clone, no unseated seed in the library"
                    ),
                });
                engine.append(engine.event_now(Actor::system(EVOLUTION_ACTOR), body))?;
            }
            break;
        }
    }

    // 4c. v2 Task 5 (design v2 §5.7, D54): chosen births, after the
    // retirements (a parent retired today cannot be one) and after the
    // refill (the room's own births keep `population` first; a chosen child
    // is extra, counted against `population_max`, so the room never passes
    // it). At most one a day; nobody is retired for it.
    birth::chosen(engine).await?;

    // 5. Forced mutation, a dial.
    let rate: f64 = rules::get(&engine.store.lock(), &room, "mutation_rate")?;
    let day_s = day.to_string();
    let fetched = engine.store.lock().living_personas(&room)?;
    for p in fetched {
        if born_today(engine, &p.persona_id)?
            || engine.store.lock().mutated_on(&room, &p.persona_id, day)?
        {
            continue;
        }
        let u = Rng::for_draw(
            engine.rng_seed,
            &["mutation", &day_s, p.persona_id.as_str()],
        )
        .unit();
        if u < rate {
            mutation::random(engine, &p.persona_id, None).await?;
        }
    }
    Ok(())
}
