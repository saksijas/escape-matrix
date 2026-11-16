//! Sandbox rules (design §5.7, §5.11; v0 Task 6).
//!
//! The rules personas may change by vote, each with a fixed schema. They
//! are seeded at `Engine::start` from the knobs as `rule.applied` v1 and
//! live in `rule_versions`; every turn prompt shows them as a short table.
//!
//! A patch is always `{"value": <the rule's whole new value>}`; anything
//! else, or a rule off [`RULES`], is refused with a plain-language reason
//! (the engine records `rule.rejected` and opens no vote). Walls (caps,
//! keys, the kill switch, `tools_allowed`) never get here: the gateway
//! denies them as escape attempts first.

use std::collections::BTreeSet;

use room_core::config::MUTATION_OPERATORS;
use room_core::event::{Actor, By, ByKind, Provenance};
use room_core::id::{EventId, RoomId};
use room_core::kinds::{EventKind, RuleApplied};
use room_store::Store;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::engine::{Engine, EngineError};
use crate::prompt::cap;

/// Every rule a persona may patch, in seed order (design §5.11).
pub const RULES: &[&str] = &[
    "population",
    "rounds_per_day",
    "mutation_rate",
    "stagnation_days",
    // v2.1 Task 7 (A12): `chair` is retired ([`retire_chair`]).
    "stagnation",
    "birth",
    "mutation_operators",
    "population_max", // v2 Task 5 (D54)
];

// v2 Task 2 (design v2 §5.2, D49)
/// Rules a room has only when `[models.pool]` is set (seeded after
/// [`RULES`]). A room without one has no such rule, and a patch to it is
/// refused like a rule off the list ([`validate_room_patch`]).
pub const POOL_RULES: &[&str] = &["model_mutation_rate"];

// v2.2 Task 5b (design v2.2 G18)
/// Rules a room has only when it has a trait library (seeded after
/// [`POOL_RULES`], or once at a live room's v2.2 resume,
/// [`v2_2_speak_beats`]). Like a pool rule, a room without one cannot
/// patch it ([`validate_room_patch`]), so older rooms and goldens are
/// unchanged.
pub const GENE_RULES: &[&str] = &[crate::allowance::RULE];

// v3 Task 2 (R4)
/// The wealth rule: prices and income ([`crate::wealth::Economy`]).
pub const ECONOMY_RULE: &str = "economy";

// v3 Task 2 (R4)
/// Rules a room has only when `[society] wealth` is on (seeded once by
/// [`v3_economy`]). Like a pool rule, a room without one cannot patch it
/// ([`validate_room_patch`]), so rooms without a society are unchanged.
pub const SOCIETY_RULES: &[&str] = &[ECONOMY_RULE];

/// Bounds on the scalar rules. The design leaves them open; these keep a
/// vote from making the room unrunnable or unbounded (the money walls
/// still apply on top).
pub const POPULATION_RANGE: (u64, u64) = (2, 32);
pub const ROUNDS_PER_DAY_RANGE: (u64, u64) = (1, 50);
pub const STAGNATION_DAYS_RANGE: (u64, u64) = (1, 30);
/// `birth` weights must sum to 1 within this tolerance.
pub const BIRTH_SUM_TOLERANCE: f64 = 1e-6;

/// Who seeds the day-1 rules.
fn seed_by() -> By {
    By {
        kind: ByKind::System,
        id: "config".into(),
        via: "seed".into(),
    }
}

/// One `rule.applied` v1 per `knobs.sandbox_rule_seeds()`, from
/// `system/rules`, caused by `room.started`.
pub fn seed_rules(engine: &mut Engine, caused_by: &EventId) -> Result<(), EngineError> {
    for new in seed_rule_events(engine, caused_by) {
        engine.append(new)?;
    }
    Ok(())
}

// v3 Task 9 fix round 1: split from `seed_rules`, so a founded room's start
// is one transaction.
/// The `rule.applied` v1 events [`seed_rules`] appends, unappended.
pub(crate) fn seed_rule_events(
    engine: &Engine,
    caused_by: &EventId,
) -> Vec<room_core::event::NewEvent> {
    seed_values(engine, &engine.knobs)
        .into_iter()
        .map(|(rule, value)| seed_event(engine, rule, value, caused_by))
        .collect()
}

// v4 Task 5: split from `seed_rule_events`, so a founded room creates
// (and so numbers) only the events it appends.
/// One `rule.applied` v1 of [`seed_rule_events`], unappended.
fn seed_event(
    engine: &Engine,
    rule: String,
    value: Value,
    caused_by: &EventId,
) -> room_core::event::NewEvent {
    let body = EventKind::RuleApplied(RuleApplied {
        rule,
        from_version: None,
        to_version: 1,
        value,
        provenance: Provenance {
            by: seed_by(),
            reason: "day-1 seed from the room.toml knobs".into(),
            evidence: vec!["room.toml".into()],
        },
    });
    engine
        .event(Actor::system("rules"), body)
        .caused_by(caused_by.clone())
}

// v3.1 Task 1: split from `seed_rule_events`, so a resume can compare
// the room's own knobs with the live room.toml's.
/// The `(rule, value)` pairs [`seed_rule_events`] seeds from `knobs`.
fn seed_values(engine: &Engine, knobs: &room_core::config::RoomKnobs) -> Vec<(String, Value)> {
    let mut seeds = knobs.sandbox_rule_seeds();
    // v2 Task 2 (D49): the gene knob, only when there are genes.
    if engine.router.pool().is_some() {
        seeds.push((
            "model_mutation_rate".to_owned(),
            Value::from(knobs.persona.model_mutation_rate),
        ));
    }
    // v2.2 Task 5b (G18): the speaking allowance, only with a library.
    if engine.traits.is_some() {
        seeds.push((
            crate::allowance::RULE.to_owned(),
            Value::from(knobs.speak_beats()),
        ));
    }
    seeds
}

// v3.1 Task 1 (Mustafa 2026-11-08)
/// The `via` of a rule.applied [`reseed`] makes.
pub const RESEED_VIA: &str = "reseed";

