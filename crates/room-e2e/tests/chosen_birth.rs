//! v2 Task 5 (design v2 §5.7, §6; D54): chosen parenthood. Two personas
//! with a relationship may each name the other in their end-of-day
//! reflection (`want_child_with {persona_id, reason}`); a mutual wish on
//! the same sim day gives a child of the two, and nobody is retired.
//!
//! The room: four personas (innovator, moderator, video-desk, translator;
//! rng seed 7), one round a day, `mutation_rate = 0`.
//!
//! Ways it can fail, each covered below:
//! - The option is a tool (so personas born before v2 lack it) or is not
//!   stated in the reflect prompt; the prompt does not show the persona's
//!   own respect and warmth toward each persona it could name.
//! - A wish naming a stranger (no relationship memory), itself, a retired
//!   or unknown persona is recorded as `child.wished`, or fails the
//!   reflection instead of being refused alone.
//! - A number gates the wish: two rivals (negative warmth on both sides)
//!   cannot have a child.
//! - A one-sided wish has an effect; a mutual wish gives no child, gives
//!   two, retires someone, or a child without `origin: chosen` and both
//!   parents; the child is not a blend plus mutation, or its gene does not
//!   come from a parent.
//! - Two mutual pairs on one day give two children.
//! - A chosen birth takes the room past `population_max`, the rule is not
//!   seeded, not votable, or not inside D8's 2–32.
//! - A blend that fails, is clamped, or is blocked by a halt still gives a
//!   child; a halt is recorded as a lapse; a lapse is not recorded.
//! - A chosen child is not an ordinary persona (no turns, no reflection,
//!   no vitality, so never subject to stagnation or later births).
//! - The daily report or the lineage export hides the chosen birth.
//! - Live projections differ from their replay.
//!
//! The bond rule (2026-11-06) is made permissive here ([`PERMISSIVE`]);
//! `bond_rule.rs` tests it. A room resumed from before the rule runs under
//! its defaults.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, Event, read_jsonl};
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{
    BirthKind, BirthOrigin, ChildWishLapsed, ChildWished, EventKind, ModelOrigin, Mutation,
    PersonaBorn, PersonaRetired,
};
use room_e2e::{Harness, NoSearch};
use room_engine::birth;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, EngineError, RoomSetup};
use room_engine::personas::load_seeds;
use room_llm::MockTransport;
use serde_json::{Value, json};

const ROOM: &str = "room-chosen";

const POOL: &str = "[models.pool]\nentries = [\n  \
     { provider = \"mock\", model = \"mock-a\", weight = 1 },\n  \
     { provider = \"mock\", model = \"mock-b\", weight = 1 },\n]\n";

const PRICES: &str = r#"{"models": [
    {"provider": "mock", "model": "mock-1", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false},
    {"provider": "mock", "model": "mock-a", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false},
    {"provider": "mock", "model": "mock-b", "input_per_mtok": 2.0, "cached_per_mtok": 0.2, "output_per_mtok": 10.0, "verified": false}],
    "search": [{"provider": "brave", "usd_per_call": 0.005, "verified": false}]}"#;

/// The bond rule (2026-11-06), made permissive: these scenarios are about
/// chosen births themselves, not about a grown bond (`bond_rule.rs`).
/// `bond_days = 1` unless `persona` sets it.
const PERMISSIVE: &str = "bond_min = -1.0\nparent_cooldown_days = 0\n";

/// The room's knobs: `world` and `persona` lines go into those tables,
/// `extra` after them.
fn knobs(world: &str, persona: &str, extra: &str) -> String {
    let days = if persona.contains("bond_days") {
        ""
    } else {
        "bond_days = 1\n"
    };
    format!(
        "[world]\npopulation = 4\nrounds_per_day = 1\n{world}\
         [persona]\nmutation_rate = 0.0\n{PERMISSIVE}{days}{persona}{extra}"
    )
}

fn cfg(extra: &str) -> OuterConfig {
    room_e2e::mock_config(&knobs("", "", extra))
}

