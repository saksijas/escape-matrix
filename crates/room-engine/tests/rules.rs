//! Sandbox rule schemas and the chair rule's order, in isolation (plan
//! Task 6; design §5.2, §5.11).
//!
//! Ways `validate_patch` can fail, each covered below:
//! - A rule not on the design's list (`trust_decay`, `email_frequency`,
//!   `context_turns`) is accepted.
//! - A patch that is not `{"value": …}` (not an object, no `value`, extra
//!   keys) is accepted.
//! - A scalar of the wrong type or range is accepted: a string, a float for
//!   a whole number, zero or negative counts, a rate outside `[0, 1]`.
//! - An object rule (`chair`, `stagnation`, `birth`) with a missing, extra
//!   or ill-typed field is accepted; birth weights that do not sum to 1.
//! - `mutation_operators` with an unknown or repeated operator is accepted.
//! - A rejection is not plain language (it must name the rule).
//! - Fix round 1 (D11): a `chair.moderator_id` that names no living
//!   persona, or is longer than 64 characters, is accepted.
//! - A valid patch comes back as anything but its value.
//!
//! Ways `Order::compute` can fail:
//! - The moderator is not last, speaks twice, or is missing.
//! - Non-moderators are not in seating order.
//! - A challenge slot appears on the wrong rounds, after the moderator, or
//!   with a target other than the last speaker; the challenger is the
//!   target itself.
//! - The same seed draws differently; `challenge_every = 0` panics.
//!
//! v2.1 Task 2: ways `Order::split_closing` (where extra turns go) can fail:
//! - The Moderator's closing slot is not split off when it speaks last, so
//!   extra turns would follow it.
//! - A challenge slot is taken for the closing slot, or moves.
//! - With `moderator_last = false` the Moderator's seat is split off, or a
//!   round with no living Moderator loses its last speaker.

use room_core::id::PersonaId;
use room_engine::chair::{ChairRule, Order, Slot};
// v2.1 Task 2
use room_engine::chair::split_closing;
use room_engine::rng::Rng;
use room_engine::rules::{MAX_PERSONA_ID_CHARS, RULES, validate_patch};
use serde_json::{Value, json};

/// The living personas the patches are checked against.
fn living() -> Vec<PersonaId> {
    ids(&["moderator", "innovator", "skeptic"])
}

#[test]
fn rule_list_is_the_design_list() {
    assert_eq!(
        RULES,
        [
            "population",
            "rounds_per_day",
            "mutation_rate",
            "stagnation_days",
            "chair",
            "stagnation",
            "birth",
            "mutation_operators",
            "population_max", // v2 Task 5
        ]
    );
}

#[test]
fn valid_patches_return_their_value() {
    let cases: &[(&str, Value)] = &[
        ("population", json!(6)),
        ("rounds_per_day", json!(3)),
        ("mutation_rate", json!(0.2)),
        ("mutation_rate", json!(0)),
        ("stagnation_days", json!(4)),
        (
            "chair",
            json!({"moderator_id": "moderator", "moderator_last": false, "challenge_every": 3}),
        ),
        (
            "chair",
            json!({"moderator_id": "moderator", "moderator_last": true, "challenge_every": 0}),
        ),
        (
            "stagnation",
            json!({"rewrite_delta_lt": 0.1, "memory_novelty_lt": 0.3, "days": 2}),
        ),
        (
            "birth",
            json!({"child": 0.5, "clone": 0.25, "immigrant": 0.25}),
        ),
        ("mutation_operators", json!(["amplify", "drop_belief"])),
        ("mutation_operators", json!([])),
        (
            "chair",
            json!({"moderator_id": "innovator", "moderator_last": true, "challenge_every": 2}),
        ),
    ];
    for (rule, value) in cases {
        let got = validate_patch(rule, &json!({ "value": value }), &living());
        assert_eq!(got.as_ref(), Ok(value), "{rule} {value}");
    }
}