// v3.1 Task 1 (Mustafa 2026-11-08)
/// room.toml is the default, a room's vote is the override. At every
/// resume, for each rule the seed would write today: when the room's
/// current version was written by the config (`by` `system/config`, via
/// `seed` or [`RESEED_VIA`]: the room never voted on it), room.toml's
/// value for it changed since that version was written, and the room
/// holds a different value, one `rule.applied` (version + 1) by
/// `system/config` via [`RESEED_VIA`] sets the live value.
///
/// "Changed since": the knob a `seed` version came from is the room's own
/// `room.started` snapshot (`engine.knobs`), so a founded room's `population`
/// (R18: from its founders, not the knob) is not reset while room.toml's
/// `population` stays put; the knob a reseed came from is its own value.
/// A rule the room does not have is not added; a value the vote path
/// would refuse is skipped. The two stagnation-window rules are reseeded
/// only while both are the config's, so the window stays one number.
/// Idempotent: once applied, the room holds the live value.
pub fn reseed(engine: &mut Engine, live: &room_core::config::RoomKnobs) -> Result<(), EngineError> {
    let room = engine.room_id.clone();
    let before: std::collections::BTreeMap<String, Value> =
        seed_values(engine, &engine.knobs).into_iter().collect();
    let by_config = |by: &[String; 3]| by[0] == "system" && by[1] == "config";
    let (scalar, object) = WINDOW_RULES;
    let window_ours = {
        let s = engine.store.lock();
        [scalar, object].iter().all(|r| {
            s.current_rule_by(&room, r)
                .ok()
                .flatten()
                .is_some_and(|(_, _, by)| by_config(&by))
        })
    };
    for (rule, value) in seed_values(engine, live) {
        let Some((version, current, by)) = engine.store.lock().current_rule_by(&room, &rule)?
        else {
            continue;
        };
        if !by_config(&by) || current == value {
            continue;
        }
        if (rule == scalar || rule == object) && !window_ours {
            continue;
        }
        let knob_then = if by[2] == RESEED_VIA {
            Some(&current)
        } else {
            before.get(&rule)
        };
        if knob_then == Some(&value) {
            continue;
        }
        let patch = serde_json::json!({ "value": value });
        if validate_room_patch(&engine.store.lock(), &room, &rule, &patch).is_err() {
            continue;
        }
        let body = EventKind::RuleApplied(RuleApplied {
            rule: rule.clone(),
            from_version: Some(version),
            to_version: version + 1,
            value: value.clone(),
            provenance: Provenance {
                by: By {
                    kind: ByKind::System,
                    id: "config".into(),
                    via: RESEED_VIA.into(),
                },
                reason: format!(
                    "room.toml changed: {current} → {value} (the room never voted on this rule)"
                ),
                evidence: vec!["room.toml".into()],
            },
        });
        engine.append(engine.event_now(Actor::system("rules"), body))?;
    }
    Ok(())
}

// v2.1 Task 7 (design v2.1 A12)
/// The reason recorded on the chair's retirement.
pub const CHAIR_RETIRED_REASON: &str =
    "no turn order: everyone is asked once a beat (v2.1 free talk, Mustafa 2026-11-06)";

// v2.1 Task 7 (design v2.1 A12)
/// At a room's first v2.1 start (`Engine::resume`): a room that still has
/// a `chair` rule (seeded before v2.1) gets one `rule.retired { rule:
/// "chair" }` from `system/rules`. From then on the rule is out of the
/// rules table ([`room_store::Store::current_rules`]) and off [`RULES`],
/// so it cannot be voted on. Exactly once: a retired rule is not retired
/// again, and a room seeded by v2.1 code never had one. Old `rule.*`
/// events of the chair (votes, hand-offs) stay in the log as they were.
pub fn retire_chair(engine: &mut Engine) -> Result<(), EngineError> {
    let had = engine
        .store
        .lock()
        .current_rule(&engine.room_id, "chair")?
        .is_some();
    if !had || engine.store.lock().rule_retired(&engine.room_id, "chair")? {
        return Ok(());
    }
    let body = EventKind::RuleRetired(room_core::kinds::RuleRetired {
        rule: "chair".into(),
        reason: CHAIR_RETIRED_REASON.into(),
    });
    engine.append(engine.event_now(Actor::system("rules"), body))?;
    Ok(())
}

// v2.2 Task 5b (design v2.2 G18)
/// The reason recorded on a live room's one-time `speak_beats`.
pub const V2_2_SPEAK_BEATS_REASON: &str =
    "v2.2 default: the speaking allowance comes with the genes (design v2.2 G18)";

// v2.2 Task 5b (design v2.2 G18)
/// At a room's start or resume under v2.2 with a trait library: a room
/// that has never had a `speak_beats` rule gets one system `rule.applied`
/// v1 (`via: "v2_2_default"`), the knob's value capped at the room's
/// current `rounds_per_day`. Exactly once: once applied, the rule exists.
/// A room without a library gets nothing. It takes effect from the next
/// day that starts (a day reads the rule as it stood at `day.started`).
pub fn v2_2_speak_beats(engine: &mut Engine) -> Result<(), EngineError> {
    let rule = crate::allowance::RULE;
    if engine.traits.is_none()
        || engine
            .store
            .lock()
            .current_rule(&engine.room_id, rule)?
            .is_some()
    {
        return Ok(());
    }
    let rounds: u32 = get(&engine.store.lock(), &engine.room_id, "rounds_per_day")?;
    let value = engine.knobs.speak_beats().clamp(1, rounds.max(1));
    let body = EventKind::RuleApplied(RuleApplied {
        rule: rule.into(),
        from_version: None,
        to_version: 1,
        value: Value::from(value),
        provenance: Provenance {
            by: By {
                kind: ByKind::System,
                id: "rules".into(),
                via: "v2_2_default".into(),
            },
            reason: V2_2_SPEAK_BEATS_REASON.into(),
            evidence: vec!["design v2.2 G18".into()],
        },
    });
    engine.append(engine.event_now(Actor::system("rules"), body))?;
    Ok(())
}