fn start(h: &Harness, cfg: &OuterConfig, mock: Arc<MockTransport>) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router_priced(cfg, mock, kill.clone(), None, PRICES);
    Engine::start(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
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

/// Runs `days` days of `fixture` in a fresh room.
async fn run(h: &Harness, cfg: &OuterConfig, fixture: &str, days: u32) {
    let mut engine = start(h, cfg, Arc::new(h.mock(fixture)));
    assert_eq!(engine.run(Some(days)).await.unwrap(), DayOutcome::Completed);
}

fn events_of(h: &Harness, room: &str) -> Vec<Event> {
    h.store.session_events(&SessionId::new(room)).unwrap()
}

fn events(h: &Harness) -> Vec<Event> {
    events_of(h, ROOM)
}

fn wished(ev: &[Event]) -> Vec<(u32, ChildWished)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ChildWished(w) => Some((e.day.unwrap(), w.clone())),
            _ => None,
        })
        .collect()
}

fn wish_pairs(ev: &[Event]) -> Vec<(String, String)> {
    wished(ev)
        .into_iter()
        .map(|(_, w)| (w.persona_id.to_string(), w.with.to_string()))
        .collect()
}

fn lapsed(ev: &[Event]) -> Vec<ChildWishLapsed> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ChildWishLapsed(l) => Some(l.clone()),
            _ => None,
        })
        .collect()
}

/// Every `persona.born` after the day-1 cast (day > 0).
fn births(ev: &[Event]) -> Vec<(Event, PersonaBorn)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaBorn(b) if e.day.is_some_and(|d| d > 0) => {
                Some((e.clone(), b.clone()))
            }
            _ => None,
        })
        .collect()
}

fn chosen_births(ev: &[Event]) -> Vec<(Event, PersonaBorn)> {
    births(ev)
        .into_iter()
        .filter(|(_, b)| b.origin == Some(BirthOrigin::Chosen))
        .collect()
}

fn retirements(ev: &[Event]) -> usize {
    ev.iter()
        .filter(|e| matches!(e.body, EventKind::PersonaRetired(_)))
        .count()
}

fn living(h: &Harness, room: &str) -> Vec<String> {
    h.store
        .living_personas(&RoomId::new(room))
        .unwrap()
        .into_iter()
        .map(|p| p.persona_id.to_string())
        .collect()
}

/// The `tool.result` of `persona`'s accepted reflect call on `day`.
fn reflect_result(ev: &[Event], persona: &str, day: u32) -> Value {
    let call = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ToolCalled(c)
                if c.tool == "reflect" && e.actor.id == persona && e.day == Some(day) =>
            {
                Some(c.call_id.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no reflect call of {persona} on day {day}"));
    ev.iter()
        .find_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.call_id == call => Some(r.result.clone()),
            _ => None,
        })
        .unwrap()
}

/// The system and user prompts of `persona`'s reflection on `day`.
fn reflect_prompt(ev: &[Event], persona: &str, day: u32) -> (String, String) {
    ev.iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r)
                if e.actor.id == persona
                    && e.day == Some(day)
                    && r.body["tool_choice"]["function"]["name"] == "reflect" =>
            {
                Some((
                    r.body["messages"][0]["content"]
                        .as_str()
                        .unwrap()
                        .to_owned(),
                    r.body["messages"][1]["content"]
                        .as_str()
                        .unwrap()
                        .to_owned(),
                ))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no reflect request of {persona} on day {day}"))
}

fn report(h: &Harness, room: &str, day: u32) -> String {
    std::fs::read_to_string(
        h.dir
            .path()
            .join(format!("exports/{room}/reports/day-{day}.md")),
    )
    .unwrap()
}

/// Appends a `child.wished` straight to the log, as the reflection would.
fn wish(engine: &mut Engine, from: &str, with: &str) {
    let body = EventKind::ChildWished(ChildWished {
        persona_id: PersonaId::new(from),
        with: PersonaId::new(with),
        reason: "test".into(),
        coins: None,
    });
    engine
        .append(engine.event_now(Actor::persona(from, 1), body))
        .unwrap();
}

// Bond rule (2026-11-06)
/// Appends a warm, respectful relationship memory of `from` about `about`
/// straight to the log, so a pair wished by [`wish`] has a bond to read.
fn view(engine: &mut Engine, from: &str, about: &str) {
    use room_core::id::MemoryId;
    use room_core::json::Finite;
    use room_core::kinds::{MemoryKind, MemoryWritten};
    let body = EventKind::MemoryWritten(MemoryWritten {
        memory_id: MemoryId::new(format!("mem_view_{from}")),
        persona_id: PersonaId::new(from),
        kind: MemoryKind::Relationship,
        text: format!("I know {about}."),
        importance: 5,
        day: engine.day,
        links: vec![],
        source_ids: vec![],
        evidence: vec![],
        about_persona_id: Some(PersonaId::new(about)),
        respect: Some(Finite::new(0.5).unwrap()),
        warmth: Some(Finite::new(0.5).unwrap()),
    });
    engine
        .append(engine.event_now(Actor::persona(from, 1), body))
        .unwrap();
}

