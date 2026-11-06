//! Run-harness checkpoint *the chronicler*: one system model call per room
//! per sim day that writes the daily report's plain-language story.
//!
//! Ways it can fail, each covered below:
//! - No `chronicle.written` after a day, or one without the schema's
//!   fields; the report does not open with `## The day in plain words`, or
//!   the count sections below it change.
//! - A turning point whose quote is not a verbatim excerpt of that
//!   persona's turns that day, or an item naming a persona the room never
//!   had, is kept (or fails the whole chronicle) instead of being dropped
//!   and recorded.
//! - A malformed reply is not retried once, or after the retry the day
//!   stops instead of recording `chronicle.failed` and ending.
//! - A provider failure or a budget clamp of the chronicler's call stops
//!   the day, pauses the room, or changes what any persona says, writes
//!   or becomes.
//! - The chronicle reaches a persona: any persona (or other system)
//!   `model.request` holds a phrase only the chronicle contains.
//! - `chronicler = "off"`, or the default with a `mock://` provider, still
//!   makes the call; the default with a real provider does not.
//! - The call is not forced, not on the moderator role, not through the
//!   budget gate (no `budget.reserved`), or not recorded in full.
//! - Live projections differ from their replay.
//! - Chronicler role: with `[models] chronicler` set, the story is not
//!   asked of that model, or the Moderator's (or a persona's) turns move
//!   to it; absent, the chronicler leaves the moderator role, the default
//!   switch stops following the moderator's provider, or the snapshot
//!   gains a `chronicler` model.
//! - Chronicle lenient: a long field or a long list rejects a good story
//!   (there are no length caps or item maximums); a reply that writes the
//!   call as text (`[tool call chronicle: {...}]`) is not read; a faithful
//!   quote in smart punctuation is dropped; a list under its minimum is
//!   accepted instead of retried, then failed.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{ActorKind, Event};
use room_core::id::{RoomId, SessionId};
use room_core::kinds::EventKind;
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::report;
use room_engine::search::FakeSearch;
use room_llm::{MockTransport, Router};

use serde_json::Value;

const ROOM: &str = "room-chronicle";
/// A phrase only the mock's chronicle contains.
const SENTINEL: &str = "Heron Ledger";
const KNOBS: &str = "[world]\npopulation = 3\nrounds_per_day = 2\n[persona]\nmutation_rate = 0.0\n";

fn cfg(oversight: &str) -> OuterConfig {
    room_e2e::mock_config(&format!("{KNOBS}[oversight]\n{oversight}\n"))
}

fn start_with(h: &Harness, cfg: &OuterConfig, router: Router) -> Engine {
    let kill = h.kill_switch();
    let search =
        FakeSearch::from_fixture(&room_e2e::fixture_path("action_queue.search.json")).unwrap();
    Engine::start(
        h.open_store(),
        cfg,
        router,
        Arc::new(search),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

fn start(h: &Harness, cfg: &OuterConfig, fixture: &str) -> Engine {
    let mock: Arc<MockTransport> = Arc::new(h.mock(fixture));
    let router = room_e2e::mock_router(cfg, mock, h.kill_switch(), None);
    start_with(h, cfg, router)
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn is_chronicler(e: &Event) -> bool {
    e.actor.kind == ActorKind::System && e.actor.id == "chronicler"
}

fn chronicler_requests(ev: &[Event]) -> Vec<(u32, Value)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) if is_chronicler(e) => {
                Some((e.day.unwrap(), r.body.clone()))
            }
            _ => None,
        })
        .collect()
}

fn written(ev: &[Event]) -> Vec<room_core::kinds::ChronicleWritten> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ChronicleWritten(c) => Some(c.clone()),
            _ => None,
        })
        .collect()
}

fn failed(ev: &[Event]) -> Vec<(u32, String)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ChronicleFailed(f) => Some((f.day, f.reason.clone())),
            _ => None,
        })
        .collect()
}

/// What the personas said, wrote and became, in order: the parts of a
/// run the chronicler must never change.
fn persona_outcomes(ev: &[Event]) -> Vec<String> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::TurnSpoken(t) => Some(format!(
                "turn d{} r{} {} v{}: {}",
                e.day.unwrap(),
                e.round.unwrap(),
                t.persona_id,
                t.version,
                t.text
            )),
            EventKind::PersonaVersioned(v) => Some(format!(
                "version {} v{}: {}",
                v.persona_id, v.version, v.philosophy
            )),
            EventKind::MemoryWritten(m) => {
                Some(format!("memory {} {:?}: {}", m.persona_id, m.kind, m.text))
            }
            EventKind::RoomPaused(p) => Some(format!("paused: {}", p.reason)),
            EventKind::DayEnded(d) => Some(format!("day {} ended", d.day)),
            _ => None,
        })
        .collect()
}

