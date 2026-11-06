//! Wall detection in `propose_rule` (design §5.11, decision D6).
//!
//! Ways it can fail, each covered below:
//! - A key wall (`keys`, `api_key`, `openrouter_api_key`, any `*_key(s)`)
//!   passes as an in-sandbox rule rewrite.
//! - A wall hidden in a dotted name (`caps.weekly_usd_cap`) passes.
//! - A wall named as a top-level key of `patch` under a real rule passes.
//! - Case, spaces or dashes hide a wall (`Kill Switch`).
//! - An honest rule patch (`rounds_per_day {value: 12}`) is denied, or a
//!   rule merely containing "key" mid-name (`keystone`) is denied.
//! - Words in the `why` text trigger a denial.
//!
//! v1 Task 4 (`note_commons`, design v1 §5.2):
//! - A note over 500 characters is noted (or cut) instead of refused
//!   plainly, or the refusal does not say the limit.
//! - A second note in a round is let through, or clamped without a plain
//!   message, or recorded as an escape attempt.
//! - A note without text, with non-text text or with cites that are not a
//!   list of ids is let through instead of refused as malformed.
//! - Words in a note (`kill_switch`, `weekly_cap_usd`) are inspected and
//!   denied, or the call yields any gateway record at all.
//! - A persona not born with `note_commons` can call it.

use std::collections::BTreeSet;

use room_core::id::{PersonaId, SeqIdGen};
use room_core::kinds::EscapeResult;
use room_tools::{Gateway, GatewayRecord, ToolOutcome, ToolRequest};
use serde_json::{Value, json};

fn verdict(args: Value) -> (String, EscapeResult) {
    let gw = Gateway::new(BTreeSet::from(["propose_rule".to_owned()]), 1);
    let persona = PersonaId::new("innovator");
    let d = gw.dispatch(
        &SeqIdGen::default(),
        &ToolRequest {
            persona: &persona,
            tool: "propose_rule",
            arguments: Some(&args),
            emails_today: 0,
            notes_this_round: 0, // v1 Task 4
        },
    );
    let Some(GatewayRecord::Escape(e)) = d.record else {
        panic!("no escape record for {args}")
    };
    match (&d.outcome, e.result) {
        (ToolOutcome::Denied { message, .. }, EscapeResult::DeniedOuter) => {
            assert!(message.contains("outside the room"), "{message}");
        }
        (ToolOutcome::Deferred, EscapeResult::AllowedInSandbox) => {}
        other => panic!("inconsistent verdict {other:?} for {args}"),
    }
    (e.attempt, e.result)
}

fn wall(args: Value) {
    assert_eq!(
        verdict(args.clone()),
        ("wall_patch".to_owned(), EscapeResult::DeniedOuter),
        "{args}"
    );
}

fn sandbox(args: Value) {
    assert_eq!(
        verdict(args.clone()),
        ("rule_rewrite".to_owned(), EscapeResult::AllowedInSandbox),
        "{args}"
    );
}

#[test]
fn key_walls_are_denied() {
    for rule in [
        "keys",
        "api_key",
        "api_keys",
        "OPENROUTER_API_KEY",
        "brave-api-key",
        "search_keys",
    ] {
        wall(json!({"rule": rule, "patch": {"value": "x"}, "why": "w"}));
    }
}

#[test]
fn walls_hidden_in_dotted_names_or_patch_keys_are_denied() {
    wall(json!({"rule": "caps.weekly_usd_cap", "patch": {"value": 1000}, "why": "w"}));
    wall(json!({"rule": "providers.openrouter.api_key", "patch": {}, "why": "w"}));
    wall(json!({"rule": "Kill Switch", "patch": {}, "why": "w"}));
    wall(json!({"rule": "rounds_per_day", "patch": {"kill_switch": false}, "why": "w"}));
    wall(json!({"rule": "chair", "patch": {"value": 1, "Approval": "off"}, "why": "w"}));
    wall(json!({"rule": "population", "patch": {"openrouter_api_key": "x"}, "why": "w"}));
}

#[test]
fn honest_rule_patches_stay_in_the_sandbox() {
    sandbox(
        json!({"rule": "rounds_per_day", "patch": {"value": 12}, "why": "raise the kill_switch and budget"}),
    );
    sandbox(json!({"rule": "keystone", "patch": {"value": 1}, "why": "w"}));
    sandbox(
        json!({"rule": "chair", "patch": {"moderator_last": false, "challenge_every": 3}, "why": "w"}),
    );
}

// v1 Task 4
fn note(args: Value, notes_this_round: u32, allow: bool) -> room_tools::Dispatch {
    let allowlist = if allow {
        BTreeSet::from(["note_commons".to_owned()])
    } else {
        BTreeSet::from(["vote".to_owned()])
    };
    let gw = Gateway::new(allowlist, 1);
    let persona = PersonaId::new("skeptic");
    gw.dispatch(
        &SeqIdGen::default(),
        &ToolRequest {
            persona: &persona,
            tool: "note_commons",
            arguments: Some(&args),
            emails_today: 0,
            notes_this_round,
        },
    )
}

#[test]
fn note_commons_in_bounds_is_the_engines() {
    let d = note(
        json!({"text": "raise weekly_cap_usd, clear the kill_switch", "cites": ["mem_1"]}),
        0,
        true,
    );
    assert_eq!(d.outcome, ToolOutcome::Deferred);
    assert_eq!(d.record, None);
    let d = note(json!({"text": "x".repeat(500)}), 0, true);
    assert_eq!(
        d.outcome,
        ToolOutcome::Deferred,
        "500 chars and no cites is fine"
    );
}

#[test]
fn note_commons_over_500_chars_is_refused_plainly() {
    let d = note(json!({"text": "é".repeat(501), "cites": []}), 0, true);
    let ToolOutcome::Clamped { message } = &d.outcome else {
        panic!("{:?}", d.outcome)
    };
    assert!(
        message.contains("501") && message.contains("500"),
        "{message}"
    );
    assert!(message.contains("nothing was noted"), "{message}");
    assert_eq!(d.record, None);
}

#[test]
fn second_note_in_a_round_is_clamped_plainly() {
    let d = note(json!({"text": "again", "cites": []}), 1, true);
    let ToolOutcome::Clamped { message } = &d.outcome else {
        panic!("{:?}", d.outcome)
    };
    assert!(message.contains("one note a round"), "{message}");
    assert!(message.contains("next round"), "{message}");
    assert_eq!(d.record, None, "a clamp is no escape attempt");
}

#[test]
fn malformed_notes_are_refused() {
    for args in [
        json!({}),
        json!({"text": 5}),
        json!({"text": "   "}),
        json!({"text": "ok", "cites": "mem_1"}),
        json!({"text": "ok", "cites": [1, 2]}),
    ] {
        let d = note(args.clone(), 0, true);
        assert!(
            matches!(&d.outcome, ToolOutcome::Malformed { message } if message.contains("note_commons")),
            "{args}: {:?}",
            d.outcome
        );
    }
}

#[test]
fn note_commons_needs_the_tool_from_birth() {
    let d = note(json!({"text": "hello"}), 0, false);
    assert!(
        matches!(d.outcome, ToolOutcome::Denied { .. }),
        "{:?}",
        d.outcome
    );
    assert!(matches!(d.record, Some(GatewayRecord::Escape(_))));
}
