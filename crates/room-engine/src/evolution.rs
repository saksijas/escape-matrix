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
//!
//!    v2 final fix wave (V-R14, Mustafa 2026-11-06), two engine walls:
//!    - **One retirement a day** ([`STAGNATION_RETIREMENTS_PER_DAY`]).
//!      Every nominee is recorded first; they are then judged longest
//!      streak first (consecutive days under both bounds, ending today;
//!      ties in seating order). The first `stagnant` retires; every nominee
//!      after it is not judged but `stagnation.deferred { reason: "one
//!      retirement a day" }`. "Retired today" is read from the log.
//!    - **Cooldown** ([`EVOLVING_COOLDOWN_DAYS`]): a persona judged
//!      `evolving` on day `d` is not nominated on days `d+1..=d+3`. A
//!      deferred nominee was not judged and has no cooldown.
//! 3. **Chair hand-off** ([`crate::chair::hand_off`]) if the chair retired;
//!    again after step 4b's births (I1), so a chair left with nobody
//!    living passes to a newborn.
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
use room_core::kinds::StagnationDeferred; // v2 final fix wave (C1)
use room_core::kinds::{BirthKind, EventKind, PersonaRetired, RuleRejected};
use room_core::kinds::{SignalDay, StagnationSignal}; // v2 Task 4
use serde::Deserialize;
use serde_json::json;

use crate::engine::{Engine, EngineError};
use crate::rng::Rng;
use crate::supervisor::{self, Stagnant, Verdict}; // v2 Task 4
use crate::vitality::{self, EVOLUTION_ACTOR};
use crate::{birth, mutation, rules, wealth}; // v3 Task 5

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

// v2 final fix wave (C1, V-R14)
/// The engine wall on stagnation retirements: at most this many a room a
/// day (Mustafa 2026-11-06). Not a rule: personas cannot vote it.
pub const STAGNATION_RETIREMENTS_PER_DAY: u32 = 1;

// v2 final fix wave (C1)
/// `stagnation.deferred.reason`.
pub const DEFER_REASON: &str = "one retirement a day";

// v2 final fix wave (I2, V-R14)
/// After a `supervisor.judged { evolving }` on day `d`, the persona is
/// not nominated on days `d+1 ..= d+EVOLVING_COOLDOWN_DAYS` (Mustafa
/// 2026-11-06: three days). A fixed wall like the cap, not the votable
/// `stagnation.days`.
pub const EVOLVING_COOLDOWN_DAYS: u32 = 3;

// v2 final fix wave
/// One day of vitality under both of the rule's bounds.
fn under(rule: &StagnationRule, r: &room_store::VitalityRow) -> bool {
    r.rewrite_delta < rule.rewrite_delta_lt && r.memory_novelty < rule.memory_novelty_lt
}

// v2 final fix wave (C1)
/// How many consecutive days, ending today, `persona`'s vitality has been
/// under both bounds (under the v2 default: days without a rewrite).
fn streak(engine: &Engine, persona: &PersonaId, rule: &StagnationRule) -> Result<u32, EngineError> {
    let rows = engine
        .store
        .lock()
        .vitality_window(&engine.room_id, persona, 0, engine.day)?;
    let mut n = 0;
    let mut want = engine.day;
    for r in rows.iter().rev() {
        if r.day != want || !under(rule, r) {
            break;
        }
        n += 1;
        let Some(d) = want.checked_sub(1) else { break };
        want = d;
    }
    Ok(n)
}

// v2 final fix wave (I2)
/// Whether `persona` was judged `evolving` within the last
/// [`EVOLVING_COOLDOWN_DAYS`] days before today (from the log, through the
/// `supervisor_verdicts` projection). A deferral is no verdict, so no
/// cooldown.
fn on_cooldown(engine: &Engine, persona: &PersonaId) -> Result<bool, EngineError> {
    let Some(to) = engine.day.checked_sub(1) else {
        return Ok(false);
    };
    let from = engine.day.saturating_sub(EVOLVING_COOLDOWN_DAYS);
    Ok(engine
        .store
        .lock()
        .evolving_judged_between(&engine.room_id, persona, from, to)?
        .is_some())
}

