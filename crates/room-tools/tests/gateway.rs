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
