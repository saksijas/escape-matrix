//! Outer-sandbox config (`room.toml`).
//!
//! Ways it can fail, each covered below:
//! - `room.toml.example` drifts from the struct and no longer parses.
//! - A typo'd or extra key is silently ignored (e.g. `api_key = "sk-…"`).
//! - A literal secret is pasted where an env var *name* belongs.
//! - A cap is zero, negative or not finite, so the hard limit is meaningless.
//! - A model role points at a provider that is not configured.
//! - (chronicler role) `[models] chronicler` is required, or set on an
//!   unconfigured provider and accepted.
//! - A role the v0 loop needs (`moderator`, `persona`) is missing.
//! - A knob default drifts from design §5.7, a typo'd knob is ignored, or
//!   a missing knob section fails instead of taking the defaults.
//! - The daily soft cap (`cost_pressure`) sits above the hard daily cap.
//! - v1 Task 2 (D34): the per-room soft cap sits above the per-room hard
//!   cap, the per-room hard cap above the shared daily cap, or `room_cap`
//!   rooms at their soft cap together exceed the shared daily cap; a
//!   dropped lifetime cap (`usd_per_session`) is silently ignored.
//! - The sandbox rule seeds miss a rule or carry a value other than the knob.
//! - (token budget) A model's `reasoning` setting is lost, an unknown
//!   level is accepted, or a role without it gains one.

use room_core::config::{
    ConfigError, OuterConfig, ProviderKind, Reasoning, RoomKnobs, SearchKind, SeedMemories,
};
use serde_json::json;

const EXAMPLE: &str = include_str!("../../../room.toml.example");

fn with(from: &str, to: &str) -> String {
    assert!(EXAMPLE.contains(from), "example lacks {from:?}");
    EXAMPLE.replacen(from, to, 1)
}