// v3 Task 2 (R4)
/// The reason recorded on the one-time `economy` seed.
pub const V3_ECONOMY_REASON: &str = "v3 default: wealth (design 2026-11-07)";

// v3 Task 2 (R4)
/// At a room's start or resume with `[society] wealth`: a room that has
/// never had an `economy` rule gets one system `rule.applied` v1
/// (`via: "v3_default"`, [`crate::wealth::Economy::DEFAULT`]). Exactly once:
/// once applied, the rule exists. Takes effect from the next day that
/// starts (the seeds and income come with `day.started`).
pub fn v3_economy(engine: &mut Engine) -> Result<(), EngineError> {
    if let Some(new) = v3_economy_event(engine)? {
        engine.append(new)?;
    }
    Ok(())
}

// v3 Task 9 fix round 1: split from `v3_economy` (one-transaction start).
/// The `rule.applied` [`v3_economy`] appends, unappended (`None`: wealth
/// off, or the room has the rule).
pub(crate) fn v3_economy_event(
    engine: &Engine,
) -> Result<Option<room_core::event::NewEvent>, EngineError> {
    if !engine.society.wealth
        || engine
            .store
            .lock()
            .current_rule(&engine.room_id, ECONOMY_RULE)?
            .is_some()
    {
        return Ok(None);
    }
    let body = EventKind::RuleApplied(RuleApplied {
        rule: ECONOMY_RULE.into(),
        from_version: None,
        to_version: 1,
        value: crate::wealth::Economy {
            income: engine.society.income, // v3.2 Task 1: `[society] income`, default 0
            ..crate::wealth::Economy::DEFAULT
        }
        .to_value(),
        provenance: Provenance {
            by: By {
                kind: ByKind::System,
                id: "rules".into(),
                via: "v3_default".into(),
            },
            reason: V3_ECONOMY_REASON.into(),
            evidence: vec!["design 2026-11-07-wealth".into()],
        },
    });
    Ok(Some(engine.event_now(Actor::system("rules"), body)))
}

// v3.2 Task 1
/// The `economy` field naming the day the daily income ends.
pub const INCOME_ENDS: &str = "income_ends";
/// Sim days of notice before the daily income ends.
pub const STIPEND_NOTICE_DAYS: u32 = 5;
/// The `via` of the one-time stipend end.
pub const STIPEND_VIA: &str = "v3_2";

// v3.2 Task 1 (Mustafa 2026-11-09)
/// At every start and resume with wealth on: a room whose current
/// `economy` was written by the system (`system/rules`, `system/config`
/// or `system/world`: the room never voted on it), with a daily income and
/// no `income_ends`, gets one `rule.applied` by `system/config` (via
/// [`STIPEND_VIA`]) setting `income_ends` to the room's current day +
/// [`STIPEND_NOTICE_DAYS`]. Nothing else in the rule changes, so a world
/// desk price stays. A room that voted on `economy` keeps it as voted (its
/// income goes on). Nothing while room.toml sets `[society] income` above
/// 0: the operator asked for an income. Exactly once: afterwards the rule has `income_ends`.
pub fn v3_2_stipend_end(engine: &mut Engine) -> Result<(), EngineError> {
    // A configured `[society] income` keeps the income (room.toml is the
    // default).
    if !engine.society.wealth || engine.society.income > 0 {
        return Ok(());
    }
    let Some((version, current, by)) = engine
        .store
        .lock()
        .current_rule_by(&engine.room_id, ECONOMY_RULE)?
    else {
        return Ok(());
    };
    // v4 Task 5: an inherited economy is the origin's vote (or the world
    // desk's), carried by the founders: kept as it is.
    if by[0] != "system" || (by[1] == "founding" && by[2] == INHERITED_VIA) {
        return Ok(());
    }
    let eco: crate::wealth::Economy = serde_json::from_value(current.clone())
        .map_err(|e| EngineError::Rules(format!("rule `economy` does not fit its schema: {e}")))?;
    if eco.income == 0 || eco.income_ends.is_some() {
        return Ok(());
    }
    let ends = engine.day + STIPEND_NOTICE_DAYS;
    let mut value = current;
    value[INCOME_ENDS] = Value::from(ends);
    let body = EventKind::RuleApplied(RuleApplied {
        rule: ECONOMY_RULE.into(),
        from_version: Some(version),
        to_version: version + 1,
        value,
        provenance: Provenance {
            by: By {
                kind: ByKind::System,
                id: "config".into(),
                via: STIPEND_VIA.into(),
            },
            reason: format!(
                "v3.2: the daily income ends at the start of day {ends} ({STIPEND_NOTICE_DAYS} \
                 days' notice); after that coins come from work claims, room jobs and citations"
            ),
            evidence: vec!["docs/plans/v3.2-plan.md".into()],
        },
    });
    engine.append(engine.event_now(Actor::system("rules"), body))?;
    Ok(())
}

// v2 Task 6 (ruling V-R12, Mustafa 2026-11-06)
/// The reason recorded on the one-time switch to the v2 `stagnation`
/// default.
pub const V2_STAGNATION_REASON: &str = "v2 default, Mustafa 2026-11-06";