#[tokio::test]
async fn mutual_wish_gives_a_child() {
    let h = Harness::new("chosen_birth");
    let cfg = cfg(POOL);
    run(&h, &cfg, "chosen_birth", 1).await;
    let ev = events(&h);

    // Both wishes recorded, by the persona, caused by its reflect call.
    assert_eq!(
        wish_pairs(&ev),
        [
            ("innovator".into(), "video-desk".into()),
            ("video-desk".into(), "innovator".into())
        ]
    );
    let first_wish = ev
        .iter()
        .find(|e| matches!(e.body, EventKind::ChildWished(_)))
        .unwrap();
    assert_eq!(first_wish.actor.id, "innovator");
    let caused = first_wish.caused_by.as_ref().unwrap();
    assert!(
        ev.iter()
            .any(|e| &e.id == caused && e.body.name() == "tool.called")
    );
    assert_eq!(
        reflect_result(&ev, "innovator", 1)["child_wished"],
        "video-desk"
    );

    // One child of the two, chosen, a blend plus the usual mutation, and
    // nobody retired.
    let born = chosen_births(&ev);
    assert_eq!(born.len(), 1);
    let (born_ev, b) = &born[0];
    assert_eq!(b.birth_kind, BirthKind::Child);
    assert_eq!(
        b.parents,
        [PersonaId::new("innovator"), PersonaId::new("video-desk")]
    );
    assert_eq!(b.generation, 1);
    assert_eq!(born_ev.day, Some(1));
    let second_wish = ev
        .iter()
        .rfind(|e| matches!(e.body, EventKind::ChildWished(_)))
        .unwrap();
    assert_eq!(born_ev.caused_by.as_ref(), Some(&second_wish.id));
    assert_eq!(births(&ev).len(), 1, "no other birth");
    assert_eq!(retirements(&ev), 0, "nobody is retired for it");
    assert!(lapsed(&ev).is_empty());
    // The gene is one parent's.
    let gene = b.model.clone().expect("a pooled child has a gene");
    match b.model_origin.as_ref().unwrap() {
        ModelOrigin::Inherited { parent } => {
            let pg = h
                .store
                .persona_gene(&RoomId::new(ROOM), parent)
                .unwrap()
                .unwrap();
            assert_eq!(pg, gene);
            assert!(b.parents.contains(parent));
        }
        ModelOrigin::Mutated => {}
        other => panic!("{other:?}"),
    }
    let versions: Vec<(u32, Mutation, String)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaVersioned(v) if v.persona_id == b.persona_id => {
                Some((v.version, v.mutation.clone(), v.provenance.by.via.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(versions.len(), 2, "{versions:?}");
    assert_eq!(versions[0].1, Mutation::Blend);
    assert_eq!(versions[0].2, birth::CHOSEN_VIA);
    assert!(matches!(versions[1].1, Mutation::Random { .. }));
    // The blend was asked for a child its parents chose.
    let blend_req = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r) if r.body["tool_choice"]["function"]["name"] == "blend" => {
                Some(r.body["messages"].to_string())
            }
            _ => None,
        })
        .unwrap();
    assert!(blend_req.contains("chose to have a child together"));
    assert_eq!(living(&h, ROOM).len(), 5);

    // The report and the lineage say so.
    let day1 = report(&h, ROOM, 1);
    let line = format!(
        "Chosen births: 1 (innovator + video-desk → {})",
        b.persona_id
    );
    assert!(day1.contains(&line), "{day1}");
    let lineage = room_engine::export::lineage_json(&h.store, &RoomId::new(ROOM)).unwrap();
    let entries = lineage.as_array().unwrap();
    let child = entries
        .iter()
        .find(|e| e["persona_id"] == b.persona_id.as_str())
        .unwrap();
    assert_eq!(child["origin"], "chosen");
    assert!(
        entries
            .iter()
            .filter(|e| e["persona_id"] != b.persona_id.as_str())
            .all(|e| e.get("origin").is_none())
    );
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn one_sided_wish_is_recorded_only() {
    let h = Harness::new("chosen_one_sided");
    run(&h, &cfg(""), "chosen_wishes", 1).await;
    let ev = events(&h);
    // innovator → video-desk is valid and recorded; video-desk never
    // answers, so nothing happens.
    assert_eq!(wish_pairs(&ev), [("innovator".into(), "video-desk".into())]);
    assert!(births(&ev).is_empty());
    assert!(lapsed(&ev).is_empty(), "a one-sided wish is not a lapse");
    assert_eq!(retirements(&ev), 0);
    assert_eq!(living(&h, ROOM).len(), 4);
    assert!(!report(&h, ROOM, 1).contains("Chosen"));
    h.assert_replay_equal();
}

#[tokio::test]
async fn one_chosen_birth_per_day() {
    let h = Harness::new("chosen_two_pairs");
    run(&h, &cfg(""), "chosen_two_pairs", 1).await;
    let ev = events(&h);
    assert_eq!(wished(&ev).len(), 4);
    let born = chosen_births(&ev);
    assert_eq!(born.len(), 1, "at most one chosen birth a day");
    // The pair whose consent became mutual first is born; the other lapses.
    let first_pair = {
        let mut seen: Vec<(String, String)> = vec![];
        let mut out = None;
        for (a, b) in wish_pairs(&ev) {
            if out.is_none() && seen.contains(&(b.clone(), a.clone())) {
                out = Some((b.clone(), a.clone()));
            }
            seen.push((a, b));
        }
        out.unwrap()
    };
    let parents: Vec<String> = born[0].1.parents.iter().map(|p| p.to_string()).collect();
    assert_eq!(parents, [first_pair.0.clone(), first_pair.1.clone()]);
    let l = lapsed(&ev);
    assert_eq!(l.len(), 1);
    assert!(
        l[0].reason.starts_with(birth::LAPSE_ONE_A_DAY),
        "{}",
        l[0].reason
    );
    let other = [l[0].a.to_string(), l[0].b.to_string()];
    assert!(!other.contains(&first_pair.0) && !other.contains(&first_pair.1));
    assert_eq!(retirements(&ev), 0);
    assert!(report(&h, ROOM, 1).contains("Chosen wishes lapsed: 1"));
    h.assert_replay_equal();
}

#[tokio::test]
async fn full_population_lapses_the_wish() {
    // `population_max` = population: the room is full, the wish lapses.
    let h = Harness::new("chosen_full");
    let full = room_e2e::mock_config(&knobs("population_max = 4\n", "", ""));
    run(&h, &full, "chosen_birth", 1).await;
    let ev = events(&h);
    assert_eq!(wished(&ev).len(), 2);
    assert!(births(&ev).is_empty());
    let l = lapsed(&ev);
    assert_eq!(l.len(), 1);
    assert_eq!(
        (l[0].a.as_str(), l[0].b.as_str()),
        ("innovator", "video-desk")
    );
    assert_eq!(
        l[0].reason,
        format!("{}: 4 living of population_max 4", birth::LAPSE_FULL)
    );
    assert_eq!(living(&h, ROOM).len(), 4, "never past population_max");
    assert!(
        report(&h, ROOM, 1)
            .contains("Chosen wishes lapsed: 1 (innovator + video-desk: population full")
    );
    h.assert_replay_equal();

    // The default is population + 2, seeded as a votable sandbox rule.
    let h = Harness::new("chosen_full_default");
    let engine = start(&h, &cfg(""), Arc::new(h.mock("chosen_birth")));
    let (_, v) = h
        .store
        .current_rule(&RoomId::new(ROOM), "population_max")
        .unwrap()
        .expect("population_max is seeded");
    assert_eq!(v, json!(6));
    drop(engine);
    // Votable, and always inside D8's 2–32.
    use room_engine::rules::validate_patch;
    assert_eq!(
        validate_patch("population_max", &json!({"value": 8})).unwrap(),
        json!(8)
    );
    for bad in [json!(1), json!(33), json!("six")] {
        assert!(validate_patch("population_max", &json!({ "value": bad })).is_err());
    }
    for bad in ["1", "40"] {
        let toml = knobs(&format!("population_max = {bad}\n"), "", "");
        assert!(
            std::panic::catch_unwind(|| room_e2e::mock_config(&toml)).is_err(),
            "population_max = {bad} is refused"
        );
    }

    // Blocked: a parent retired before the end of the day.
    let h = Harness::new("chosen_parent_gone");
    let mut engine = start(&h, &cfg(""), Arc::new(h.mock("chosen_birth")));
    wish(&mut engine, "innovator", "video-desk");
    wish(&mut engine, "video-desk", "innovator");
    let body = EventKind::PersonaRetired(PersonaRetired {
        persona_id: PersonaId::new("video-desk"),
        reason: "test".into(),
        day: 1,
    });
    engine
        .append(engine.event_now(Actor::system("test"), body))
        .unwrap();
    assert_eq!(birth::chosen(&mut engine).await.unwrap(), None);
    // Settled: a second pass records nothing more.
    assert_eq!(birth::chosen(&mut engine).await.unwrap(), None);
    drop(engine);
    let l = lapsed(&events(&h));
    assert_eq!(l.len(), 1);
    assert!(
        l[0].reason.starts_with(birth::LAPSE_GONE),
        "{}",
        l[0].reason
    );
    h.assert_replay_equal();
}

#[tokio::test]
async fn blend_failure_lapses_the_wish() {
    // (1) No valid blend after one retry: no child, the wish lapses.
    let h = Harness::new("chosen_blend_fail");
    run(&h, &cfg(""), "chosen_blend_fail", 1).await;
    let ev = events(&h);
    assert_eq!(wished(&ev).len(), 2);
    assert!(births(&ev).is_empty());
    let l = lapsed(&ev);
    assert_eq!(l.len(), 1);
    assert!(
        l[0].reason.starts_with(birth::LAPSE_BLEND_FAILED),
        "{}",
        l[0].reason
    );
    h.assert_replay_equal();

    // (2) The blend call itself is clamped: no child, the wish lapses
    // (`blend clamped`), and the room pauses as always.
    let h = Harness::new("chosen_blend_clamped");
    let capped =
        room_e2e::mock_config_capped(&knobs("cost_pressure_usd_per_day = 0.005\n", "", ""), 0.005);
    let mut engine = start(&h, &capped, Arc::new(h.mock("chosen_birth")));
    view(&mut engine, "innovator", "video-desk");
    view(&mut engine, "video-desk", "innovator");
    wish(&mut engine, "innovator", "video-desk");
    wish(&mut engine, "video-desk", "innovator");
    let err = birth::chosen(&mut engine).await.unwrap_err();
    assert!(matches!(err, EngineError::Paused { .. }), "{err:?}");
    assert!(engine.budget_hold().is_some() && !engine.is_halted());
    drop(engine);
    let ev = events(&h);
    assert!(births(&ev).is_empty());
    assert!(
        ev.iter()
            .any(|e| matches!(e.body, EventKind::BudgetClamped(_)))
    );
    let l = lapsed(&ev);
    assert_eq!(l.len(), 1);
    assert!(
        l[0].reason.starts_with(birth::LAPSE_BLEND_CLAMPED),
        "{}",
        l[0].reason
    );
    h.assert_replay_equal();

    // (3) A halt is not a clamp: no blend is tried, no child, no lapse
    // (the wish stays open for a resumed tick), and the room stops.
    let h = Harness::new("chosen_blend_halted");
    let mock = Arc::new(h.mock("chosen_birth"));
    let mut engine = start(&h, &cfg(""), mock.clone());
    wish(&mut engine, "innovator", "video-desk");
    wish(&mut engine, "video-desk", "innovator");
    let halt: room_engine::engine::Halt = Arc::new(std::sync::OnceLock::new());
    engine.set_halt(halt.clone());
    halt.set(RoomId::new("room-other")).unwrap();
    let calls = mock.calls();
    let err = birth::chosen(&mut engine).await.unwrap_err();
    assert!(matches!(err, EngineError::Paused { .. }), "{err:?}");
    assert!(engine.is_halted());
    assert_eq!(mock.calls(), calls, "no blend call");
    drop(engine);
    let ev = events(&h);
    assert!(births(&ev).is_empty());
    assert!(lapsed(&ev).is_empty(), "a halt is not a lapse");
    h.assert_replay_equal();
}

#[tokio::test]
async fn wish_needs_a_relationship() {
    let h = Harness::new("chosen_wish_refused");
    run(&h, &cfg(""), "chosen_wishes", 1).await;
    let ev = events(&h);
    // translator names innovator with no relationship memory about it;
    // moderator names itself. Both refused, neither recorded as a wish,
    // and both reflections are kept.
    let names: Vec<String> = wished(&ev)
        .into_iter()
        .map(|(_, w)| w.persona_id.to_string())
        .collect();
    assert_eq!(names, ["innovator"]);
    let t = reflect_result(&ev, "translator", 1);
    assert!(
        t["child_wish_refused"]
            .as_str()
            .unwrap()
            .contains("no relationship view of innovator"),
        "{t}"
    );
    assert_eq!(t["memory_ids"].as_array().unwrap().len(), 3);
    let m = reflect_result(&ev, "moderator", 1);
    assert!(
        m["child_wish_refused"]
            .as_str()
            .unwrap()
            .contains("named yourself"),
        "{m}"
    );
    assert_eq!(m["memory_ids"].as_array().unwrap().len(), 3);
    assert!(
        ev.iter()
            .all(|e| !matches!(e.body, EventKind::ReflectionFailed(_))),
        "a refused wish never fails the reflection"
    );
    // The prompt: no view yet, so nobody to name.
    let (system, user) = reflect_prompt(&ev, "translator", 1);
    assert!(system.contains("want_child_with"), "{system}");
    assert!(user.contains("no relationship view of anyone"), "{user}");
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn feelings_shown_in_reflection_but_no_threshold() {
    let h = Harness::new("chosen_feelings");
    run(&h, &cfg(""), "chosen_feelings", 2).await;
    let ev = events(&h);
    // Day 2's prompt shows each its own latest numbers toward the other.
    let (_, inno) = reflect_prompt(&ev, "innovator", 2);
    assert!(
        inno.contains("- video-desk (") && inno.contains("respect 0.60, warmth -0.40"),
        "{inno}"
    );
    let (_, vd) = reflect_prompt(&ev, "video-desk", 2);
    assert!(vd.contains("respect 0.30, warmth -0.70"), "{vd}");
    // Others it holds no view of are not offered.
    assert!(!inno.contains("- translator ("), "{inno}");
    // Rivals, both warmth < 0: the child is still born.
    let born = chosen_births(&ev);
    assert_eq!(born.len(), 1);
    assert_eq!(born[0].0.day, Some(2));
    assert!(lapsed(&ev).is_empty());
    h.assert_replay_equal();
}

fn v1_dir() -> PathBuf {
    room_e2e::fixture_path("v1_day_one")
}

fn v1_copy(dir: &Path) -> PathBuf {
    let path = dir.join("v1.db");
    std::fs::copy(v1_dir().join("room.db"), &path).unwrap();
    path
}

#[tokio::test]
async fn pre_v2_personas_can_wish() {
    // The v1 fixture (room-v1: innovator, moderator, translator living,
    // video-desk retired; no `population_max` rule) resumes on day 2. Two
    // personas born under v1 name each other.
    const V1_ROOM: &str = "room-v1";
    let tmp = tempfile::tempdir().unwrap();
    let v1 = v1_copy(tmp.path());
    let old = read_jsonl(&std::fs::read(v1_dir().join("events.jsonl")).unwrap()).unwrap();
    let h = Harness::migrated("chosen_pre_v2", &v1, &old);
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(room_e2e::V1_FIXTURE_KNOBS));
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("chosen_pre_v2")), kill.clone(), None);
    let mut engine = Engine::resume(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(V1_ROOM),
    )
    .unwrap();
    assert!(
        h.store
            .current_rule(&RoomId::new(V1_ROOM), "population_max")
            .unwrap()
            .is_none()
    );
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events_of(&h, V1_ROOM);
    let day2: Vec<(String, String)> = wished(&ev)
        .into_iter()
        .filter(|(d, _)| *d == 2)
        .map(|(_, w)| (w.persona_id.to_string(), w.with.to_string()))
        .collect();
    assert_eq!(
        day2,
        [
            ("innovator".into(), "translator".into()),
            ("translator".into(), "innovator".into())
        ]
    );
    // A retired persona cannot be named.
    let m = reflect_result(&ev, "moderator", 2);
    assert!(
        m["child_wish_refused"]
            .as_str()
            .unwrap()
            .contains("not a living persona"),
        "{m}"
    );
    // Bond rule (2026-11-06): a room started before the rule resumes under
    // its defaults (its snapshot holds no bond knobs). The two wrote their
    // first, lukewarm views of each other today, so the wish lapses and the
    // refill (video-desk's replacement) leaves 4 living.
    assert!(chosen_births(&ev).is_empty());
    let l = lapsed(&ev);
    assert_eq!(l.len(), 1);
    assert_eq!(
        (l[0].a.as_str(), l[0].b.as_str()),
        ("innovator", "translator")
    );
    assert!(
        l[0].reason.starts_with(birth::LAPSE_BOND),
        "{}",
        l[0].reason
    );
    assert_eq!(living(&h, V1_ROOM).len(), 4);
    h.assert_replay_equal();
}

