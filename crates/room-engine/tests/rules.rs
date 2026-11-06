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
//! v2.1 Task 7 (A12): the chair rule is retired, so `chair` is refused
//! like any rule off the list (its order, challenge and closing-slot tests
//! went with `chair.rs`; beats are covered by `room-e2e/tests/beats.rs`).

use room_core::id::PersonaId;
use room_engine::rules::{RULES, validate_patch};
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
            "stagnation",
            json!({"rewrite_delta_lt": 0.1, "memory_novelty_lt": 0.3, "days": 2}),
        ),
        (
            "birth",
            json!({"child": 0.5, "clone": 0.25, "immigrant": 0.25}),
        ),
        ("mutation_operators", json!(["amplify", "drop_belief"])),
        ("mutation_operators", json!([])),
    ];
    for (rule, value) in cases {
        let got = validate_patch(rule, &json!({ "value": value }), &living());
        assert_eq!(got.as_ref(), Ok(value), "{rule} {value}");
    }
}

#[test]
fn rules_off_the_list_are_rejected_by_name() {
    // v2.1 Task 7: `chair` is retired.
    for rule in [
        "trust_decay",
        "email_frequency",
        "context_turns",
        "chair",
        "",
    ] {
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

fn ids(names: &[&str]) -> Vec<PersonaId> {
    names.iter().map(|n| PersonaId::new(*n)).collect()
}