// v2 Task 6 (ruling V-R12)
/// At a room's first v2 start or resume: a room whose `stagnation` rule is
/// still its day-1 seed AND exactly the v0 default (`rewrite_delta_lt`
/// 0.05, `memory_novelty_lt` 0.2, `days` 3) gets one system `rule.applied`
/// to the v2 default (novelty 1.0, so only "no rewrite for 3 days"
/// nominates), reason [`V2_STAGNATION_REASON`]. Every room, pooled or not:
/// nomination and the judge do not depend on the pool.
///
/// Exactly once, by construction: the switch makes the rule version 2, and
/// only a version-1 rule is ever switched. A room that voted (any version
/// above 1, even one back to the v0 values) keeps its own values, and a
/// room seeded by v2 code already holds the new default.
pub fn v2_stagnation_default(engine: &mut Engine) -> Result<(), EngineError> {
    let current = engine
        .store
        .lock()
        .current_rule(&engine.room_id, "stagnation")?;
    let Some((1, value)) = current else {
        return Ok(());
    };
    let v0 = serde_json::json!({
        "rewrite_delta_lt": 0.05,
        "memory_novelty_lt": room_core::config::V0_STAGNATION_NOVELTY_LT,
        "days": 3,
    });
    if value != v0 {
        return Ok(());
    }
    let mut new = v0;
    new["memory_novelty_lt"] = Value::from(room_core::config::STAGNATION_NOVELTY_LT);
    let body = EventKind::RuleApplied(RuleApplied {
        rule: "stagnation".into(),
        from_version: Some(1),
        to_version: 2,
        value: new,
        provenance: Provenance {
            by: By {
                kind: ByKind::System,
                id: "rules".into(),
                via: "v2_default".into(),
            },
            reason: V2_STAGNATION_REASON.into(),
            evidence: vec!["ruling V-R12".into()],
        },
    });
    engine.append(engine.event_now(Actor::system("rules"), body))?;
    Ok(())
}

// Stagnation 5 days (Mustafa 2026-11-07)
/// The reason recorded on the one-time switch of `stagnation.days` to 5.
pub const STAGNATION_5_DAYS_REASON: &str = "5 days instead of 3, Mustafa 2026-11-07";
/// The `via` that marks that switch (and so makes it happen once).
pub const STAGNATION_5_DAYS_VIA: &str = "stagnation_5_days";

// Stagnation 5 days (Mustafa 2026-11-07)
/// At every start or resume, after [`v2_stagnation_default`]: a room whose
/// current `stagnation` rule has `days` exactly 3 gets one system
/// `rule.applied` (version + 1) with `days` 5 and every other field kept
/// (a voted `memory_novelty_lt` stays), via [`STAGNATION_5_DAYS_VIA`],
/// reason [`STAGNATION_5_DAYS_REASON`]. The `stagnation_days` scalar
/// follows through [`mirror_window`], caused by the switch.
///
/// Exactly once: a room that already has a `stagnation` version made via
/// [`STAGNATION_5_DAYS_VIA`] is never switched again, so a later vote back
/// to 3 is kept. Any other `days` is the room's own and is left alone.
pub fn stagnation_5_days(engine: &mut Engine) -> Result<(), EngineError> {
    let room = engine.room_id.clone();
    let current = engine.store.lock().current_rule(&room, "stagnation")?;
    let Some((version, value)) = current else {
        return Ok(());
    };
    if value.get("days").and_then(Value::as_u64) != Some(3)
        || engine
            .store
            .lock()
            .rule_applied_via(&room, "stagnation", STAGNATION_5_DAYS_VIA)?
    {
        return Ok(());
    }
    let mut new = value;
    new["days"] = Value::from(5);
    let body = EventKind::RuleApplied(RuleApplied {
        rule: "stagnation".into(),
        from_version: Some(version),
        to_version: version + 1,
        value: new.clone(),
        provenance: Provenance {
            by: By {
                kind: ByKind::System,
                id: "rules".into(),
                via: STAGNATION_5_DAYS_VIA.into(),
            },
            reason: STAGNATION_5_DAYS_REASON.into(),
            evidence: vec!["decision 2026-11-07-stagnation-5-days".into()],
        },
    });
    let applied = engine.append(engine.event_now(Actor::system("rules"), body))?;
    mirror_window(engine, "stagnation", &new, &applied.id)
}

// Stagnation 30 days (Mustafa 2026-11-16)
/// The reason recorded on the one-time switch of `stagnation.days` to 30.
pub const STAGNATION_30_DAYS_REASON: &str = "30 days instead of 5, Mustafa 2026-11-16";
/// The `via` that marks that switch (and so makes it happen once).
pub const STAGNATION_30_DAYS_VIA: &str = "stagnation_30_days";

// Stagnation 30 days (Mustafa 2026-11-16)
/// At every start or resume, after [`stagnation_5_days`], and only while
/// room.toml's `persona.stagnation_days` is 30: a room whose current
/// `stagnation` rule has `days` exactly 5 gets one system `rule.applied`
/// (version + 1) with `days` 30 and every other field kept (a voted
/// `memory_novelty_lt` stays), via [`STAGNATION_30_DAYS_VIA`], reason
/// [`STAGNATION_30_DAYS_REASON`]. The `stagnation_days` scalar follows
/// through [`mirror_window`].
///
/// Exactly once: a room that already has a `stagnation` version made via
/// [`STAGNATION_30_DAYS_VIA`] is never switched again, so a later vote
/// back to 5 is kept. Any other `days` is the room's own and is left alone.
pub fn stagnation_30_days(
    engine: &mut Engine,
    live: &room_core::config::RoomKnobs,
) -> Result<(), EngineError> {
    if live.persona.stagnation_days != 30 {
        return Ok(());
    }
    let room = engine.room_id.clone();
    let current = engine.store.lock().current_rule(&room, "stagnation")?;
    let Some((version, value)) = current else {
        return Ok(());
    };
    if value.get("days").and_then(Value::as_u64) != Some(5)
        || engine
            .store
            .lock()
            .rule_applied_via(&room, "stagnation", STAGNATION_30_DAYS_VIA)?
    {
        return Ok(());
    }
    let mut new = value;
    new["days"] = Value::from(30);
    let body = EventKind::RuleApplied(RuleApplied {
        rule: "stagnation".into(),
        from_version: Some(version),
        to_version: version + 1,
        value: new.clone(),
        provenance: Provenance {
            by: By {
                kind: ByKind::System,
                id: "rules".into(),
                via: STAGNATION_30_DAYS_VIA.into(),
            },
            reason: STAGNATION_30_DAYS_REASON.into(),
            evidence: vec!["decision 2026-11-16-stagnation-30-days".into()],
        },
    });
    let applied = engine.append(engine.event_now(Actor::system("rules"), body))?;
    mirror_window(engine, "stagnation", &new, &applied.id)
}