#[tokio::test]
async fn chosen_child_is_an_ordinary_persona() {
    let h = Harness::new("chosen_child_ordinary");
    let cfg = room_e2e::mock_config(&knobs("", "stagnation_days = 2\n", ""));
    run(&h, &cfg, "chosen_birth", 3).await;
    let ev = events(&h);
    let born = chosen_births(&ev);
    assert_eq!(born.len(), 1, "day 1 only: the wishes were day 1's");
    let child = born[0].1.persona_id.clone();
    // It speaks, reflects (offered the same option), and gets vitality
    // rows, so stagnation and later births see it like anyone else.
    let spoke = ev.iter().any(|e| {
        matches!(&e.body, EventKind::TurnSpoken(t) if t.persona_id == child) && e.day == Some(2)
    });
    assert!(spoke, "the child speaks on day 2");
    let (system, _) = reflect_prompt(&ev, child.as_str(), 2);
    assert!(system.contains("want_child_with"));
    let vit: Vec<u32> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::VitalityComputed(v) if v.persona_id == child => e.day,
            _ => None,
        })
        .collect();
    assert_eq!(vit, [2, 3]);
    let nominated = ev
        .iter()
        .any(|e| matches!(&e.body, EventKind::StagnationNominated(n) if n.persona_id == child));
    let stuck = h
        .store
        .vitality_window(&RoomId::new(ROOM), &child, 2, 3)
        .unwrap()
        .iter()
        .all(|r| r.rewrite_delta < 0.05 && r.memory_novelty < 1.0); // v2 Task 6 (V-R12)
    assert_eq!(nominated, stuck, "the numeric rule judges it like anyone");
    h.assert_replay_equal();
}