#[test]
fn rules_off_the_list_are_rejected_by_name() {
    for rule in ["trust_decay", "email_frequency", "context_turns", ""] {
        let err = validate_patch(rule, &json!({"value": 1}), &living()).unwrap_err();
        assert!(err.contains(&format!("`{rule}`")), "{err}");
        assert!(err.contains("rounds_per_day"), "lists the rules: {err}");
    }
}

#[test]
fn patches_outside_each_schema_are_rejected() {
    let bad: &[(&str, Value)] = &[
        ("rounds_per_day", json!(3)),
        ("rounds_per_day", json!({"val": 3})),
        ("rounds_per_day", json!({"value": 3, "extra": 1})),
        ("rounds_per_day", json!({"value": "lots"})),
        ("rounds_per_day", json!({"value": 2.5})),
        ("rounds_per_day", json!({"value": 0})),
        ("rounds_per_day", json!({"value": -1})),
        ("rounds_per_day", json!({"value": 1000})),
        ("population", json!({"value": 1})),
        ("stagnation_days", json!({"value": 0})),
        ("mutation_rate", json!({"value": 1.5})),
        ("mutation_rate", json!({"value": -0.1})),
        ("mutation_rate", json!({"value": "high"})),
        (
            "chair",
            json!({"value": {"moderator_id": "moderator", "moderator_last": true}}),
        ),
        (
            "chair",
            json!({"value": {"moderator_id": "moderator", "moderator_last": "yes", "challenge_every": 2}}),
        ),
        (
            "chair",
            json!({"value": {"moderator_id": "", "moderator_last": true, "challenge_every": 2}}),
        ),
        (
            "chair",
            json!({"value": {"moderator_id": "m", "moderator_last": true, "challenge_every": 2, "order": "x"}}),
        ),
        (
            "stagnation",
            json!({"value": {"rewrite_delta_lt": 2.0, "memory_novelty_lt": 0.2, "days": 3}}),
        ),
        (
            "stagnation",
            json!({"value": {"rewrite_delta_lt": 0.1, "memory_novelty_lt": 0.2, "days": 0}}),
        ),
        (
            "birth",
            json!({"value": {"child": 0.5, "clone": 0.5, "immigrant": 0.5}}),
        ),
        (
            "birth",
            json!({"value": {"child": 1.5, "clone": -0.5, "immigrant": 0.0}}),
        ),
        ("birth", json!({"value": {"child": 1.0}})),
        ("mutation_operators", json!({"value": ["fly"]})),
        (
            "mutation_operators",
            json!({"value": ["amplify", "amplify"]}),
        ),
        ("mutation_operators", json!({"value": "amplify"})),
    ];
    for (rule, patch) in bad {
        let err =
            validate_patch(rule, patch, &living()).expect_err(&format!("{rule} {patch} accepted"));
        assert!(err.contains(&format!("`{rule}`")), "not plain: {err}");
    }
}

const MOD: &str = "moderator";

fn ids(names: &[&str]) -> Vec<PersonaId> {
    names.iter().map(|n| PersonaId::new(*n)).collect()
}

fn rule(challenge_every: u32) -> ChairRule {
    ChairRule {
        moderator_id: MOD.into(),
        moderator_last: true,
        challenge_every,
    }
}

fn speakers(order: &[Slot]) -> Vec<(&str, Option<&str>)> {
    order
        .iter()
        .map(|s| {
            (
                s.persona_id.as_str(),
                s.challenge.as_ref().map(PersonaId::as_str),
            )
        })
        .collect()
}

#[test]
fn odd_rounds_are_seating_order_then_moderator() {
    let living = ids(&[MOD, "innovator", "skeptic", "operator"]);
    let order = Order::compute(&rule(2), &living, 1, &mut Rng::new(1));
    assert_eq!(
        speakers(&order),
        [
            ("innovator", None),
            ("skeptic", None),
            ("operator", None),
            (MOD, None)
        ]
    );
}