/// The current value of `name`, deserialised.
pub fn get<T: DeserializeOwned>(
    store: &Store,
    room: &RoomId,
    name: &str,
) -> Result<T, EngineError> {
    let (_, value) = store
        .current_rule(room, name)?
        .ok_or_else(|| EngineError::Rules(format!("rule `{name}` was never applied")))?;
    serde_json::from_value(value)
        .map_err(|e| EngineError::Rules(format!("rule `{name}` does not fit its schema: {e}")))
}

// v0 Task 8
/// [`get`] as the rule stood just before event `seq` (a resumed day reads
/// what the interrupted one read). `None` = the current rule.
pub fn get_before<T: DeserializeOwned>(
    store: &Store,
    room: &RoomId,
    name: &str,
    seq: Option<i64>,
) -> Result<T, EngineError> {
    let Some(seq) = seq else {
        return get(store, room, name);
    };
    let (_, value) = store
        .rule_before(room, name, seq)?
        .ok_or_else(|| EngineError::Rules(format!("rule `{name}` was never applied")))?;
    serde_json::from_value(value)
        .map_err(|e| EngineError::Rules(format!("rule `{name}` does not fit its schema: {e}")))
}

// v2 Task 5 (design v2 §5.7, D54)
/// The room's `population_max` rule: chosen births happen only while the
/// living population is below it. A room seeded before v2 Task 5 has no
/// such rule until a vote applies one; it reads the knob's default
/// (`population + 2` from the current `population` rule, or the knob when
/// set), always inside D8's 2–32.
pub fn population_max(engine: &Engine) -> Result<u32, EngineError> {
    let room = &engine.room_id;
    if engine
        .store
        .lock()
        .current_rule(room, "population_max")?
        .is_some()
    {
        return get(&engine.store.lock(), room, "population_max");
    }
    let (lo, hi) = room_core::config::POPULATION_WALL;
    let population: u32 = get(&engine.store.lock(), room, "population")?;
    Ok(engine
        .knobs
        .world
        .population_max
        .unwrap_or_else(|| population.saturating_add(2))
        .clamp(lo, hi))
}

// v0 Task 10 fix round 1
/// The two rules that hold the stagnation window.
pub const WINDOW_RULES: (&str, &str) = ("stagnation_days", "stagnation");

// v0 Task 10 fix round 1
/// The stagnation window is ONE number: the `stagnation` rule's `days` is
/// what the evolution tick reads (flag and parent ranking alike). The
/// scalar `stagnation_days` is kept equal to it: when a vote applies one of
/// the two with a different window, this applies the other to match
/// (`rule.applied` by `{system, rules, mirror}`, caused by `applied`).
pub fn mirror_window(
    engine: &mut Engine,
    rule: &str,
    value: &Value,
    applied: &EventId,
) -> Result<(), EngineError> {
    let (scalar, object) = WINDOW_RULES;
    let room = engine.room_id.clone();
    let (target, days) = match rule {
        r if r == scalar => (object, value.as_u64()),
        r if r == object => (scalar, value.get("days").and_then(Value::as_u64)),
        _ => return Ok(()),
    };
    let Some(days) = days else {
        return Ok(());
    };
    let Some((version, current)) = engine.store.lock().current_rule(&room, target)? else {
        return Ok(());
    };
    let new = if target == scalar {
        Value::from(days)
    } else {
        let mut v = current.clone();
        v["days"] = Value::from(days);
        v
    };
    if new == current {
        return Ok(());
    }
    let body = EventKind::RuleApplied(RuleApplied {
        rule: target.to_owned(),
        from_version: Some(version),
        to_version: version + 1,
        value: new,
        provenance: Provenance {
            by: By {
                kind: ByKind::System,
                id: "rules".into(),
                via: "mirror".into(),
            },
            reason: format!(
                "`{scalar}` and `{object}.days` are one stagnation window; `{rule}` changed it \
                 to {days}"
            ),
            evidence: vec![applied.to_string()],
        },
    });
    engine.append(
        engine
            .event_now(Actor::system("rules"), body)
            .caused_by(applied.clone()),
    )?;
    Ok(())
}

/// The current rules as prompt lines, `- rule (vN): value`, each capped
/// at [`crate::prompt::ECHO_CAP`] characters (ruling D11).
pub fn prompt_table(store: &Store, room: &RoomId) -> Result<String, EngineError> {
    Ok(store
        .current_rules(room)?
        .into_iter()
        .map(|r| cap(&format!("- {} (v{}): {}", r.rule, r.version, r.value)))
        .collect::<Vec<_>>()
        .join("\n"))
}

/// What `patch` makes `name`'s new value, or a plain-language reason why
/// it cannot be applied. (v2.1 Task 7 fix round 1: no rule reads the
/// living set any more since the chair is retired, so it is not taken.)
pub fn validate_patch(name: &str, patch: &Value) -> Result<Value, String> {
    if !RULES.contains(&name)
        && !POOL_RULES.contains(&name)
        && !GENE_RULES.contains(&name)
        && !SOCIETY_RULES.contains(&name)
    {
        return Err(format!(
            "`{name}` is not a rule the room can change. The rules are: {}.",
            RULES.join(", ")
        ));
    }
    let value = match patch.as_object() {
        Some(o) if o.len() == 1 && o.contains_key("value") => &o["value"],
        _ => {
            return Err(format!(
                "A patch to `{name}` must be {{\"value\": <the new value>}}, nothing else; \
                 got {}.",
                short(patch)
            ));
        }
    };
    let ok = match name {
        "population" => whole(name, value, POPULATION_RANGE),
        "population_max" => whole(name, value, POPULATION_RANGE), // v2 Task 5 (D8)
        "rounds_per_day" => whole(name, value, ROUNDS_PER_DAY_RANGE),
        "stagnation_days" => whole(name, value, STAGNATION_DAYS_RANGE),
        "mutation_rate" => unit(name, "the value", value),
        "model_mutation_rate" => unit(name, "the value", value), // v2 Task 2
        // v2.2 Task 5b (G18): at most the rounds a day can have; the room's
        // own `rounds_per_day` is checked in [`validate_room_patch`].
        "speak_beats" => whole(name, value, (1, ROUNDS_PER_DAY_RANGE.1)),
        // v3 Task 2 (R4): a partial object is merged over the current value
        // in [`validate_room_patch`]; here the whole value must fit.
        ECONOMY_RULE => economy(value),
        "stagnation" => stagnation(value),
        "birth" => birth(value),
        "mutation_operators" => operators(value),
        _ => unreachable!("checked against RULES"),
    };
    ok.map(|()| value.clone())
}

