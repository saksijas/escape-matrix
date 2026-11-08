//! v2 Task 6 (design v2 §5.5, D46; ruling V-R12): what Mustafa sees of
//! the minds, and that no persona ever sees a model.
//!
//! The scenario (`minds.mock.json`): a pooled room of four (innovator,
//! moderator, video-desk, translator; rng seed 7, one round a day,
//! `stagnation_days = 2`, the chronicler on) whose provider and every model
//! carry names no prompt could hold by chance. Day 2's tick nominates
//! translator (it never rewrites), the supervisor judges it `stagnant`, it
//! retires, and a mixed newcomer (the `birth` rule forced to immigrants) is
//! born; on day 3 innovator and video-desk name each other and a chosen
//! child is born.
//!
//! Ways it can fail, each covered below:
//! - A model id or a provider name reaches any recorded request body
//!   outside its own top-level `model` routing field: a turn, reflection,
//!   commons or retrieval text, a persona blurb in the chronicle input, the
//!   judge input, a birth blend, a system notice (`no_model_id_in_any_prompt`).
//! - The daily report has no `## Minds` in a pooled room, has one in a room
//!   without pool or genes, puts it before the count sections, or miscounts
//!   living, births, retirements, origins, fallbacks, spend or verdicts per
//!   model (`report_has_minds_section`).
//! - `room read persona`, `lineage.json` or the web view hide the gene, its
//!   origin or an active fallback (`read_persona_shows_gene`; the web view
//!   in `room-web/tests/web.rs`).
//! - V-R12: a room on exactly the v0 `stagnation` default is not switched
//!   to the new one at its first v2 start, is switched twice, a room that
//!   voted its own values is switched, or the switch is not a recorded
//!   system `rule.applied` (`stagnation_default_switches_once`,
//!   `stagnation_switch_never_repeats`, `voted_stagnation_is_untouched`).
//!   The 5-day switch (2026-11-07) follows V-R12 on each resume; its own
//!   cases are in `stagnation_five.rs`.
//! - Live projections differ from their replay.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, By, ByKind, Event, Provenance, read_jsonl};
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{BirthKind, EventKind, RuleApplied, SupervisorVerdict};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::export;
use room_engine::personas::load_seeds;
use room_llm::MockTransport;
use serde_json::{Value, json};

const ROOM: &str = "room-minds";
/// A provider name no prompt holds by chance.
const PROVIDER: &str = "quillcorp";
/// The role model (moderator, persona, so the supervisor and chronicler).
const ROLE_MODEL: &str = "zq-owl-3b";
const POOL_A: &str = "zq-orca-7b";
const POOL_B: &str = "zq-heron-13b";

const PRICES: &str = r#"{"models": [
    {"provider": "quillcorp", "model": "zq-owl-3b", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false},
    {"provider": "quillcorp", "model": "zq-orca-7b", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false},
    {"provider": "quillcorp", "model": "zq-heron-13b", "input_per_mtok": 2.0, "cached_per_mtok": 0.2, "output_per_mtok": 10.0, "verified": false}],
    "search": [{"provider": "brave", "usd_per_call": 0.005, "verified": false}]}"#;

/// `pool`: the `[models.pool]` entries (empty: no pool).
fn config(pool: &[&str]) -> OuterConfig {
    let entries: Vec<String> = pool
        .iter()
        .map(|m| {
            let reasoning = if *m == POOL_B {
                ", reasoning = \"off\""
            } else {
                ""
            };
            format!("  {{ provider = \"{PROVIDER}\", model = \"{m}\", weight = 1{reasoning} }},\n")
        })
        .collect();
    let pool = if pool.is_empty() {
        String::new()
    } else {
        format!("[models.pool]\nentries = [\n{}]\n", entries.concat())
    };
    let toml = format!(
        r#"
[caps]
weekly_usd_cap = 75.0
usd_per_day = 12.0
usd_per_room_day = 5.0
max_tokens_per_call = 4096
search_calls_per_hour = 20

[providers.{PROVIDER}]
kind = "openai_compatible"
base_url = "mock://unused"
api_key_env = "MOCK_API_KEY"

[models]
moderator = {{ provider = "{PROVIDER}", model = "{ROLE_MODEL}" }}
persona = {{ provider = "{PROVIDER}", model = "{ROLE_MODEL}" }}
{pool}
[search]
kind = "brave"
base_url = "mock://unused"
api_key_env = "MOCK_SEARCH_KEY"

[paths]
db = "room.db"
exports = "exports"
kill_file = "KILL"

[world]
population = 4
rounds_per_day = 1
[persona]
stagnation_days = 2
mutation_rate = 0.0
memory_retention_days = 1
bond_days = 1
bond_min = -1.0
parent_cooldown_days = 0
[social]
seed_memories = "rich"
[oversight]
chronicler = "on"
"#
    );
    room_e2e::with_seeds(OuterConfig::from_toml_str(&toml).expect("minds room.toml"))
}