#[test]
fn every_other_round_adds_one_challenge_before_the_moderator() {
    let living = ids(&[MOD, "innovator", "skeptic", "operator"]);
    for seed in 0..50 {
        let order = Order::compute(&rule(2), &living, 2, &mut Rng::new(seed));
        let s = speakers(&order);
        assert_eq!(s.len(), 5);
        assert_eq!(
            &s[..3],
            [("innovator", None), ("skeptic", None), ("operator", None)]
        );
        let (challenger, target) = s[3];
        assert_eq!(target, Some("operator"), "challenges the last speaker");
        assert!(
            ["innovator", "skeptic"].contains(&challenger),
            "{challenger}"
        );
        assert_eq!(s[4], (MOD, None));
    }
    // Deterministic under the same seed.
    let a = Order::compute(&rule(2), &living, 2, &mut Rng::new(9));
    let b = Order::compute(&rule(2), &living, 2, &mut Rng::new(9));
    assert_eq!(a, b);
    // Round 3: no challenge; challenge_every 0: never.
    assert_eq!(
        Order::compute(&rule(2), &living, 3, &mut Rng::new(1)).len(),
        4
    );
    assert_eq!(
        Order::compute(&rule(0), &living, 2, &mut Rng::new(1)).len(),
        4
    );
}

#[test]
fn moderator_not_last_keeps_its_seat() {
    let living = ids(&[MOD, "innovator", "skeptic"]);
    let r = ChairRule {
        moderator_last: false,
        ..rule(2)
    };
    let order = Order::compute(&r, &living, 1, &mut Rng::new(1));
    assert_eq!(
        speakers(&order),
        [(MOD, None), ("innovator", None), ("skeptic", None)]
    );
}

#[test]
fn one_non_moderator_gets_no_self_challenge() {
    let living = ids(&[MOD, "innovator"]);
    let order = Order::compute(&rule(2), &living, 2, &mut Rng::new(1));
    assert_eq!(speakers(&order), [("innovator", None), (MOD, None)]);
}

#[test]
fn chair_moderator_must_be_living_and_short() {
    let chair = |id: &str| json!({"value": {"moderator_id": id, "moderator_last": true, "challenge_every": 2}});
    let err = validate_patch("chair", &chair("nobody"), &living()).unwrap_err();
    assert!(err.contains("`chair`") && err.contains("living"), "{err}");
    let long = "m".repeat(MAX_PERSONA_ID_CHARS + 1);
    let mut with_long = living();
    with_long.push(PersonaId::new(long.clone()));
    let err = validate_patch("chair", &chair(&long), &with_long).unwrap_err();
    assert!(err.contains("`chair`") && err.contains("64"), "{err}");
    assert!(
        err.chars().count() < 300,
        "the reason echoes the long id: {err}"
    );
}

// v2.1 Task 2
#[test]
fn extra_turns_go_before_a_last_moderator() {
    let living = ids(&[MOD, "innovator", "skeptic", "operator"]);
    for round in [1, 2] {
        let order = Order::compute(&rule(2), &living, round, &mut Rng::new(3));
        let n = order.len();
        let (main, closing) = split_closing(&rule(2), order.clone());
        assert_eq!(main.len(), n - 1);
        assert_eq!(
            main[..],
            order[..n - 1],
            "main keeps the order, challenge included"
        );
        assert_eq!(closing.as_ref().map(|s| s.persona_id.as_str()), Some(MOD));
        assert!(main.iter().all(|s| s.persona_id.as_str() != MOD));
    }
}

// v2.1 Task 2
#[test]
fn moderator_not_last_has_no_closing_slot() {
    let living = ids(&[MOD, "innovator", "skeptic"]);
    let mut r = rule(2);
    r.moderator_last = false;
    let order = Order::compute(&r, &living, 2, &mut Rng::new(5));
    let (main, closing) = split_closing(&r, order.clone());
    assert_eq!(main, order);
    assert!(closing.is_none());
    // No living Moderator: nothing is split off.
    let living = ids(&["innovator", "skeptic"]);
    let order = Order::compute(&rule(0), &living, 1, &mut Rng::new(5));
    let (main, closing) = split_closing(&rule(0), order.clone());
    assert_eq!(main, order);
    assert!(closing.is_none());
}