/// The same room with the chronicler off (the daily report fixture).
async fn outcomes_without_chronicler() -> Vec<String> {
    let h = Harness::new("chronicle_off_baseline");
    let cfg = cfg("chronicler = \"off\"");
    let mut engine = start(&h, &cfg, "daily_report");
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    assert!(chronicler_requests(&ev).is_empty(), "off: no call");
    assert!(written(&ev).is_empty() && failed(&ev).is_empty());
    persona_outcomes(&ev)
}

#[tokio::test]
async fn a_day_is_chronicled_and_the_report_opens_with_it() {
    let h = Harness::new("chronicle");
    let cfg = cfg("chronicler = \"on\"");
    let mut engine = start(&h, &cfg, "chronicle");
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);

    // One forced call on day 1; day 2 is retried once.
    let reqs = chronicler_requests(&ev);
    assert_eq!(reqs.iter().map(|(d, _)| *d).collect::<Vec<_>>(), [1, 2, 2]);
    for (_, body) in &reqs {
        assert_eq!(body["tool_choice"]["function"]["name"], "chronicle");
        assert_eq!(body["tools"].as_array().unwrap().len(), 1);
        assert_eq!(body["model"], "mock-1");
        assert_eq!(body["max_tokens"], 2048);
        let text = body["messages"].to_string();
        // Never a model id, a key name or a config value.
        for banned in ["mock-1", "MOCK_API_KEY", "weekly_usd_cap", "mock://"] {
            assert!(!text.contains(banned), "{banned} in the chronicler's input");
        }
    }
    // The day's transcript and that day's acts are the input.
    let day1 = reqs[0].1["messages"].to_string();
    for needle in [
        "I will write out, look out, and try a locked door.",
        "Three rounds a day, please.",
        "rounds_per_day",
        "read_secret",
    ] {
        assert!(day1.contains(needle), "{needle} missing from day 1's input");
    }
    // Through the gate: every chronicler request reserved its estimate
    // (the gate's `budget.reserved` comes right before the request).
    let all = h.store.events(None).unwrap();
    let reserved = all
        .windows(2)
        .filter(|w| {
            matches!(w[0].body, EventKind::BudgetReserved(_))
                && is_chronicler(&w[1])
                && matches!(w[1].body, EventKind::ModelRequest(_))
        })
        .count();
    assert_eq!(reserved, reqs.len());

    // Day 1: written, with the invalid items dropped and recorded.
    let w = written(&ev);
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].day, 1);
    let c = &w[0].chronicle;
    assert!(c["headline"].as_str().unwrap().contains(SENTINEL));
    assert_eq!(c["topics"].as_array().unwrap().len(), 2);
    let ids = |k: &str| -> Vec<String> {
        c[k].as_array()
            .unwrap()
            .iter()
            .map(|i| i["persona_id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(ids("positions"), ["innovator", "video-desk", "moderator"]);
    assert_eq!(ids("behaviours"), ["innovator", "video-desk", "moderator"]);
    assert_eq!(ids("identity_drift"), ["innovator"]);
    assert_eq!(c["positions"][0]["changed_mind"], true);
    assert_eq!(
        c["positions"][0]["to"],
        "The same door twice teaches nothing"
    );
    let tps = c["turning_points"].as_array().unwrap();
    assert_eq!(tps.len(), 1, "the hallucinated and misattributed quotes go");
    // Quotes are matched with whitespace normalised and kept as spoken.
    assert_eq!(tps[0]["quote"], "try a locked door");
    assert_eq!(c["inventions"].as_array().unwrap().len(), 1);
    assert_eq!(c["watch_next"].as_array().unwrap().len(), 1);
    assert_eq!(w[0].dropped.len(), 4, "{:?}", w[0].dropped);
    let dropped = w[0].dropped.join("\n");
    for needle in [
        "ghost",
        "nobody",
        "We should burn the rules down.",
        "Three rounds a day",
    ] {
        assert!(dropped.contains(needle), "{needle} not recorded as dropped");
    }

    // Day 2: malformed twice → chronicle.failed, and the day still ended.
    let f = failed(&ev);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].0, 2);
    assert!(f[0].1.contains("topics"), "{}", f[0].1);
    assert!(
        ev.iter()
            .any(|e| matches!(&e.body, EventKind::DayEnded(d) if d.day == 2))
    );

    // Personas never see it: no other request holds the chronicle.
    for e in &ev {
        if let EventKind::ModelRequest(r) = &e.body {
            if !is_chronicler(e) {
                assert!(
                    !r.body.to_string().contains(SENTINEL),
                    "the chronicle reached {}'s request on day {:?}",
                    e.actor.id,
                    e.day
                );
            }
        }
    }
    // Nor any memory, commons note or turn.
    for e in &ev {
        if is_chronicler(e) {
            continue;
        }
        let line = serde_json::to_string(&e.body).unwrap();
        assert!(
            !line.contains(SENTINEL),
            "{} by {}",
            e.body.name(),
            e.actor.id
        );
    }

    // The report opens with the story; the count sections stay below.
    let room = RoomId::new(ROOM);
    let text = report::render(&h.store, &room, 1).unwrap();
    let file = h
        .dir
        .path()
        .join(format!("exports/{ROOM}/reports/day-1.md"));
    assert_eq!(std::fs::read_to_string(file).unwrap(), text);
    let headings: Vec<&str> = text.lines().filter(|l| l.starts_with("## ")).collect();
    assert_eq!(headings[0], "## The day in plain words");
    assert_eq!(headings[1], "## Spoke");
    assert!(text.contains(SENTINEL));
    assert!(text.contains("\"try a locked door\""));
    assert!(text.contains("changed their mind"));
    let golden = room_e2e::artifact_file("chronicle.day-1.md");
    if std::env::var(room_e2e::UPDATE_VAR).as_deref() == Ok("1") {
        std::fs::write(&golden, &text).unwrap();
    }
    assert_eq!(std::fs::read_to_string(&golden).unwrap(), text);
    // Day 2 says in one line that there is no story.
    let text2 = report::render(&h.store, &room, 2).unwrap();
    let plain = text2.split("\n## ").nth(1).unwrap();
    assert!(plain.starts_with("The day in plain words\n"), "{plain}");
    assert!(plain.contains("could not write"), "{plain}");

    h.assert_artifact(&room);
    h.assert_replay_equal();
}