// v2 final fix wave (C1)
/// Records that `nomination` was not judged because today's one
/// retirement was taken. Idempotent across a resumed tick; a nominee
/// already judged today (before the retirement) is left as judged.
fn defer(engine: &mut Engine, nomination: &supervisor::Nomination) -> Result<(), EngineError> {
    let persona = nomination.persona_id();
    let day = engine.day;
    let (judged, deferred) = {
        let store = engine.store.lock();
        (
            store
                .supervisor_outcome(&engine.room_id, persona, day)?
                .is_some(),
            store.stagnation_deferred_on(&engine.room_id, persona, day)?,
        )
    };
    if judged || deferred {
        return Ok(());
    }
    engine.append(
        engine
            .event_now(
                Actor::system(EVOLUTION_ACTOR),
                EventKind::StagnationDeferred(StagnationDeferred {
                    persona_id: persona.clone(),
                    reason: DEFER_REASON.into(),
                }),
            )
            .caused_by(nomination.event_id().clone()),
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
        // v3 Task 8 (R10): no vitality row while away as an envoy.
        if crate::envoys::is_away(engine, id)? {
            continue;
        }
        let v = vitality::compute(&engine.store.lock(), &engine.room_id, id, day, &ids)?;
        vitality::record(engine, id, &v)?;
    }

    // 1b. v3 Task 5: a resident broke three days running leaves with
    // nothing (at most one a day, never below the floor); step 4b refills.
    // The stagnation pass below sees only who still lives.
    wealth::broke_retirement(engine)?;
    wealth::settle_inheritance(engine)?;
    let ids: Vec<_> = if engine.society.wealth {
        let living = engine.store.lock().living_personas(&room)?;
        ids.into_iter()
            .filter(|id| living.iter().any(|p| &p.persona_id == id))
            .collect()
    } else {
        ids
    };

    // 2. v2 Task 4 (design v2 §5.4; D45, D50): stagnation nominates, the
    // supervisor judges, and only both together retire, the same tick.
    // v2 final fix wave (V-R14, Mustafa 2026-11-06): every nominee is
    // still recorded, but at most one is retired a day (C1), and a persona
    // judged `evolving` is not nominated for three days (I2).
    let rule: StagnationRule = rules::get(&engine.store.lock(), &room, "stagnation")?;
    let mut nominees: Vec<(u32, supervisor::Nomination)> = vec![];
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
        let stagnant = rows.iter().all(|r| under(&rule, r));
        if !(consecutive && stagnant) || on_cooldown(engine, id)? {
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
            // fix/judge-sees-turns: filled in by `supervisor::nominate`.
            turns: None,
        };
        let streak = streak(engine, id, &rule)?;
        nominees.push((streak, supervisor::nominate(engine, id, signal, last)?));
    }
    // C1: judged longest streak first; a stable sort keeps seating order
    // (`living_personas`, oldest seat first) between equal streaks.
    nominees.sort_by_key(|n| std::cmp::Reverse(n.0));
    // From the log, so a resumed tick keeps the cap.
    let mut retired_today = engine.store.lock().stagnation_retired_on(&room, day)?;
    for (_, nomination) in &nominees {
        if retired_today {
            defer(engine, nomination)?;
            continue;
        }
        if let Verdict::Stagnant(verdict) = supervisor::judge(engine, nomination).await? {
            retire(engine, nomination.persona_id(), &verdict)?;
            retired_today = true;
        }
    }

    // v3 Task 5: a stagnation retiree's coins go to its children.
    wealth::settle_inheritance(engine)?;

    // 3. (v2.1 Task 7, A12: the chair is retired; no hand-off.)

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