fn router(h: &Harness, cfg: &OuterConfig, mock: Arc<MockTransport>) -> room_llm::Router {
    room_e2e::mock_router_named(cfg, mock, h.kill_switch(), None, PRICES, PROVIDER)
}

fn by_test() -> Provenance {
    Provenance {
        by: By {
            kind: ByKind::System,
            id: "test".into(),
            via: "test".into(),
        },
        reason: "test".into(),
        evidence: vec![],
    }
}

/// Writes `rule = value` as the next version, straight to the log.
fn force_rule(engine: &mut Engine, rule: &str, value: Value) {
    let (from, _) = engine
        .store
        .lock()
        .current_rule(&engine.room_id, rule)
        .unwrap()
        .unwrap();
    let body = EventKind::RuleApplied(RuleApplied {
        rule: rule.into(),
        from_version: Some(from),
        to_version: from + 1,
        value,
        provenance: by_test(),
    });
    engine
        .append(engine.event(Actor::system("test"), body))
        .unwrap();
}

/// The scenario of the module doc: three days in a fresh pooled room.
async fn minds_room(h: &Harness) {
    let cfg = config(&[POOL_A, POOL_B]);
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
        router(h, &cfg, Arc::new(h.mock("minds"))),
        Arc::new(NoSearch),
        h.kill_switch(),
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    // Every replacement birth is a newcomer (D53).
    force_rule(
        &mut engine,
        "birth",
        json!({"child": 0.0, "clone": 0.0, "immigrant": 1.0}),
    );
    assert_eq!(engine.run(Some(3)).await.unwrap(), DayOutcome::Completed);
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn count(ev: &[Event], name: &str) -> usize {
    ev.iter().filter(|e| e.body.name() == name).count()
}

fn report(h: &Harness, day: u32) -> String {
    room_engine::report::render(&h.store, &RoomId::new(ROOM), day).unwrap()
}

#[tokio::test]
async fn no_model_id_in_any_prompt() {
    let h = Harness::new("minds");
    minds_room(&h).await;
    let ev = events(&h);

    // The scenario holds everything the brief names.
    assert_eq!(count(&ev, "stagnation.nominated"), 1, "the supervisor ran");
    assert!(
        ev.iter()
            .any(|e| matches!(&e.body, EventKind::SupervisorJudged(j)
            if j.persona_id.as_str() == "translator" && j.verdict == SupervisorVerdict::Stagnant)),
        "translator judged stagnant"
    );
    let born: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaBorn(b) if e.day.is_some() => Some(b.clone()),
            _ => None,
        })
        .collect();
    assert!(
        born.iter()
            .any(|b| b.birth_kind == BirthKind::Immigrant && b.seeds.len() == 2),
        "a mixed newcomer: {born:?}"
    );
    assert!(born.iter().any(|b| b.origin.is_some()), "a chosen birth");
    assert!(
        born.iter().all(|b| b.model.is_some()),
        "every birth has a gene"
    );
    assert_eq!(count(&ev, "chronicle.requested"), 0);
    let chronicled = ev
        .iter()
        .filter(|e| e.actor.id == "chronicler" && e.body.name() == "model.request")
        .count();
    assert_eq!(chronicled, 3, "the chronicler told every day");

    // D46: no model id and no provider name in any request body but its
    // own top-level routing field. Case-insensitive.
    let (scanned, models_seen) =
        common::no_model_in_requests(&ev, &[PROVIDER, ROLE_MODEL, POOL_A, POOL_B]);
    assert!(scanned >= 30, "only {scanned} requests");
    assert_eq!(
        models_seen.into_iter().collect::<Vec<_>>(),
        [POOL_B, POOL_A, ROLE_MODEL],
        "all three models were called"
    );
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn report_has_minds_section() {
    let h = Harness::new("minds_report");
    minds_room(&h).await;
    let day2 = report(&h, 2);
    let day3 = report(&h, 3);
    for r in [&day2, &day3, &report(&h, 1)] {
        let minds = r.find("\n## Minds\n").expect("a Minds section");
        let born = r.find("\n## Born\n").unwrap();
        let rules = r.find("\n## Rule patches\n").unwrap();
        assert!(born < minds && minds < rules, "after Born, before rules");
    }
    let section = |r: &str| -> String {
        let at = r.find("\n## Minds\n").unwrap() + 1;
        let end = r[at + 1..].find("\n## ").map_or(r.len(), |e| at + 1 + e);
        r[at..end].to_owned()
    };
    let (m2, m3) = (section(&day2), section(&day3));
    // Day 2: translator retired, the newcomer born, the judge's verdict
    // under translator's model.
    assert!(m2.contains("- retired: "), "{m2}");
    assert!(m2.contains("translator"), "{m2}");
    assert!(m2.contains("immigrant 1"), "{m2}");
    assert!(m2.contains("stagnant 1"), "{m2}");
    assert!(m2.contains(&format!("{PROVIDER}/")), "{m2}");
    // Day 3: the chosen child.
    assert!(m3.contains("chosen 1"), "{m3}");
    assert!(m3.contains("- spend: "), "{m3}");
    assert!(m3.contains(&format!("{PROVIDER}/{ROLE_MODEL}")), "{m3}");
    room_e2e::assert_text_artifact("minds.day-2.md", &day2);
    room_e2e::assert_text_artifact("minds.day-3.md", &day3);

    // A room without pool or genes has no Minds section.
    let h = Harness::new("minds_no_pool");
    let cfg = config(&[]);
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
        router(&h, &cfg, Arc::new(h.mock("minds"))),
        Arc::new(NoSearch),
        h.kill_switch(),
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    assert!(!report(&h, 1).contains("## Minds"));
}

