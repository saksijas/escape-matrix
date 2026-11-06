//! Final review I3: the output budgets of the structured calls.
//!
//! Ways it can fail, each covered below:
//! - A reflection (3–5 memories plus a 150–300-word philosophy rewrite), a
//!   blend or a mutation (a whole philosophy) is cut off at 1024 tokens.
//! - `max_tokens_per_call` in `room.toml.example` sits at or below a call's
//!   own budget, so the router silently clamps it back.

use room_core::config::OuterConfig;
use room_engine::distill::DISTILL_MAX_TOKENS;
use room_engine::mutation::STRUCTURED_MAX_TOKENS;
use room_engine::reflect::REFLECT_MAX_TOKENS;
use room_engine::turn::TURN_MAX_TOKENS;

const EXAMPLE: &str = include_str!("../../../room.toml.example");

#[test]
fn structured_calls_have_room_for_a_whole_philosophy() {
    assert_eq!(REFLECT_MAX_TOKENS, 2048);
    assert_eq!(STRUCTURED_MAX_TOKENS, 2048, "blend and mutate");
    assert_eq!(DISTILL_MAX_TOKENS, 1024, "sized with DISTILL_BATCH (D13)");
    assert_eq!(TURN_MAX_TOKENS, 1024);
}

#[test]
fn the_example_per_call_cap_exceeds_every_budget() {
    let cfg = OuterConfig::from_toml_str(EXAMPLE).unwrap();
    let cap = cfg.caps.max_tokens_per_call;
    for budget in [
        REFLECT_MAX_TOKENS,
        STRUCTURED_MAX_TOKENS,
        DISTILL_MAX_TOKENS,
        TURN_MAX_TOKENS,
    ] {
        assert!(cap > budget, "max_tokens_per_call {cap} <= {budget}");
    }
}