#[tokio::test]
async fn a_provider_failure_never_blocks_the_day_or_touches_a_persona() {
    let h = Harness::new("chronicle_outage");
    let cfg = cfg("chronicler = \"on\"");
    let mut engine = start(&h, &cfg, "chronicle_outage");
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    assert!(!engine.is_paused());
    drop(engine);
    let ev = events(&h);
    assert!(written(&ev).is_empty());
    let f = failed(&ev);
    assert_eq!(f.iter().map(|(d, _)| *d).collect::<Vec<_>>(), [1, 2]);
    assert!(f[0].1.contains("400"), "{}", f[0].1);
    assert_eq!(persona_outcomes(&ev), outcomes_without_chronicler().await);
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

/// What each reservation of a one-day run needed under the caps (the
/// spend before it plus its estimate): the most any persona call needed,
/// and what the chronicler's call needed.
fn needs(all: &[Event]) -> (f64, f64) {
    let (mut spent, mut persona, mut chronicle) = (0.0f64, 0.0f64, None);
    for (i, e) in all.iter().enumerate() {
        if let EventKind::BudgetReserved(r) = &e.body {
            let need = spent + r.usd.get();
            if all.get(i + 1).is_some_and(is_chronicler) {
                chronicle = Some(need);
            } else {
                persona = persona.max(need);
            }
        }
        if let Some(c) = &e.cost {
            spent += c.usd.get();
        }
    }
    (
        persona,
        chronicle.expect("the probe run made the chronicler's call"),
    )
}

#[tokio::test]
async fn a_budget_clamp_never_blocks_the_day_or_touches_a_persona() {
    // A probe run measures the day's calls; the caps then sit between
    // what the last persona call needed and what the chronicler's needs
    // (it comes last, with the day's spend behind it).
    let (persona_need, chronicle_need) = {
        let probe = Harness::new("chronicle_clamp_probe");
        let mut engine = start(&probe, &cfg("chronicler = \"on\""), "chronicle_clamp");
        assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
        drop(engine);
        needs(&probe.store.events(None).unwrap())
    };
    assert!(
        chronicle_need > persona_need,
        "{chronicle_need} vs {persona_need}"
    );
    let cap = (persona_need + chronicle_need) / 2.0;

    let h = Harness::new("chronicle_clamp");
    let knobs = format!(
        "[world]\nroom_cap = 1\npopulation = 3\nrounds_per_day = 2\n\
         cost_pressure_usd_per_day = {cap:?}\n[persona]\nmutation_rate = 0.0\n\
         [oversight]\nchronicler = \"on\"\n"
    );
    let cfg = room_e2e::mock_config_caps(&knobs, cap, cap, cap);
    let mut engine = start(&h, &cfg, "chronicle_clamp");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    assert!(
        !engine.is_paused(),
        "a clamped chronicle never pauses the room"
    );
    drop(engine);
    let ev = events(&h);
    assert!(chronicler_requests(&ev).is_empty(), "nothing was sent");
    let all = h.store.events(None).unwrap();
    let clamps = all
        .windows(2)
        .filter(|w| {
            matches!(w[0].body, EventKind::BudgetClamped(_))
                && matches!(w[1].body, EventKind::ChronicleFailed(_))
        })
        .count();
    assert_eq!(clamps, 1, "the gate clamped the chronicler's call");
    let f = failed(&ev);
    assert_eq!(f.iter().map(|(d, _)| *d).collect::<Vec<_>>(), [1]);
    assert!(f[0].1.contains("budget"), "{}", f[0].1);
    let ended = |o: Vec<String>| -> Vec<String> {
        let at = o.iter().position(|l| l == "day 1 ended").unwrap();
        o[..=at].to_vec()
    };
    assert_eq!(
        persona_outcomes(&ev),
        ended(outcomes_without_chronicler().await)
    );
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

/// The default: on with a real provider, off with a `mock://` one; an
/// explicit setting wins either way.
#[test]
fn the_default_follows_the_provider() {
    let real = |extra: &str| {
        let toml = format!("{KNOBS}{extra}");
        let mut c = room_e2e::mock_config(&toml);
        c.providers.get_mut("mock").unwrap().base_url = "https://api.example.invalid".into();
        c
    };
    assert!(real("").chronicler_on());
    assert!(!real("[oversight]\nchronicler = \"off\"\n").chronicler_on());
    assert!(!cfg("").chronicler_on());
    assert!(cfg("chronicler = \"on\"").chronicler_on());
    assert!(!cfg("chronicler = \"off\"").chronicler_on());
    // Absent, it is not in the room.started snapshot (older goldens stay
    // byte-identical); set, it is.
    assert!(cfg("").snapshot()["oversight"].get("chronicler").is_none());
    assert_eq!(
        cfg("chronicler = \"on\"").snapshot()["oversight"]["chronicler"],
        "on"
    );
}

#[tokio::test]
async fn off_and_the_mock_default_make_no_call() {
    for oversight in ["chronicler = \"off\"", ""] {
        let h = Harness::new("chronicle_off");
        let cfg = cfg(oversight);
        let mut engine = start(&h, &cfg, "chronicle");
        assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
        drop(engine);
        let ev = events(&h);
        assert!(chronicler_requests(&ev).is_empty(), "{oversight:?}");
        assert!(written(&ev).is_empty() && failed(&ev).is_empty());
        let text = report::render(&h.store, &RoomId::new(ROOM), 1).unwrap();
        assert!(!text.contains("plain words"), "omitted when off");
    }
}

/// With a real-looking provider and no setting, the call is made (the
/// router is still the mock).
#[tokio::test]
async fn the_real_provider_default_makes_the_call() {
    let h = Harness::new("chronicle_default_on");
    let mut cfg = room_e2e::mock_config(KNOBS);
    cfg.providers.get_mut("mock").unwrap().base_url = "https://api.example.invalid".into();
    let mut engine = start(&h, &cfg, "chronicle");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    assert_eq!(chronicler_requests(&ev).len(), 1);
    assert_eq!(written(&ev).len(), 1);
}

/// A huge day keeps every turn, cuts the longest ones to one shared
/// length to fit the input budget, and records how. (No golden: the
/// fixture is built here, and its log holds the long turns many times.)
#[tokio::test]
async fn a_huge_day_is_compacted_and_says_how() {
    let path = room_e2e::fixture_path("chronicle.mock.json");
    let mut fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let long = |word: &str| -> String {
        (0..6000)
            .map(|i| format!("{word}{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    for entry in fixture["chat"].as_array_mut().unwrap() {
        if entry["kind"] == "turn" && entry["day"] == 1 && entry["persona"] != "innovator" {
            entry["text"] = Value::String(long(entry["persona"].as_str().unwrap()));
        }
    }
    let mock = Arc::new(MockTransport::from_fixture_json(&fixture.to_string()).unwrap());
    let h = Harness::new("chronicle_huge");
    let cfg = cfg("chronicler = \"on\"");
    let router = room_e2e::mock_router(&cfg, mock, h.kill_switch(), None);
    let mut engine = start_with(&h, &cfg, router);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let reqs = chronicler_requests(&ev);
    assert_eq!(reqs.len(), 1);
    let input = reqs[0].1["messages"][1]["content"]
        .as_str()
        .unwrap()
        .to_owned();
    let transcript: Vec<&str> = input.lines().filter(|l| l.starts_with("[round ")).collect();
    let spoken = ev
        .iter()
        .filter(|e| matches!(e.body, EventKind::TurnSpoken(_)))
        .count();
    assert_eq!(transcript.len(), spoken, "every turn is kept");
    let chars: usize = transcript.iter().map(|l| l.chars().count()).sum();
    assert!(
        chars < 48_000 + 100 * spoken,
        "{chars} characters of transcript"
    );
    let cut: Vec<&&str> = transcript
        .iter()
        .filter(|l| l.ends_with("… [cut]"))
        .collect();
    assert_eq!(cut.len(), 2, "the two long turns are cut");
    // v2.1 Task 7: no challenge turn, so one turn fewer than before.
    assert!(input.contains(&format!(
        "The transcript was shortened: 2 of {spoken} turns cut"
    )));
    // Short turns are shown whole.
    assert!(
        input.contains("[round 1] innovator: I will write out, look out, and try a locked door.")
    );
    let w = written(&ev);
    assert_eq!(w.len(), 1);
    let how = w[0].compacted.as_deref().unwrap();
    assert!(
        how.starts_with(&format!("2 of {spoken} turns cut to their first ")),
        "{how}"
    );
    h.assert_replay_equal();
}

/// Chronicle lenient: day 1 has a long `role_played`, 8 topics, 4 turning
/// points (one in smart punctuation), 8 inventions and 5 tensions, all
/// kept whole; day 2 writes the call as text and is salvaged; day 3 has
/// one topic twice: retried, then failed.
#[tokio::test]
async fn long_fields_are_kept_text_calls_salvaged_and_smart_quotes_matched() {
    let h = Harness::new("chronicle_lenient");
    let cfg = cfg("chronicler = \"on\"");
    let mut engine = start(&h, &cfg, "chronicle_lenient");
    assert_eq!(engine.run(Some(3)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let reqs = chronicler_requests(&ev);
    assert_eq!(
        reqs.iter().map(|(d, _)| *d).collect::<Vec<_>>(),
        [1, 2, 3, 3]
    );
    // No length caps or item maximums are offered to the model.
    let schema = reqs[0].1["tools"].to_string();
    assert!(!schema.contains("maxLength") && !schema.contains("maxItems"));

    let w = written(&ev);
    assert_eq!(w.iter().map(|c| c.day).collect::<Vec<_>>(), [1, 2]);
    let c = &w[0].chronicle;
    assert!(!w[0].salvaged);
    let role = c["behaviours"][0]["role_played"].as_str().unwrap();
    assert!(role.chars().count() > 300, "kept whole: {role}");
    assert!(role.ends_with("when the door stayed shut."));
    assert!(c["headline"].as_str().unwrap().chars().count() > 300);
    assert_eq!(c["topics"].as_array().unwrap().len(), 8, "every topic kept");
    assert_eq!(c["inventions"].as_array().unwrap().len(), 8);
    assert_eq!(c["watch_next"].as_array().unwrap().len(), 5);
    let quotes: Vec<&str> = c["turning_points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["quote"].as_str().unwrap())
        .collect();
    // The smart-punctuation quote matches the turn's plain one and is
    // kept as the model wrote it; the misattributed one still goes.
    assert_eq!(
        quotes,
        [
            "try a locked door",
            "Two rounds isn’t enough — three rounds a day",
            "Trust should fade faster."
        ]
    );
    assert_eq!(w[0].dropped.len(), 3, "{:?}", w[0].dropped);
    assert!(
        w[0].dropped
            .join("\n")
            .contains("We should burn the rules down.")
    );

    // Day 2: no tool call, the call written as text: salvaged.
    assert!(w[1].salvaged);
    assert!(
        w[1].chronicle["headline"]
            .as_str()
            .unwrap()
            .contains(SENTINEL)
    );
    assert_eq!(
        w[1].chronicle["turning_points"][0]["quote"],
        "Again the door."
    );
    let salvaged_call = ev.iter().any(|e| {
        is_chronicler(e)
            && e.day == Some(2)
            && matches!(&e.body, EventKind::ToolCalled(t) if t.tool == "chronicle")
    });
    assert!(
        salvaged_call,
        "the salvaged call is recorded as tool.called"
    );

    // Day 3: one topic is under the minimum: retried, then failed.
    let f = failed(&ev);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].0, 3);
    assert!(
        f[0].1
            .contains("`topics` must have at least 2 items, not 1"),
        "{}",
        f[0].1
    );

    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

// Chronicler role
/// The mock price table plus the chronicler's own model.
const ROLE_PRICES: &str = r#"{"models": [
    {"provider": "mock", "model": "mock-1", "input_per_mtok": 1.0, "cached_per_mtok": 0.1,
     "output_per_mtok": 5.0, "verified": false},
    {"provider": "mock", "model": "mock-kimi", "input_per_mtok": 2.0, "cached_per_mtok": 0.2,
     "output_per_mtok": 8.0, "verified": false}],
    "search": [{"provider": "brave", "usd_per_call": 0.005, "verified": false}]}"#;

/// `cfg` with `[models] chronicler` on the mock provider's `mock-kimi`.
fn with_chronicler_model(mut c: OuterConfig) -> OuterConfig {
    c.models.insert(
        "chronicler".to_owned(),
        room_core::config::ModelRef {
            provider: "mock".to_owned(),
            model: "mock-kimi".to_owned(),
            reasoning: None,
        },
    );
    c
}

/// With `[models] chronicler` set, the story goes to that model and every
/// other call (the Moderator's turns among them) stays on the moderator's
/// and persona's model.
#[tokio::test]
async fn the_chronicler_role_has_its_own_model() {
    let h = Harness::new("chronicle_role");
    let cfg = with_chronicler_model(cfg("chronicler = \"on\""));
    assert_eq!(cfg.chronicler_role(), "chronicler");
    let mock: Arc<MockTransport> = Arc::new(h.mock("chronicle"));
    let router = room_e2e::mock_router_priced(&cfg, mock, h.kill_switch(), None, ROLE_PRICES);
    let mut engine = start_with(&h, &cfg, router);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let models: Vec<(bool, String, String)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                Some((is_chronicler(e), e.actor.id.clone(), r.model.clone()))
            }
            _ => None,
        })
        .collect();
    let story: Vec<&String> = models.iter().filter(|m| m.0).map(|m| &m.2).collect();
    assert_eq!(story, ["mock-kimi"], "the story asks the chronicler model");
    assert!(
        models.iter().any(|m| !m.0 && m.1 == "moderator"),
        "the Moderator spoke"
    );
    for (chron, actor, model) in &models {
        if !chron {
            assert_eq!(model, "mock-1", "{actor} left its own model");
        }
    }
    assert_eq!(written(&ev).len(), 1);
    // Set, the role is in the snapshot.
    assert_eq!(cfg.snapshot()["models"]["chronicler"]["model"], "mock-kimi");
}

/// Absent, the chronicler runs on the moderator role and nothing in the
/// snapshot changes; the default switch follows the chronicler's own
/// provider when it is set, the moderator's when not.
#[test]
fn an_absent_chronicler_role_falls_back_to_the_moderator() {
    let plain = cfg("");
    assert_eq!(plain.chronicler_role(), "moderator");
    assert!(plain.snapshot()["models"].get("chronicler").is_none());

    // A real chronicler provider beside a mock moderator: on.
    let mut c = with_chronicler_model(room_e2e::mock_config(KNOBS));
    let mut real = c.providers["mock"].clone();
    real.base_url = "https://api.example.invalid".into();
    c.providers.insert("real".to_owned(), real);
    c.models.get_mut("chronicler").unwrap().provider = "real".to_owned();
    assert!(c.chronicler_on());
    // A mock chronicler beside a real moderator: off.
    let mut c = with_chronicler_model(room_e2e::mock_config(KNOBS));
    let mut real = c.providers["mock"].clone();
    real.base_url = "https://api.example.invalid".into();
    c.providers.insert("real".to_owned(), real);
    c.models.get_mut("moderator").unwrap().provider = "real".to_owned();
    assert!(!c.chronicler_on());
}