// Fix round 1 (ruling V-R13): kin never have a chosen child.
#[tokio::test]
async fn kin_wish_is_refused() {
    // Day 1: innovator + video-desk → persona_0001. Day 2: innovator +
    // translator → persona_0002 (half-sibling of persona_0001); the child
    // names its parent innovator, and its parent video-desk names it. Day
    // 3: the half-siblings name each other.
    let h = Harness::new("chosen_kin");
    // Bond rule: day 2's views carry warmth but no respect, so no day can
    // count; `bond_days = 0` drops the day count (the latest view still
    // has to be warm enough).
    let kin_cfg = room_e2e::mock_config(&knobs("", "bond_days = 0\n", ""));
    run(&h, &kin_cfg, "chosen_kin", 3).await;
    let ev = events(&h);
    let born: Vec<(Option<u32>, Vec<String>)> = chosen_births(&ev)
        .into_iter()
        .map(|(e, b)| (e.day, b.parents.iter().map(|p| p.to_string()).collect()))
        .collect();
    assert_eq!(
        born,
        [
            (Some(1), vec!["innovator".into(), "video-desk".into()]),
            (Some(2), vec!["innovator".into(), "translator".into()]),
        ]
    );
    let ids: Vec<String> = chosen_births(&ev)
        .into_iter()
        .map(|(_, b)| b.persona_id.to_string())
        .collect();
    assert_eq!(ids, ["persona_0001", "persona_0002"]);
    // Child → parent, parent → child, sibling ↔ sibling: each refused as
    // kin, never a `child.wished`, and every reflection is kept.
    for (who, day) in [
        ("persona_0001", 2),
        ("video-desk", 2),
        ("persona_0001", 3),
        ("persona_0002", 3),
    ] {
        let r = reflect_result(&ev, who, day);
        let why = r["child_wish_refused"].as_str().unwrap_or_default();
        assert!(why.contains("is your kin"), "{who} day {day}: {r}");
        assert_eq!(r["memory_ids"].as_array().unwrap().len(), 3, "{who}");
    }
    let wishes: Vec<(u32, String, String)> = wished(&ev)
        .into_iter()
        .map(|(d, w)| (d, w.persona_id.to_string(), w.with.to_string()))
        .collect();
    assert_eq!(
        wishes,
        [
            (1, "innovator".into(), "video-desk".into()),
            (1, "video-desk".into(), "innovator".into()),
            (2, "innovator".into(), "translator".into()),
            (2, "translator".into(), "innovator".into()),
        ]
    );
    assert!(
        ev.iter()
            .all(|e| !matches!(e.body, EventKind::ReflectionFailed(_)))
    );
    // The prompt never offers kin: video-desk's day-2 list leaves out its
    // child even though it holds no view of anyone else; the child's own
    // day-3 list leaves out its half-sibling and both parents.
    let (_, vd) = reflect_prompt(&ev, "video-desk", 2);
    assert!(!vd.contains("- persona_0001 ("), "{vd}");
    assert!(vd.contains("Your kin (parents, children, siblings) cannot be named"));
    let (_, child) = reflect_prompt(&ev, "persona_0001", 3);
    for kin in ["persona_0002", "innovator", "video-desk"] {
        assert!(!child.contains(&format!("- {kin} (")), "{kin}: {child}");
    }
    assert!(child.contains("- translator ("), "{child}");
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();

    // The guard in the tick: kin wishes that reach the log anyway lapse.
    let h = Harness::new("chosen_kin_guard");
    let mut engine = start(&h, &cfg(""), Arc::new(h.mock("chosen_birth")));
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    wish(&mut engine, "persona_0001", "innovator");
    wish(&mut engine, "innovator", "persona_0001");
    assert_eq!(birth::chosen(&mut engine).await.unwrap(), None);
    drop(engine);
    let l = lapsed(&events(&h));
    assert_eq!(l.len(), 1);
    assert!(l[0].reason.starts_with(birth::LAPSE_KIN), "{}", l[0].reason);
    h.assert_replay_equal();
}