#[tokio::test]
async fn read_persona_shows_gene() {
    let h = Harness::new("minds_read");
    minds_room(&h).await;
    let room = RoomId::new(ROOM);
    let gene = |p: &str| h.store.persona_gene(&room, &PersonaId::new(p)).unwrap();

    // Take zq-heron-13b out of the pool: its personas fall back.
    let cfg = config(&[POOL_A]);
    drop(
        Engine::resume(
            h.open_store(),
            &cfg,
            router(&h, &cfg, Arc::new(h.mock("minds"))),
            Arc::new(NoSearch),
            h.kill_switch(),
            room.clone(),
        )
        .unwrap(),
    );
    let lineage = export::lineage_json(&h.store, &room).unwrap();
    let rows = lineage.as_array().unwrap();
    let mut fell_back = 0;
    for r in rows {
        let id = r["persona_id"].as_str().unwrap();
        let g = gene(id).expect("every persona has a gene");
        let read = export::persona_json(&h.store, &room, &PersonaId::new(id), false)
            .unwrap()
            .unwrap();
        for v in [r, &read["mind"]] {
            assert_eq!(v["model"]["provider"], PROVIDER, "{id}: {v}");
            assert_eq!(v["model"]["model"], g.model.as_str(), "{id}: {v}");
            assert!(v["model_origin"]["kind"].is_string(), "{id}: {v}");
            if g.model == POOL_B && r["retired_day"].is_null() {
                assert_eq!(
                    v["model_fallback"]["using"]["model"], ROLE_MODEL,
                    "{id}: {v}"
                );
                assert_eq!(
                    v["model_fallback"]["reason"],
                    room_llm::GENE_NOT_IN_POOL,
                    "{id}: {v}"
                );
            } else {
                assert!(v.get("model_fallback").is_none(), "{id}: {v}");
            }
        }
        if g.model == POOL_B && r["retired_day"].is_null() {
            fell_back += 1;
        }
        // The philosophy is still the current version's.
        assert!(read["philosophy"].is_string());
        if r.get("origin").is_some() {
            assert_eq!(r["origin"], "chosen");
            let kind = r["model_origin"]["kind"].as_str().unwrap();
            assert!(["inherited", "mutated"].contains(&kind), "{kind}");
        }
    }
    assert!(fell_back > 0, "some living persona had zq-heron-13b");
    let immigrant = rows
        .iter()
        .find(|r| r["birth_kind"] == "immigrant")
        .unwrap();
    assert_eq!(immigrant["model_origin"]["kind"], "immigrant");
    let seed = rows
        .iter()
        .find(|r| r["persona_id"] == "innovator")
        .unwrap();
    assert_eq!(seed["model_origin"]["kind"], "drawn");

    // A room without genes: no `mind` and no lineage gene keys.
    let h = Harness::new("minds_read_no_pool");
    let cfg = config(&[]);
    let engine = Engine::start(
        h.open_store(),
        &cfg,
        router(&h, &cfg, Arc::new(h.mock("minds"))),
        Arc::new(NoSearch),
        h.kill_switch(),
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    drop(engine);
    let read = export::persona_json(&h.store, &room, &PersonaId::new("innovator"), false)
        .unwrap()
        .unwrap();
    assert!(read.get("mind").is_none(), "{read}");
    for r in export::lineage_json(&h.store, &room)
        .unwrap()
        .as_array()
        .unwrap()
    {
        assert!(r.get("model").is_none() && r.get("model_origin").is_none());
    }
}

// ---------------------------------------------------------------------------
// V-R12: nominate on "no philosophy rewrite for 3 days". The v1 fixture
// room (`room-v1`, made by v1 code) still has the v0 default `stagnation`
// rule (0.05 / 0.2 / 3).
// ---------------------------------------------------------------------------

const V1_ROOM: &str = "room-v1";
const V0_STAGNATION: &str = r#"{"days":3,"memory_novelty_lt":0.2,"rewrite_delta_lt":0.05}"#;
const V2_STAGNATION: &str = r#"{"days":3,"memory_novelty_lt":1.0,"rewrite_delta_lt":0.05}"#;
/// [`V2_STAGNATION`] after the 5-day switch (Mustafa 2026-11-07), which
/// every resume of the v1 room also makes, right after V-R12's.
const FIVE_DAYS: &str = r#"{"days":5,"memory_novelty_lt":1.0,"rewrite_delta_lt":0.05}"#;
const FIVE_DAYS_REASON: &str = "5 days instead of 3, Mustafa 2026-11-07";

fn v1_copy(dir: &Path) -> PathBuf {
    let from = room_e2e::fixture_path("v1_day_one");
    let path = dir.join("v1.db");
    std::fs::copy(from.join("room.db"), &path).unwrap();
    path
}

fn v1_events() -> Vec<Event> {
    let from = room_e2e::fixture_path("v1_day_one");
    read_jsonl(&std::fs::read(from.join("events.jsonl")).unwrap()).unwrap()
}

fn resume_v1(h: &Harness) -> Engine {
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(room_e2e::V1_FIXTURE_KNOBS));
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("upgrade_v1")), kill.clone(), None);
    Engine::resume(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(V1_ROOM),
    )
    .unwrap()
}