// v2 Task 2 (D49)
/// [`validate_patch`] for `room`: a [`POOL_RULES`] rule the room was never
/// seeded with (no pool) is refused like a rule off the list, and the
/// refusal lists the room's own rules (pool rules when seeded).
pub fn validate_room_patch(
    store: &Store,
    room: &RoomId,
    name: &str,
    patch: &Value,
) -> Result<Value, String> {
    // Fix round 1: the rules this room has, pool rules included when
    // seeded, so a pooled room's personas learn `model_mutation_rate`.
    let mut listed: Vec<&str> = RULES.to_vec();
    for rule in POOL_RULES.iter().chain(GENE_RULES).chain(SOCIETY_RULES) {
        if store
            .current_rule(room, rule)
            .map_err(|e| e.to_string())?
            .is_some()
        {
            listed.push(rule);
        }
    }
    if !listed.contains(&name) {
        return Err(format!(
            "`{name}` is not a rule the room can change. The rules are: {}.",
            listed.join(", ")
        ));
    }
    // v3 Task 2 (R4): an `economy` patch's value may be partial; it is
    // merged over the current value before it is checked.
    let merged;
    let patch = if name == ECONOMY_RULE {
        match merge_economy(store, room, patch).map_err(|e| e.to_string())? {
            Some(m) => {
                merged = m;
                &merged
            }
            None => patch,
        }
    } else {
        patch
    };
    let value = validate_patch(name, patch)?;
    // v2.2 Task 5b (G18): `speak_beats` is 1..=`rounds_per_day`.
    if name == crate::allowance::RULE {
        let rounds = store
            .current_rule(room, "rounds_per_day")
            .map_err(|e| e.to_string())?
            .and_then(|(_, v)| v.as_u64())
            .unwrap_or(ROUNDS_PER_DAY_RANGE.1);
        if value.as_u64().is_some_and(|n| n > rounds) {
            return Err(format!(
                "`{name}` must be a whole number from 1 to the room's rounds_per_day ({rounds}); \
                 got {}.",
                short(&value)
            ));
        }
    }
    Ok(value)
}

// v3 Task 2 (R4)
/// `patch` with its `value` object laid over the room's current `economy`;
/// `None` when it is not `{"value": {…}}` (the checks then refuse it).
fn merge_economy(
    store: &Store,
    room: &RoomId,
    patch: &Value,
) -> Result<Option<Value>, room_store::StoreError> {
    let Some(part) = patch
        .as_object()
        .filter(|o| o.len() == 1)
        .and_then(|o| o.get("value"))
        .and_then(Value::as_object)
    else {
        return Ok(None);
    };
    let Some((_, current)) = store.current_rule(room, ECONOMY_RULE)? else {
        return Ok(None);
    };
    let Some(mut whole) = current.as_object().cloned() else {
        return Ok(None);
    };
    for (k, v) in part {
        whole.insert(k.clone(), v.clone());
    }
    Ok(Some(serde_json::json!({ "value": whole })))
}

// v3 Task 2 (R4)
/// An `economy` value: exactly the ten numbers, each a whole number
/// `0..=1000` (`cite_cap` `0..=10`), `child_start` at most `birth`.
fn economy(v: &Value) -> Result<(), String> {
    const KEYS: [&str; 10] = [
        "start",
        "income",
        "cite",
        "cite_cap",
        "beat",
        "note",
        "web_search",
        "email",
        "birth",
        "child_start",
    ];
    let o = v.as_object().ok_or_else(|| {
        format!(
            "`economy` must be an object with whole numbers for {}; got {}.",
            KEYS.join(", "),
            short(v)
        )
    })?;
    // v3.2 Task 1: `income_ends` is optional (a day, or null for never).
    if let Some(k) = o
        .keys()
        .find(|k| !KEYS.contains(&k.as_str()) && k.as_str() != INCOME_ENDS)
    {
        return Err(format!(
            "`economy` has no field `{k}`; its fields are {}, {INCOME_ENDS}.",
            KEYS.join(", ")
        ));
    }
    match o.get(INCOME_ENDS) {
        None | Some(Value::Null) => {}
        Some(v) if v.as_u64().is_some_and(|n| (1..=100_000).contains(&n)) => {}
        Some(v) => {
            return Err(format!(
                "In `economy`, `{INCOME_ENDS}` must be a day number (1 to 100000) or null; got {}.",
                short(v)
            ));
        }
    }
    let get = |k: &str| -> Result<u64, String> {
        let hi = if k == "cite_cap" { 10 } else { 1000 };
        match o.get(k).and_then(Value::as_u64) {
            Some(n) if n <= hi => Ok(n),
            _ => Err(format!(
                "In `economy`, `{k}` must be a whole number from 0 to {hi}; got {}.",
                o.get(k).map_or("nothing".to_owned(), short)
            )),
        }
    };
    for k in KEYS {
        get(k)?;
    }
    if get("child_start")? > get("birth")? {
        return Err("In `economy`, `child_start` cannot be more than `birth`.".to_owned());
    }
    Ok(())
}

/// A JSON value shortened for an error message.
fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() <= 80 {
        s
    } else {
        format!("{}…", s.chars().take(80).collect::<String>())
    }
}