// v2 Task 7 (T5 m3)
/// A process that died after the chosen child was committed (born,
/// versioned, seated, its memories written) and before its random
/// mutation started: the resumed tick finishes that mutation and gives no
/// second child.
#[tokio::test]
async fn resume_after_chosen_commit_gives_no_second_child() {
    // The whole day, in a first room.
    let full = Harness::new("chosen_commit_full");
    let cfg = room_e2e::with_seeds(cfg(POOL));
    run(&full, &cfg, "chosen_birth", 1).await;
    let all = full.store.events(None).unwrap();
    let born = chosen_births(&all);
    assert_eq!(born.len(), 1);
    let child = born[0].1.persona_id.clone();
    let mutate_req = all
        .iter()
        .find(|e| {
            e.seq > born[0].0.seq
                && matches!(&e.body, EventKind::ModelRequest(r)
                    if r.body["tool_choice"]["function"]["name"] == "mutate")
        })
        .expect("the child's mutation call")
        .seq;

    // The same log, cut before that call (and its reservation).
    let mut prefix: Vec<Event> = all.into_iter().filter(|e| e.seq < mutate_req).collect();
    if prefix
        .last()
        .is_some_and(|e| matches!(e.body, EventKind::BudgetReserved(_)))
    {
        prefix.pop();
    }
    assert!(
        matches!(&prefix.last().unwrap().body, EventKind::MemoryWritten(m) if m.persona_id == child),
        "cut after the child's commit"
    );
    let h = Harness::crashed("chosen_commit_resume", &prefix);
    let kill = h.kill_switch();
    let router = room_e2e::mock_router_priced(
        &cfg,
        Arc::new(h.mock("chosen_birth")),
        kill.clone(),
        None,
        PRICES,
    );
    let mut engine = Engine::resume(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(ROOM),
    )
    .unwrap();
    assert_eq!(engine.day, 1);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);

    let ev = events(&h);
    assert_eq!(chosen_births(&ev).len(), 1, "no second child");
    assert_eq!(births(&ev).len(), 1, "no other birth");
    assert!(lapsed(&ev).is_empty());
    let versions: Vec<Mutation> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaVersioned(v) if v.persona_id == child => Some(v.mutation.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        versions.len(),
        2,
        "the blend, then the mutation: {versions:?}"
    );
    assert_eq!(versions[0], Mutation::Blend);
    assert!(matches!(versions[1], Mutation::Random { .. }));
    let blends = ev
        .iter()
        .filter(|e| {
            matches!(&e.body, EventKind::ModelRequest(r)
            if r.body["tool_choice"]["function"]["name"] == "blend")
        })
        .count();
    assert_eq!(blends, 1, "the blend was not asked again");
    assert_eq!(living(&h, ROOM).len(), 5);
    assert_eq!(retirements(&ev), 0);
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}