fn stagnation(h: &Harness) -> (u32, String) {
    let (v, value) = h
        .store
        .current_rule(&RoomId::new(V1_ROOM), "stagnation")
        .unwrap()
        .unwrap();
    (v, value.to_string())
}

/// `(version, value, actor, reason)` of every `stagnation` rule.applied
/// after the v1 log.
fn switches(h: &Harness, after: usize) -> Vec<(u32, String, String, String)> {
    h.store
        .session_events(&SessionId::new(V1_ROOM))
        .unwrap()
        .into_iter()
        .skip(after)
        .filter_map(|e| match &e.body {
            EventKind::RuleApplied(r) if r.rule == "stagnation" => Some((
                r.to_version,
                r.value.to_string(),
                format!("{}/{}", name(&e.actor.kind), e.actor.id),
                r.provenance.reason.clone(),
            )),
            _ => None,
        })
        .collect()
}

fn name(kind: &room_core::event::ActorKind) -> String {
    format!("{kind:?}").to_lowercase()
}

#[tokio::test]
async fn stagnation_default_switches_once() {
    // A new room is seeded with the new default (and, since 2026-11-07,
    // 5 days).
    let cfg = room_e2e::mock_config("");
    let seeds = cfg.knobs.sandbox_rule_seeds();
    let seeded = &seeds.iter().find(|(r, _)| r == "stagnation").unwrap().1;
    assert_eq!(seeded.to_string(), FIVE_DAYS);

    let src = tempfile::tempdir().unwrap();
    let events = v1_events();
    let n = events.len();
    let h = Harness::migrated("stagnation_switch", &v1_copy(src.path()), &events);
    assert_eq!(stagnation(&h), (1, V0_STAGNATION.to_owned()));
    // The first v2 resume (no pool: every v2 room) switches it, then the
    // 5-day switch moves only its days.
    let mut engine = resume_v1(&h);
    assert_eq!(stagnation(&h), (3, FIVE_DAYS.to_owned()));
    let sw = switches(&h, n);
    assert_eq!(
        sw,
        [
            (
                2,
                V2_STAGNATION.to_owned(),
                "system/rules".to_owned(),
                "v2 default, Mustafa 2026-11-06".to_owned()
            ),
            (
                3,
                FIVE_DAYS.to_owned(),
                "system/rules".to_owned(),
                FIVE_DAYS_REASON.to_owned()
            )
        ]
    );
    // A day runs on it, and a later resume writes nothing more.
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    drop(resume_v1(&h));
    assert_eq!(switches(&h, n).len(), 2);
    // The v1 log is an untouched prefix.
    let now = h.store.session_events(&SessionId::new(V1_ROOM)).unwrap();
    assert_eq!(&now[..n], &events[..]);
    h.assert_artifact(&RoomId::new(V1_ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn stagnation_switch_never_repeats() {
    let src = tempfile::tempdir().unwrap();
    let events = v1_events();
    let n = events.len();
    let h = Harness::migrated("stagnation_no_repeat", &v1_copy(src.path()), &events);
    let mut engine = resume_v1(&h);
    // The room votes itself back to exactly the v0 values.
    force_rule(
        &mut engine,
        "stagnation",
        serde_json::from_str(V0_STAGNATION).unwrap(),
    );
    drop(engine);
    drop(resume_v1(&h));
    drop(resume_v1(&h));
    assert_eq!(stagnation(&h), (4, V0_STAGNATION.to_owned()));
    let sw = switches(&h, n);
    assert_eq!(
        sw.len(),
        3,
        "the two switches, then the room's own vote: {sw:?}"
    );
    assert_eq!(sw[2].2, "system/test");
    h.assert_replay_equal();
}

#[tokio::test]
async fn voted_stagnation_is_untouched() {
    let src = tempfile::tempdir().unwrap();
    let events = v1_events();
    let n = events.len();
    let mut h = Harness::migrated("stagnation_voted", &v1_copy(src.path()), &events);
    // Under v1 the room voted its own values (here, only novelty moved).
    let voted = r#"{"days":3,"memory_novelty_lt":0.3,"rewrite_delta_lt":0.05}"#;
    let body = EventKind::RuleApplied(RuleApplied {
        rule: "stagnation".into(),
        from_version: Some(1),
        to_version: 2,
        value: serde_json::from_str(voted).unwrap(),
        provenance: by_test(),
    });
    let new = h
        .store
        .new_event(Actor::system("test"), body)
        .session(SessionId::new(V1_ROOM));
    h.store.append(new).unwrap();
    drop(resume_v1(&h));
    drop(resume_v1(&h));
    // V-R12 leaves the voted values; the 5-day switch moves only `days`.
    let five = r#"{"days":5,"memory_novelty_lt":0.3,"rewrite_delta_lt":0.05}"#;
    assert_eq!(stagnation(&h), (3, five.to_owned()));
    let sw = switches(&h, n);
    assert_eq!(sw.len(), 2, "the room's own, then the 5-day switch");
    assert_eq!(sw[1].3, FIVE_DAYS_REASON);
    h.assert_replay_equal();
}