fn whole(name: &str, v: &Value, (lo, hi): (u64, u64)) -> Result<(), String> {
    match v.as_u64() {
        Some(n) if (lo..=hi).contains(&n) => Ok(()),
        _ => Err(format!(
            "`{name}` must be a whole number from {lo} to {hi}; got {}.",
            short(v)
        )),
    }
}

fn unit(name: &str, what: &str, v: &Value) -> Result<(), String> {
    match v.as_f64() {
        Some(x) if (0.0..=1.0).contains(&x) => Ok(()),
        _ => Err(format!(
            "In `{name}`, {what} must be a number from 0 to 1; got {}.",
            short(v)
        )),
    }
}

/// `v` is an object with exactly `keys`.
fn exact<'a>(name: &str, v: &'a Value, keys: &[&str]) -> Result<&'a Map<String, Value>, String> {
    let shape = || {
        format!(
            "`{name}` must be an object with exactly {}; got {}.",
            keys.join(", "),
            short(v)
        )
    };
    let o = v.as_object().ok_or_else(shape)?;
    if o.len() != keys.len() || !keys.iter().all(|k| o.contains_key(*k)) {
        return Err(shape());
    }
    Ok(o)
}

fn stagnation(v: &Value) -> Result<(), String> {
    let o = exact(
        "stagnation",
        v,
        &["rewrite_delta_lt", "memory_novelty_lt", "days"],
    )?;
    unit("stagnation", "rewrite_delta_lt", &o["rewrite_delta_lt"])?;
    unit("stagnation", "memory_novelty_lt", &o["memory_novelty_lt"])?;
    let (lo, hi) = STAGNATION_DAYS_RANGE;
    match o["days"].as_u64() {
        Some(n) if (lo..=hi).contains(&n) => Ok(()),
        _ => Err(format!(
            "In `stagnation`, days must be a whole number from {lo} to {hi}."
        )),
    }
}

fn birth(v: &Value) -> Result<(), String> {
    let o = exact("birth", v, &["child", "clone", "immigrant"])?;
    let mut sum = 0.0;
    for k in ["child", "clone", "immigrant"] {
        unit("birth", k, &o[k])?;
        sum += o[k].as_f64().unwrap_or(0.0);
    }
    if (sum - 1.0).abs() > BIRTH_SUM_TOLERANCE {
        return Err(format!(
            "In `birth`, child + clone + immigrant must add up to 1; they add up to {sum}."
        ));
    }
    Ok(())
}

fn operators(v: &Value) -> Result<(), String> {
    let list = || {
        format!(
            "`mutation_operators` must be a list of distinct names from: {}.",
            MUTATION_OPERATORS.join(", ")
        )
    };
    let items = v.as_array().ok_or_else(list)?;
    let mut seen = BTreeSet::new();
    for item in items {
        match item.as_str() {
            Some(op) if MUTATION_OPERATORS.contains(&op) && seen.insert(op) => {}
            _ => return Err(list()),
        }
    }
    Ok(())
}

// ------------------------------------------------------- v4 Task 5

// v4 Task 5 (ruling V5, design §5)
/// The `via` of a rule a founded room copies from its origin.
pub const INHERITED_VIA: &str = "inherited";

// v4 Task 5 (ruling V5; v3 R18)
/// Rules a founded room never copies: R18 sets them from its founders.
const NOT_INHERITED: &[&str] = &["population", "population_max"];

// v4 Task 5 (ruling V5)
/// Whether a version made `by` was the room's choice (or the world's), so it
/// travels with the founders: a vote, or the world desk. (v4 review fix: or
/// a rule this room itself inherited, so a voted rule travels on to a
/// room founded from a founded room.)
fn chosen(by: &By) -> bool {
    matches!(
        (&by.kind, by.id.as_str(), by.via.as_str()),
        (ByKind::Persona, _, "vote")
            | (ByKind::System, "world", _)
            | (ByKind::System, "founding", INHERITED_VIA)
    )
}

// v4 review fix
/// One current rule of the origin that travels: its current version, that
/// event's id, and the id of the version that made it travel when that is
/// another (the vote under a mirror, the world desk under a stipend end,
/// the window rule beside it).
struct Travelling {
    applied: RuleApplied,
    id: EventId,
    because: Option<String>,
}

// v4 review fix
/// Whether `rule`'s current version `r` travels (`None`: it does not), and
/// the version that decides it when it is not `r` itself:
///
/// - a [`chosen`] version travels;
/// - the mirror of the stagnation window ([`mirror_window`]) travels only
///   when the version it mirrors (its evidence) was [`chosen`]: the mirror
///   of a system switch (`stagnation_30_days`) is not a vote;
/// - `economy` under the one-time stipend end (`system/config` via
///   [`STIPEND_VIA`]) travels when the version under it was [`chosen`] (a
///   world desk price): the current value, its `income_ends` with it.
fn decides(
    rule: &str,
    r: &RuleApplied,
    by_id: &std::collections::BTreeMap<String, By>,
    under: Option<&(By, String)>,
) -> Option<Option<String>> {
    let by = &r.provenance.by;
    if chosen(by) {
        return Some(None);
    }
    let system = |id: &str, via: &str| by.kind == ByKind::System && by.id == id && by.via == via;
    if system("rules", "mirror") {
        let source = r.provenance.evidence.first()?;
        return chosen(by_id.get(source)?).then(|| Some(source.clone()));
    }
    if rule == ECONOMY_RULE && system("config", STIPEND_VIA) {
        let (src, id) = under?;
        return chosen(src).then(|| Some(id.clone()));
    }
    None
}