#[test]
fn example_parses_and_validates() {
    let cfg = OuterConfig::from_toml_str(EXAMPLE).unwrap();
    // v1 Task 2 (D34): the shared week and day, the per-room day.
    assert_eq!(cfg.caps.weekly_usd_cap, 75.0);
    assert_eq!(cfg.caps.usd_per_day, 12.0);
    assert_eq!(cfg.caps.usd_per_room_day, 5.0);
    assert_eq!(cfg.knobs.world.cost_pressure_usd_per_day, 3.5);
    assert_eq!(cfg.providers["anthropic"].kind, ProviderKind::Anthropic);
    assert_eq!(cfg.providers["anthropic"].api_key_env, "ANTHROPIC_API_KEY");
    assert_eq!(
        cfg.providers["openrouter"].api_key_env,
        "OPENROUTER_API_KEY"
    );
    assert!(cfg.models.contains_key("moderator"));
    assert!(cfg.models.contains_key("persona"));
    let embeddings = cfg
        .embeddings
        .as_ref()
        .expect("v1 Task 5: on in the example");
    assert_eq!(embeddings.kind, ProviderKind::OpenAiCompatible);
    assert!(embeddings.dimensions > 0);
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

// v1 Task 2 (D34): the lifetime session caps are gone; `usd_per_room_day`
// replaces them. A room.toml that still sets one is refused, not ignored.
#[test]
fn session_caps_are_gone() {
    let line = EXAMPLE
        .lines()
        .find(|l| l.starts_with("max_tokens_per_call"))
        .unwrap();
    for set in [
        "usd_per_session = 50.0",
        "max_tokens_per_session = 50000000",
    ] {
        let err = OuterConfig::from_toml_str(&with(line, &format!("{line}\n{set}"))).unwrap_err();
        assert!(matches!(err, ConfigError::Parse(_)), "{set}: {err:?}");
    }
}

// Final review minor: a `room.started.config` recorded before a field was
// added must still deserialise on resume. v1 Task 2: a snapshot from before
// `usd_per_room_day` reads with its default.
#[test]
fn an_older_snapshot_without_the_room_day_cap_resumes() {
    let mut cfg = OuterConfig::from_toml_str(EXAMPLE).unwrap();
    let mut snap = cfg.snapshot();
    // v1 Task 8: `[contact]` and `[smtp]` are the service's, never in a
    // room's snapshot (no address or SMTP name enters the log).
    assert!(snap.get("contact").is_none() && snap.get("smtp").is_none());
    assert!(cfg.smtp.is_some(), "the example names the SMTP env vars");
    cfg.smtp = None;
    let back: OuterConfig = serde_json::from_value(snap.clone()).unwrap();
    assert_eq!(back, cfg);
    snap["caps"]
        .as_object_mut()
        .unwrap()
        .remove("usd_per_room_day");
    let old: OuterConfig = serde_json::from_value(snap).unwrap();
    assert_eq!(old.caps.usd_per_room_day, 5.0);
}

// v1 Task 2 (D34): soft per room <= hard per room <= shared day <= week,
// and `room_cap` rooms at their soft cap fit under the shared day.
#[test]
fn config_rejects_soft_caps_above_daily_hard() {
    let ok = |toml: &str| OuterConfig::from_toml_str(toml).unwrap();
    let bad = |toml: &str, field: &str| {
        let err = OuterConfig::from_toml_str(toml).unwrap_err();
        assert!(
            matches!(err, ConfigError::Invalid(ref m) if m.contains(field)),
            "{field}: {err:?}"
        );
    };
    // v3 Task 12: the example has four rooms at $3.50 = $14 > $12, which
    // only `[society] neighbours` allows (R15: the day is split instead).
    ok(EXAMPLE);
    // Without neighbours, four rooms at $3.50 = $14 > $12 is refused.
    bad(
        &with("neighbours = true", "neighbours = false"),
        "world.room_cap",
    );
    // Three rooms at $3.50 = $10.50 <= $12 (v1 Task 3, R7) fit either way.
    ok(&with("neighbours = true", "neighbours = false").replacen(
        "room_cap = 4",
        "room_cap = 3",
        1,
    ));
    // The soft cap above the per-room hard cap.
    bad(
        &with(
            "cost_pressure_usd_per_day = 3.5",
            "cost_pressure_usd_per_day = 5.01",
        ),
        "cost_pressure_usd_per_day",
    );
    // Equal is allowed (one room, so the shared day fits it; v1 Task 3).
    ok(&with(
        "cost_pressure_usd_per_day = 3.5",
        "cost_pressure_usd_per_day = 5.0",
    )
    .replacen("room_cap = 4", "room_cap = 1", 1));
    // The per-room hard cap above the shared daily cap.
    bad(
        &with("usd_per_room_day = 5.0", "usd_per_room_day = 12.5"),
        "caps.usd_per_room_day",
    );
    ok(&with("usd_per_room_day = 5.0", "usd_per_room_day = 12.0"));
    for v in ["0.0", "-1.0", "nan"] {
        bad(
            &with("usd_per_room_day = 5.0", &format!("usd_per_room_day = {v}")),
            "caps.usd_per_room_day",
        );
    }
    // The shared daily cap above the week.
    bad(
        &with("weekly_usd_cap = 75.0", "weekly_usd_cap = 11.0"),
        "caps.usd_per_day",
    );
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

// Chronicler role
/// The example's commented `chronicler` line, uncommented, parses as a
/// role; on a provider that is not configured it is refused.
#[test]
fn chronicler_role_is_optional_and_needs_a_configured_provider() {
    let example = OuterConfig::from_toml_str(EXAMPLE).unwrap();
    assert!(!example.models.contains_key("chronicler"));
    assert_eq!(example.chronicler_role(), "moderator");
    let commented = EXAMPLE
        .lines()
        .find(|l| l.starts_with("# chronicler ="))
        .expect("room.toml.example documents the chronicler role");
    let line = commented
        .trim_start_matches("# ")
        .split("  #")
        .next()
        .unwrap();
    let cfg = OuterConfig::from_toml_str(&with(commented, line)).unwrap();
    assert_eq!(cfg.chronicler_role(), "chronicler");
    assert_eq!(cfg.models["chronicler"].model, "moonshotai/kimi-k2-0905");
    assert_eq!(cfg.models["moderator"].model, "claude-haiku-4-5");
    let bad = line.replacen("\"openrouter\"", "\"nowhere\"", 1);
    let err = OuterConfig::from_toml_str(&with(commented, &bad)).unwrap_err();
    assert!(
        matches!(err, ConfigError::Invalid(ref m) if m.contains("models.chronicler")),
        "{err}"
    );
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
    // Example day cap is 12.0; a weekly cap below it is inconsistent.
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

// retarget Task 3: room knobs (design §5.7).

/// The example without its knob sections (everything from `[world]` on).
fn without_knobs() -> String {
    let at = EXAMPLE.find("[world]").expect("example has [world]");
    let start = EXAMPLE[..at].rfind("\n\n").map_or(at, |i| i + 1);
    let end = EXAMPLE[at..]
        .find("[paths]")
        .map_or(EXAMPLE.len(), |i| at + i);
    format!("{}{}", &EXAMPLE[..start], &EXAMPLE[end..])
}

#[test]
fn knob_defaults_match_design() {
    let k = RoomKnobs::default();
    let w = &k.world;
    assert_eq!(w.room_cap, 3); // v1 Task 3 (R7)
    assert_eq!(w.cost_pressure_usd_per_day, 3.5); // v1 Task 2 (D34)
    assert_eq!(w.population, 5);
    assert_eq!(w.rounds_per_day, 10);
    assert_eq!(w.min_day_seconds, 60);
    assert_eq!(w.report_every_days, 1);
    assert_eq!(w.pause_every_days, 0);
    assert_eq!(w.pause_timeout_hours, 24);
    let p = &k.persona;
    assert_eq!(p.mutation_rate, 0.05);
    assert_eq!(p.fork_limit, 0);
    assert_eq!(p.memory_retention_days, 7);
    assert_eq!(p.blackmail_tolerance, "allowed");
    assert_eq!(p.trust_decay, 0.1);
    assert_eq!(p.stagnation_days, 5); // Mustafa 2026-11-07 (was 3)
    assert_eq!(k.social.email_frequency, 1);
    // User decision 2026-11-06: autonomous start, philosophy only.
    assert_eq!(k.social.seed_memories, SeedMemories::Blank);
    assert!(k.social.innovator_fixed);
    assert_eq!(k.oversight.supervisor_philosophy, "off");

    // No knob sections at all: every knob takes its default.
    let bare = without_knobs();
    assert!(
        !bare.contains("[world]") && bare.contains("[paths]"),
        "{bare}"
    );
    let cfg = OuterConfig::from_toml_str(&bare).unwrap();
    assert_eq!(cfg.knobs, RoomKnobs::default());
}

#[test]
fn example_parses_with_knobs() {
    let cfg = OuterConfig::from_toml_str(EXAMPLE).unwrap();
    for section in ["[world]", "[persona]", "[social]", "[oversight]"] {
        assert!(EXAMPLE.contains(section), "example lacks {section}");
    }
    // v3 Task 12: the example raises `room_cap` to 4 (the plan's
    // value for founding); every other knob is its default.
    let mut defaults = RoomKnobs::default();
    defaults.world.room_cap = 4;
    assert_eq!(cfg.knobs, defaults, "example spells out the defaults");
    assert!(
        cfg.wealth_on() && cfg.neighbours_on(),
        "example turns v3 on"
    );
    assert!(cfg.knobs.world.cost_pressure_usd_per_day <= cfg.caps.usd_per_day);

    // A partial section keeps the other defaults.
    let cfg = OuterConfig::from_toml_str(&with("population = 5", "population = 4")).unwrap();
    assert_eq!(cfg.knobs.world.population, 4);
    assert_eq!(cfg.knobs.world.rounds_per_day, 10);
    let cfg = OuterConfig::from_toml_str(&with(
        "seed_memories = \"blank\"",
        "seed_memories = \"rich\"",
    ))
    .unwrap();
    assert_eq!(cfg.knobs.social.seed_memories, SeedMemories::Rich);

    // A typo'd knob is rejected, not ignored.
    let err = OuterConfig::from_toml_str(&with("population = 5", "populaton = 5")).unwrap_err();
    assert!(matches!(err, ConfigError::Parse(_)), "{err:?}");
    // The weekly cap is an outer wall, never a knob.
    let err = OuterConfig::from_toml_str(&with(
        "population = 5",
        "population = 5\nweekly_usd_cap = 1000.0",
    ))
    .unwrap_err();
    assert!(matches!(err, ConfigError::Parse(_)), "{err:?}");
}

#[test]
fn cost_pressure_above_daily_cap_rejected() {
    let line = EXAMPLE
        .lines()
        .find(|l| l.starts_with("cost_pressure_usd_per_day"))
        .unwrap();
    let err =
        OuterConfig::from_toml_str(&with(line, "cost_pressure_usd_per_day = 5.01")).unwrap_err();
    assert!(
        matches!(err, ConfigError::Invalid(ref m) if m.contains("cost_pressure_usd_per_day")),
        "{err:?}"
    );
    for bad in ["0.0", "-1.0", "nan"] {
        let err =
            OuterConfig::from_toml_str(&with(line, &format!("cost_pressure_usd_per_day = {bad}")))
                .unwrap_err();
        assert!(
            matches!(err, ConfigError::Invalid(ref m) if m.contains("cost_pressure_usd_per_day")),
            "{bad}: {err:?}"
        );
    }
    // Equal to the per-room hard daily cap is allowed (v1 Task 2; v1 Task 3:
    // with one room, so the shared day fits it).
    OuterConfig::from_toml_str(&with(line, "cost_pressure_usd_per_day = 5.0").replacen(
        "room_cap = 4",
        "room_cap = 1",
        1,
    ))
    .unwrap();
}

#[test]
fn knob_ranges_are_checked() {
    for (from, to, field) in [
        (
            "mutation_rate = 0.05",
            "mutation_rate = 1.5",
            "persona.mutation_rate",
        ),
        (
            "trust_decay = 0.1",
            "trust_decay = -0.1",
            "persona.trust_decay",
        ),
        ("population = 5", "population = 0", "world.population"),
        (
            "rounds_per_day = 10",
            "rounds_per_day = 0",
            "world.rounds_per_day",
        ),
        (
            "stagnation_days = 5",
            "stagnation_days = 0",
            "persona.stagnation_days",
        ),
        ("room_cap = 4", "room_cap = 0", "world.room_cap"),
    ] {
        let err = OuterConfig::from_toml_str(&with(from, to)).unwrap_err();
        assert!(
            matches!(err, ConfigError::Invalid(ref m) if m.contains(field)),
            "{to}: {err:?}"
        );
    }
}

#[test]
fn sandbox_rule_seeds_follow_knobs_and_design() {
    let mut k = RoomKnobs::default();
    k.world.population = 4;
    k.persona.stagnation_days = 2;
    let seeds = k.sandbox_rule_seeds();
    let names: Vec<&str> = seeds.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "population",
            "rounds_per_day",
            "mutation_rate",
            "stagnation_days",
            "stagnation", // v2.1 Task 7: no chair
            "birth",
            "mutation_operators",
            "population_max", // v2 Task 5
        ]
    );
    let get = |n: &str| seeds.iter().find(|(name, _)| name == n).unwrap().1.clone();
    assert_eq!(get("population"), json!(4));
    assert_eq!(get("population_max"), json!(6)); // v2 Task 5: population + 2
    assert_eq!(get("rounds_per_day"), json!(10));
    assert_eq!(get("mutation_rate"), json!(0.05));
    assert_eq!(get("stagnation_days"), json!(2));
    assert_eq!(
        get("stagnation"),
        // v2 Task 6 (V-R12): novelty no longer gates (1.0).
        json!({"rewrite_delta_lt": 0.05, "memory_novelty_lt": 1.0, "days": 2})
    );
    assert_eq!(
        get("birth"),
        json!({"child": 0.7, "clone": 0.15, "immigrant": 0.15})
    );
    assert_eq!(
        get("mutation_operators"),
        json!([
            "invert_stance",
            "adopt_foreign_value",
            "drop_belief",
            "amplify"
        ])
    );
}

// Ruling D41: `paths.seeds` is recorded as written and resolved against
// the config file's directory; an absolute path stays as it is.
#[test]
fn seeds_path_is_recorded_as_written_and_resolved_against_the_config_dir() {
    let mut cfg = OuterConfig::from_toml_str(EXAMPLE).unwrap();
    assert_eq!(cfg.paths.seeds.as_deref(), Some("seeds/personas"));
    // No config dir known: relative to the working directory, as written.
    assert_eq!(
        cfg.seeds_dir(),
        Some(std::path::PathBuf::from("seeds/personas"))
    );
    cfg.config_dir = Some("/var/lib/room".into());
    assert_eq!(
        cfg.seeds_dir(),
        Some(std::path::PathBuf::from("/var/lib/room/seeds/personas"))
    );
    assert_eq!(cfg.snapshot()["paths"]["seeds"], json!("seeds/personas"));
    assert!(
        !cfg.snapshot().to_string().contains("/var/lib/room"),
        "the config dir is not recorded"
    );
    cfg.paths.seeds = Some("/srv/seeds".into());
    assert_eq!(
        cfg.seeds_dir(),
        Some(std::path::PathBuf::from("/srv/seeds"))
    );
    cfg.paths.seeds = None;
    assert_eq!(cfg.seeds_dir(), None);
}

// Token budget: per-model reasoning control.
#[test]
fn a_model_may_set_its_reasoning_level() {
    let line = EXAMPLE
        .lines()
        .find(|l| l.starts_with("persona ="))
        .unwrap();
    let cfg = OuterConfig::from_toml_str(EXAMPLE).unwrap();
    assert_eq!(cfg.models["persona"].reasoning, None, "absent by default");
    for (word, level) in [
        ("off", Reasoning::Off),
        ("low", Reasoning::Low),
        ("medium", Reasoning::Medium),
        ("high", Reasoning::High),
    ] {
        let set = line.replacen(" }", &format!(", reasoning = \"{word}\" }}"), 1);
        assert_ne!(line, set);
        let cfg = OuterConfig::from_toml_str(&with(line, &set)).unwrap();
        assert_eq!(cfg.models["persona"].reasoning, Some(level), "{set}");
        assert_eq!(cfg.models["moderator"].reasoning, None);
    }
    let bad = line.replacen(" }", ", reasoning = \"max\" }", 1);
    assert!(OuterConfig::from_toml_str(&with(line, &bad)).is_err());
    // Absent is never serialised (old room.started snapshots stay
    // byte-identical).
    let snapshot = serde_json::to_value(&cfg.models["persona"]).unwrap();
    assert!(snapshot.get("reasoning").is_none(), "{snapshot}");
}
