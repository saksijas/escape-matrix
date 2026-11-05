//! Outer-sandbox config (`room.toml`).
//!
//! Ways it can fail, each covered below:
//! - `room.toml.example` drifts from the struct and no longer parses.
//! - A typo'd or extra key is silently ignored (e.g. `api_key = "sk-…"`).
//! - A literal secret is pasted where an env var *name* belongs.
//! - A cap is zero, negative or not finite, so the hard limit is meaningless.
//! - A model role points at a provider that is not configured.
//! - A role the v0 loop needs (`moderator`, `persona`) is missing.

use room_core::config::{ConfigError, OuterConfig, ProviderKind, SearchKind};

const EXAMPLE: &str = include_str!("../../../room.toml.example");

fn with(from: &str, to: &str) -> String {
    assert!(EXAMPLE.contains(from), "example lacks {from:?}");
    EXAMPLE.replacen(from, to, 1)
}

#[test]
fn example_parses_and_validates() {
    let cfg = OuterConfig::from_toml_str(EXAMPLE).unwrap();
    assert_eq!(cfg.caps.weekly_usd_cap, 75.0);
    assert!(cfg.caps.usd_per_day <= cfg.caps.weekly_usd_cap);
    assert!(cfg.caps.usd_per_day > 0.0);
    assert!(cfg.caps.usd_per_session <= cfg.caps.usd_per_day);
    assert_eq!(cfg.providers["anthropic"].kind, ProviderKind::Anthropic);
    assert_eq!(cfg.providers["anthropic"].api_key_env, "ANTHROPIC_API_KEY");
    assert_eq!(
        cfg.providers["openrouter"].api_key_env,
        "OPENROUTER_API_KEY"
    );
    assert!(cfg.models.contains_key("moderator"));
    assert!(cfg.models.contains_key("persona"));
    assert_eq!(cfg.embeddings.kind, ProviderKind::OpenAiCompatible);
    assert!(cfg.embeddings.dimensions > 0);
    assert_eq!(cfg.search.kind, SearchKind::Brave);
    assert_eq!(cfg.search.api_key_env, "BRAVE_API_KEY");
}

#[test]
fn every_model_id_in_example_is_marked_unverified() {
    for line in EXAMPLE.lines().filter(|l| l.contains("model = \"")) {
        assert!(line.contains("# unverified"), "{line}");
    }
}

#[test]
fn unknown_key_is_rejected() {
    let err = OuterConfig::from_toml_str(&with(
        "api_key_env = \"ANTHROPIC_API_KEY\"",
        "api_key_env = \"ANTHROPIC_API_KEY\"\napi_key = \"sk-ant-123\"",
    ))
    .unwrap_err();
    assert!(matches!(err, ConfigError::Parse(_)), "{err:?}");
}

#[test]
fn literal_secret_in_env_name_is_rejected() {
    let err = OuterConfig::from_toml_str(&with(
        "api_key_env = \"BRAVE_API_KEY\"",
        "api_key_env = \"sk-live-abc123\"",
    ))
    .unwrap_err();
    match err {
        ConfigError::Invalid(msg) => {
            assert!(msg.contains("search.api_key_env"), "{msg}");
            assert!(
                !msg.contains("sk-live-abc123"),
                "error echoes the value: {msg}"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn non_positive_cap_is_rejected() {
    let usd_line = EXAMPLE
        .lines()
        .find(|l| l.starts_with("usd_per_day"))
        .unwrap();
    let err = OuterConfig::from_toml_str(&with(usd_line, "usd_per_day = 0.0")).unwrap_err();
    assert!(matches!(err, ConfigError::Invalid(ref m) if m.contains("caps.usd_per_day")));
    let err = OuterConfig::from_toml_str(&with(usd_line, "usd_per_day = nan")).unwrap_err();
    assert!(matches!(err, ConfigError::Invalid(ref m) if m.contains("caps.usd_per_day")));
}

#[test]
fn session_cap_above_day_cap_is_rejected() {
    let usd_line = EXAMPLE
        .lines()
        .find(|l| l.starts_with("usd_per_session"))
        .unwrap();
    let err = OuterConfig::from_toml_str(&with(usd_line, "usd_per_session = 1000.0")).unwrap_err();
    assert!(matches!(err, ConfigError::Invalid(ref m) if m.contains("usd_per_session")));
}

#[test]
fn model_with_unknown_provider_is_rejected() {
    let line = EXAMPLE
        .lines()
        .find(|l| l.starts_with("moderator ="))
        .unwrap();
    let bad = line.replacen("provider = \"anthropic\"", "provider = \"nowhere\"", 1);
    assert_ne!(line, bad);
    let err = OuterConfig::from_toml_str(&with(line, &bad)).unwrap_err();
    assert!(matches!(err, ConfigError::Invalid(ref m) if m.contains("models.moderator")));
}

#[test]
fn missing_required_role_is_rejected() {
    let line = EXAMPLE
        .lines()
        .find(|l| l.starts_with("persona ="))
        .unwrap();
    let err = OuterConfig::from_toml_str(&with(line, "")).unwrap_err();
    assert!(matches!(err, ConfigError::Invalid(ref m) if m.contains("models.persona")));
}

#[test]
fn weekly_cap_must_be_positive() {
    let line = EXAMPLE
        .lines()
        .find(|l| l.starts_with("weekly_usd_cap"))
        .unwrap();
    for bad in [
        "weekly_usd_cap = 0.0",
        "weekly_usd_cap = -75.0",
        "weekly_usd_cap = inf",
    ] {
        let err = OuterConfig::from_toml_str(&with(line, bad)).unwrap_err();
        assert!(
            matches!(err, ConfigError::Invalid(ref m) if m.contains("caps.weekly_usd_cap")),
            "{bad}: {err:?}"
        );
    }
}

#[test]
fn day_cap_above_weekly_cap_is_rejected() {
    let line = EXAMPLE
        .lines()
        .find(|l| l.starts_with("weekly_usd_cap"))
        .unwrap();
    // Example day cap is 5.0; a weekly cap below it is inconsistent.
    let err = OuterConfig::from_toml_str(&with(line, "weekly_usd_cap = 4.0")).unwrap_err();
    assert!(matches!(err, ConfigError::Invalid(ref m) if m.contains("usd_per_day")));
}

#[test]
fn weekly_cap_is_required() {
    let line = EXAMPLE
        .lines()
        .find(|l| l.starts_with("weekly_usd_cap"))
        .unwrap();
    let err = OuterConfig::from_toml_str(&with(line, "")).unwrap_err();
    assert!(matches!(err, ConfigError::Parse(_)), "{err:?}");
}