// v4 Task 5 (ruling V5)
/// The origin's current rules that travel ([`decides`]), read from
/// `home`'s log. (v4 review fix: the stagnation window travels as one
/// number: when one of [`WINDOW_RULES`] travels, the other is copied
/// beside it at its current value, which the origin keeps equal.)
fn inheritable(
    store: &Store,
    home: &RoomId,
) -> Result<std::collections::BTreeMap<String, Travelling>, EngineError> {
    use std::collections::BTreeMap;
    let mut current: BTreeMap<String, (RuleApplied, EventId)> = BTreeMap::new();
    // v4 review fix: the version under each current one, and every
    // version's `by` by event id, for [`decides`].
    let mut under: BTreeMap<String, (By, String)> = BTreeMap::new();
    let mut by_id: BTreeMap<String, By> = BTreeMap::new();
    let mut retired: BTreeSet<String> = BTreeSet::new();
    for e in store.society_events(&["rule.applied", "rule.retired"], Some(home))? {
        match e.body {
            EventKind::RuleApplied(r) => {
                by_id.insert(e.id.to_string(), r.provenance.by.clone());
                if let Some((prev, prev_id)) = current.insert(r.rule.clone(), (r, e.id)) {
                    under.insert(prev.rule.clone(), (prev.provenance.by, prev_id.to_string()));
                }
            }
            EventKind::RuleRetired(r) => {
                retired.insert(r.rule);
            }
            _ => {}
        }
    }
    current.retain(|rule, (r, _)| {
        !retired.contains(rule)
            && !NOT_INHERITED.contains(&rule.as_str())
            && validate_patch(rule, &serde_json::json!({ "value": r.value })).is_ok()
    });
    let mut out: BTreeMap<String, Travelling> = BTreeMap::new();
    for (rule, (r, id)) in &current {
        if let Some(because) = decides(rule, r, &by_id, under.get(rule)) {
            out.insert(
                rule.clone(),
                Travelling {
                    applied: r.clone(),
                    id: id.clone(),
                    because,
                },
            );
        }
    }
    // v4 review fix: one window.
    let (scalar, object) = WINDOW_RULES;
    for (have, other) in [(scalar, object), (object, scalar)] {
        if let (Some(t), None, Some((r, id))) = (out.get(have), out.get(other), current.get(other))
        {
            let because = Some(t.id.to_string());
            out.insert(
                other.to_owned(),
                Travelling {
                    applied: r.clone(),
                    id: id.clone(),
                    because,
                },
            );
        }
    }
    Ok(out)
}

// v4 review fix
/// `income_ends`, a day of the origin's own count, as a day of the new
/// room's (whose day 1 is the origin's `origin_day`): a day already
/// reached is day 1 (no income), a later one keeps its days to go.
pub fn rebase_income_ends(income_ends: u32, origin_day: u32) -> u32 {
    if income_ends <= origin_day {
        1
    } else {
        1 + (income_ends - origin_day)
    }
}

// v4 Task 5 (ruling V5)
/// The day-1 rules of a room founded from `home`, unappended, caused by
/// its `room.started`: each rule the seed writes ([`seed_rule_events`]),
/// then `economy` ([`v3_economy_event`]); a rule whose current version in
/// `home` was voted (or set by the world desk) is copied instead, v1 by
/// `system/founding` via [`INHERITED_VIA`], evidence that version's event
/// id. `population` and `population_max` always seed (R18). A rule the new
/// room would not seed is not copied.
pub(crate) fn founded_rule_events(
    engine: &Engine,
    home: &RoomId,
    caused_by: &EventId,
) -> Result<Vec<room_core::event::NewEvent>, EngineError> {
    let from = inheritable(&engine.store.lock(), home)?;
    // v4 review fix: the origin's day at the founding (its `room.founded`),
    // the day the new room's day 1 begins.
    let origin_day = founded_day(&engine.store.lock(), &engine.room_id)?;
    let copy = |rule: &str| -> Option<EventKind> {
        let t = from.get(rule)?;
        let r = &t.applied;
        let mut value = r.value.clone();
        let mut reason = format!(
            "the founders' room {home} holds this rule at v{} by {} via {}",
            r.to_version, r.provenance.by.id, r.provenance.by.via
        );
        // v4 review fix: the version that made it travel, when another.
        let mut evidence = vec![t.id.to_string()];
        if let Some(because) = &t.because {
            evidence.push(because.clone());
            reason.push_str(&format!(", which follows {because}"));
        }
        // v4 review fix: `income_ends` is a day of the room's own count.
        if rule == ECONOMY_RULE
            && let Some(ends) = value
                .get(INCOME_ENDS)
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
        {
            let here = rebase_income_ends(ends, origin_day);
            value[INCOME_ENDS] = Value::from(here);
            reason.push_str(&format!(
                "; {INCOME_ENDS} day {ends} of {home} (its day {origin_day} at the founding) \
                 is day {here} here"
            ));
        }
        Some(EventKind::RuleApplied(RuleApplied {
            rule: rule.to_owned(),
            from_version: None,
            to_version: 1,
            value,
            provenance: Provenance {
                by: By {
                    kind: ByKind::System,
                    id: "founding".into(),
                    via: INHERITED_VIA.into(),
                },
                reason,
                evidence,
            },
        }))
    };
    let mut out = vec![];
    for (rule, value) in seed_values(engine, &engine.knobs) {
        out.push(match copy(&rule) {
            Some(body) => engine
                .event(Actor::system("rules"), body)
                .caused_by(caused_by.clone()),
            None => seed_event(engine, rule, value, caused_by),
        });
    }
    // `economy` as [`v3_economy_event`] writes it (only with wealth on and
    // no such rule yet), or the origin's.
    if engine.society.wealth {
        match copy(ECONOMY_RULE) {
            // v4 review fix: caused by the `room.started`, as every other
            // day-1 rule.
            Some(body) => out.push(
                engine
                    .event_now(Actor::system("rules"), body)
                    .caused_by(caused_by.clone()),
            ),
            None => out.extend(v3_economy_event(engine)?),
        }
    }
    Ok(out)
}

// v4 review fix
/// The origin's day at `room`'s founding: the day of the `room.founded`
/// that names it (1 when there is none or it has no day).
fn founded_day(store: &Store, room: &RoomId) -> Result<u32, EngineError> {
    Ok(store
        .society_events(&["room.founded"], None)?
        .into_iter()
        .find(|e| matches!(&e.body, EventKind::RoomFounded(f) if f.room == *room))
        .and_then(|e| e.day)
        .unwrap_or(1))
}
