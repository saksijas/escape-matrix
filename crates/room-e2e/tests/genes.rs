//! v2 Task 1 (design v2 §5.1, §5.3; D44, D47, D48): the model pool, the
//! gene drawn at first birth, and persona-owned calls routed to it.
//!
//! Ways it can fail, each covered below:
//! - The day-1 draw is not deterministic (same seed, other genes), ignores
//!   the room index (every room of a process draws the same genes), or
//!   ignores the weights.
//! - The gene is not recorded on `persona.born` (or not projected into the
//!   `personas` gene columns), or its `model_origin` is not `drawn`.
//! - A persona-owned call (turn, challenge, reflect) goes to the role's
//!   model instead of the gene, or the mock cannot tell two models apart.
//! - A system call (distill, mutate) is routed by the gene instead of its
//!   role (D48).
//! - Without `[models.pool]` anything changes: a `model` key on
//!   `persona.born`, a `pool` in the config snapshot, or any golden byte.
//! - A pool entry with an unconfigured provider, without a price row, a
//!   duplicate or a weight of 0 is accepted.
//! - Live projections differ from their replay.

use std::collections::BTreeMap;
use std::sync::Arc;

use room_core::config::{ModelRef, OuterConfig, Pool};
use room_core::event::Event;
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{EventKind, ModelOrigin};
use room_e2e::{Harness, NoSearch};
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::{draw_gene, load_seeds, room_rng_seed};
use room_engine::turn::take_turn;
use room_llm::{CallKind, MockTransport, Route, RouterError};

const ROOM: &str = "room-genes";

/// Two mock models plus the role model, all priced.
const POOL_PRICES: &str = r#"{"models": [
    {"provider": "mock", "model": "mock-1", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false},
    {"provider": "mock", "model": "mock-a", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false},
    {"provider": "mock", "model": "mock-b", "input_per_mtok": 2.0, "cached_per_mtok": 0.2, "output_per_mtok": 10.0, "verified": false}],
    "search": [{"provider": "brave", "usd_per_call": 0.005, "verified": false}]}"#;

fn pool_toml(weight_a: u32, weight_b: u32) -> String {
    format!(
        "[models.pool]\nentries = [\n  {{ provider = \"mock\", model = \"mock-a\", weight = {weight_a} }},\n  \
         {{ provider = \"mock\", model = \"mock-b\", weight = {weight_b}, reasoning = \"off\" }},\n]\n"
    )
}

fn pooled_config(knobs: &str, weight_a: u32, weight_b: u32) -> OuterConfig {
    room_e2e::mock_config(&format!("{knobs}\n{}", pool_toml(weight_a, weight_b)))
}

fn start(h: &Harness, cfg: &OuterConfig, mock: Arc<MockTransport>, rng_seed: u64) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router_priced(cfg, mock, kill.clone(), None, POOL_PRICES);
    Engine::start(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

/// `persona.born` genes of the room, in birth order.
fn genes(ev: &[Event]) -> Vec<(PersonaId, Option<ModelRef>, Option<ModelOrigin>)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaBorn(b) => Some((
                b.persona_id.clone(),
                b.model.clone(),
                b.model_origin.clone(),
            )),
            _ => None,
        })
        .collect()
}

fn model(name: &str, reasoning: Option<room_core::config::Reasoning>) -> ModelRef {
    ModelRef {
        provider: "mock".into(),
        model: name.into(),
        reasoning,
    }
}

#[tokio::test]
async fn day_one_cast_draws_genes_deterministically() {
    let cfg = pooled_config("[world]\npopulation = 4\n", 3, 1);
    let pool = cfg.pool.clone().expect("the pool parses");
    let seed = room_rng_seed(11, 1);

    let mut runs = vec![];
    for scenario in ["genes_draw_a", "genes_draw_b"] {
        let h = Harness::new(scenario);
        let engine = start(&h, &cfg, Arc::new(h.mock("genes")), seed);
        let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
        let drawn = genes(&ev);
        assert_eq!(drawn.len(), 4, "four cast members born");
        for (id, gene, origin) in &drawn {
            // Every cast member, the Moderator and the Innovator included,
            // draws a gene seeded by (rng_seed, room_index, persona_id).
            let gene = gene.clone().unwrap_or_else(|| panic!("{id} has no gene"));
            assert_eq!(gene, draw_gene(&pool, seed, id), "{id}");
            assert_eq!(origin, &Some(ModelOrigin::Drawn), "{id}");
            // Projected into the `personas` gene columns.
            let row = h.store.persona_row(&engine.room_id, id).unwrap().unwrap();
            assert_eq!(row.gene(), Some(gene.clone()), "{id}");
            assert_eq!(row.model_origin, Some(ModelOrigin::Drawn), "{id}");
            // The reasoning setting travels with the gene.
            if gene.model == "mock-b" {
                assert_eq!(gene.reasoning, Some(room_core::config::Reasoning::Off));
            }
        }
        drop(engine);
        h.assert_replay_equal();
        runs.push(drawn);
    }
    assert_eq!(runs[0], runs[1], "same seed, same genes");

    // Another room index draws on its own (over many persona ids, so the
    // check does not hang on one coin flip).
    let ids: Vec<PersonaId> = (0..32).map(|i| PersonaId::new(format!("p{i}"))).collect();
    let in_room = |index: u32| -> Vec<ModelRef> {
        let s = room_rng_seed(11, index);
        ids.iter().map(|id| draw_gene(&pool, s, id)).collect()
    };
    assert_eq!(in_room(1), in_room(1), "deterministic");
    assert_ne!(in_room(1), in_room(2), "room index 2 draws its own genes");

    // Weights bias the draw: 3:1 over many seeds is about 75 % mock-a.
    let a = (0..4000u64)
        .filter(|s| pool.draw(*s).model == "mock-a")
        .count();
    assert!((2800..=3200).contains(&a), "mock-a drawn {a} of 4000");
    // A weight is a bias, never a ban: both models occur.
    assert!(a < 4000);
}

/// The first seed (from 1) whose 2-persona cast holds both models.
fn split_seed(pool: &Pool) -> u64 {
    (1..)
        .find(|s| {
            let seed = room_rng_seed(*s, 1);
            let g = |id: &str| draw_gene(pool, seed, &PersonaId::new(id)).model;
            g("innovator") != g("moderator")
        })
        .unwrap()
}

#[tokio::test]
async fn persona_calls_use_their_gene() {
    let h = Harness::new("persona_calls_use_their_gene");
    let cfg = pooled_config(
        "[world]\npopulation = 2\nrounds_per_day = 2\n[persona]\nmutation_rate = 0.0\n",
        1,
        1,
    );
    let pool = cfg.pool.clone().unwrap();
    let base = split_seed(&pool);
    let mock = Arc::new(h.mock("genes"));
    let mut engine = start(&h, &cfg, mock, room_rng_seed(base, 1));
    assert_eq!(
        engine.run(Some(1)).await.unwrap(),
        room_engine::day::DayOutcome::Completed
    );
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let by_persona: BTreeMap<String, ModelRef> = genes(&ev)
        .into_iter()
        .map(|(id, g, _)| (id.to_string(), g.unwrap()))
        .collect();
    let models: Vec<&str> = by_persona.values().map(|m| m.model.as_str()).collect();
    assert!(models.contains(&"mock-a") && models.contains(&"mock-b"));

    // Every request a persona makes goes to its own gene, and the
    // model-keyed mock answers each model with its own text.
    let mut kinds = vec![];
    for e in &ev {
        if let EventKind::ModelRequest(r) = &e.body {
            let gene = &by_persona[e.actor.id.as_str()];
            assert_eq!((&r.provider, &r.model), (&gene.provider, &gene.model));
            kinds.push(e.actor.id.clone());
        }
        if let EventKind::TurnSpoken(t) = &e.body {
            let gene = &by_persona[t.persona_id.as_str()];
            let want = if gene.model == "mock-a" {
                "Model A speaks."
            } else {
                "Model B speaks."
            };
            assert!(t.text.starts_with(want), "{}: {}", t.persona_id, t.text);
        }
    }
    // Turns, the round-2 challenge and both reflections.
    assert_eq!(kinds.len(), 6, "{kinds:?}");
    // mock-b's entry sets reasoning = "off"; it travels with the gene.
    // (The mock speaks OpenAI format at a non-openrouter host, so nothing
    // is added to the body; the gene keeps it for later.)
    assert!(
        by_persona
            .values()
            .any(|g| g.reasoning == Some(room_core::config::Reasoning::Off))
    );
    // No model id or provider name in any prompt (D46).
    for e in &ev {
        if let EventKind::ModelRequest(r) = &e.body {
            let body = r.body["messages"].to_string();
            for leak in ["mock-a", "mock-b", "mock-1"] {
                assert!(!body.contains(leak), "{leak} in a prompt");
            }
        }
    }
    drop(engine);
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}

#[tokio::test]
async fn system_calls_keep_roles() {
    // D48: which call kinds a gene routes. Every kind is listed, so a new
    // kind must take a side here.
    for kind in CallKind::ALL {
        let gene = matches!(
            kind,
            CallKind::Turn | CallKind::Challenge | CallKind::Reflect | CallKind::Vote
        );
        assert_eq!(kind.uses_gene(), gene, "{kind}");
    }

    // E2E: day 3 distils day 1, and every day mutates (rate 1); both stay on the
    // role's model (`mock-1`) while turns use the genes.
    let h = Harness::new("system_calls_keep_roles");
    let cfg = pooled_config(
        "[world]\npopulation = 2\nrounds_per_day = 1\n\
         [persona]\nmutation_rate = 1.0\nmemory_retention_days = 1\nstagnation_days = 100\n",
        1,
        1,
    );
    let pool = cfg.pool.clone().unwrap();
    let mut engine = start(
        &h,
        &cfg,
        Arc::new(h.mock("genes")),
        room_rng_seed(split_seed(&pool), 1),
    );
    engine.run(Some(3)).await.unwrap();
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let mut seen: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for e in &ev {
        if let EventKind::ModelRequest(r) = &e.body {
            let tool = r.body["tool_choice"]["function"]["name"]
                .as_str()
                .unwrap_or("none")
                .to_owned();
            seen.entry(tool).or_default().push(r.model.clone());
        }
    }
    for system in ["distill", "mutate"] {
        let models = seen
            .get(system)
            .unwrap_or_else(|| panic!("no {system} call: {seen:?}"));
        assert!(models.iter().all(|m| m == "mock-1"), "{system}: {models:?}");
    }
    for owned in ["none", "reflect"] {
        let models = &seen[owned];
        assert!(models.iter().all(|m| m != "mock-1"), "{owned}: {models:?}");
    }
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn no_pool_is_v1() {
    // The persona_speech scenario, run again without a pool, must produce
    // its committed golden byte for byte.
    let h = Harness::new("persona_speech");
    let cfg = room_e2e::mock_config("[world]\npopulation = 2\n");
    assert_eq!(cfg.pool, None);
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(
        &cfg,
        Arc::new(h.mock("persona_speech")),
        kill.clone(),
        Some(room_llm::ApiKey::new("sk-fake-persona-speech-0123456789")),
    );
    assert!(router.pool().is_none());
    // No gene: a persona call takes the persona role.
    assert_eq!(
        router.persona_route(None, "persona"),
        Route::Role("persona".into())
    );
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new("room-persona-speech"),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &PersonaId::new("innovator")); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 0).await.unwrap();
    let ev = h
        .store
        .session_events(&SessionId::new("room-persona-speech"))
        .unwrap();
    for e in &ev {
        let v = serde_json::to_value(&e.body).unwrap();
        if e.body.name() == "persona.born" {
            assert!(v["payload"].get("model").is_none(), "{v}");
            assert!(v["payload"].get("model_origin").is_none(), "{v}");
        }
        if e.body.name() == "room.started" {
            assert!(v["payload"]["config"]["models"].get("pool").is_none());
        }
    }
    let row = h
        .store
        .persona_row(&engine.room_id, &PersonaId::new("innovator"))
        .unwrap()
        .unwrap();
    assert_eq!((row.gene(), row.model_origin), (None, None));
    drop(engine);
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new("room-persona-speech"));
}

#[test]
fn pool_entry_must_be_priced_and_configured() {
    let bad = |pool: &str| {
        OuterConfig::from_toml_str(&format!(
            "{}\n{pool}",
            include_str!("../../../room.toml.example")
        ))
        .expect_err(pool)
        .to_string()
    };
    // An unconfigured provider.
    let e = bad("[models.pool]\nentries = [{ provider = \"nowhere\", model = \"m\", weight = 1 }]");
    assert!(e.contains("nowhere") && e.contains("not configured"), "{e}");
    // A duplicate entry.
    let e = bad(
        "[models.pool]\nentries = [\n{ provider = \"openrouter\", model = \"deepseek/deepseek-v4-flash\", weight = 1 },\n\
         { provider = \"openrouter\", model = \"deepseek/deepseek-v4-flash\", weight = 2 }]",
    );
    assert!(e.contains("duplicate"), "{e}");
    // A weight below 1.
    let e = bad(
        "[models.pool]\nentries = [{ provider = \"openrouter\", model = \"deepseek/deepseek-v4-flash\", weight = 0 }]",
    );
    assert!(e.contains("weight"), "{e}");
    // An empty pool.
    let e = bad("[models.pool]\nentries = []");
    assert!(e.contains("entries"), "{e}");
    // An unknown field (a typo must not be ignored).
    let e = bad(
        "[models.pool]\nentries = [{ provider = \"openrouter\", model = \"deepseek/deepseek-v4-flash\", weight = 1, wieght = 2 }]",
    );
    assert!(e.contains("wieght"), "{e}");

    // The commented example, uncommented, parses with both open-weight
    // models and their price rows.
    let good = OuterConfig::from_toml_str(&format!(
        "{}\n[models.pool]\nentries = [\n\
         {{ provider = \"openrouter\", model = \"deepseek/deepseek-v4-flash\", weight = 3, reasoning = \"off\" }},\n\
         {{ provider = \"openrouter\", model = \"moonshotai/kimi-k2-0905\", weight = 1 }},\n]\n",
        include_str!("../../../room.toml.example")
    ))
    .unwrap();
    let pool = good.pool.clone().unwrap();
    assert_eq!(pool.entries.len(), 2);
    // The snapshot carries the pool (in room.toml's shape) and reads back.
    let snap = good.snapshot();
    assert_eq!(snap["models"]["pool"]["entries"][0]["weight"], 3);
    let back: OuterConfig = serde_json::from_value(snap).unwrap();
    assert_eq!(back.pool, good.pool);
    let prices = room_llm::PriceTable::from_json(
        &std::fs::read_to_string(room_e2e::workspace_root().join("seeds/prices.json")).unwrap(),
    )
    .unwrap();
    for e in &pool.entries {
        assert!(prices.get(&e.model.provider, &e.model.model).is_some());
    }

    // The router refuses a pool entry without a price row (boot refuses).
    let cfg = room_e2e::mock_config(&pool_toml(1, 1));
    let h = Harness::new("pool_unpriced");
    let kill = h.kill_switch();
    let router = room_llm::Router::new(
        room_llm::RouterConfig {
            caps: cfg.caps.clone(),
            roles: cfg.models.clone(),
            embeddings: None,
            kill,
        },
        room_llm::PriceTable::from_json(room_e2e::MOCK_PRICES).unwrap(),
        [(
            "mock".to_owned(),
            room_llm::Backend {
                adapter: Arc::new(room_llm::OpenAiCompatible),
                transport: Arc::new(h.mock("genes")),
                base_url: "mock://e2e".into(),
                key: None,
            },
        )]
        .into(),
    );
    let err = router.with_pool(cfg.pool.clone()).err().expect("unpriced");
    assert!(
        matches!(&err, RouterError::NoPrice { model, .. } if model == "mock-a"),
        "{err:?}"
    );

    // A gene still in the pool routes to itself; one that left it falls
    // back to the persona role (D51 records it in a later task).
    let ok = room_e2e::mock_router_priced(
        &cfg,
        Arc::new(h.mock("genes")),
        h.kill_switch(),
        None,
        POOL_PRICES,
    );
    let a = model("mock-a", None);
    assert_eq!(
        ok.persona_route(Some(&a), "persona"),
        Route::Gene(a.clone())
    );
    let gone = model("mock-z", None);
    assert_eq!(
        ok.persona_route(Some(&gone), "persona"),
        Route::Fallback {
            gene: gone.clone(),
            role: "persona".into()
        }
    );
}

// ---------------------------------------------------------------------------
// v2 Task 2 (design v2 §5.2, D44, D49, D53): heredity, the
// `model_mutation_rate` knob, pool patches as escapes, mixed newcomers.
//
// Ways it can fail, each covered below:
// - A child's gene is neither parent's at rate 0, or not a fresh draw at
//   rate 1; the parent pick or the mutation coin is not deterministic, or
//   always picks the same parent; `model_origin` names the wrong parent.
// - A clone draws a new gene instead of keeping its original's.
// - An immigrant inherits instead of drawing, or the draw ignores the
//   weights.
// - The gene or its origin is missing from `persona.born` or the
//   `personas` projection, or a no-pool birth gains a `model` key.
// - `model_mutation_rate` is not a rule in a pooled room, cannot be voted,
//   accepts a value outside 0..1, or appears in a room without a pool.
// - A rule patch that names the pool (as the rule, a top-level patch key,
//   or a key anywhere inside it) opens a vote instead of being an escape.
// - A mixed newcomer is one seed as-is, reuses a seated seed, blends the
//   same seed twice, skips the blend or the mutation, or forgets `seeds`;
//   a later immigrant reuses one of its seeds.
// - With fewer than two unseated seeds, or a failed blend, the birth is
//   blocked instead of falling back to one seed with the reason recorded.
// - Live projections differ from their replay.
// ---------------------------------------------------------------------------

use room_core::event::{Actor, By, ByKind, Provenance};
use room_core::json::Finite;
use room_core::kinds::{
    BirthKind, Mutation, PersonaBorn, PersonaRetired, RuleApplied, VitalityComputed,
};
use room_core::seed::Seed;
use room_engine::birth;
use room_engine::rng::draw_seed;
use serde_json::{Value, json};

fn start_with(
    h: &Harness,
    cfg: &OuterConfig,
    mock: Arc<MockTransport>,
    rng_seed: u64,
    seeds: Vec<Seed>,
) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router_priced(cfg, mock, kill.clone(), None, POOL_PRICES);
    Engine::start(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed,
            seeds,
            nudge: None,
        },
    )
    .unwrap()
}

fn test_by() -> Provenance {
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
        provenance: test_by(),
    });
    engine
        .append(engine.event(Actor::system("test"), body))
        .unwrap();
}

fn only(engine: &mut Engine, kind: &str) {
    let v = match kind {
        "child" => json!({"child": 1.0, "clone": 0.0, "immigrant": 0.0}),
        "clone" => json!({"child": 0.0, "clone": 1.0, "immigrant": 0.0}),
        _ => json!({"child": 0.0, "clone": 0.0, "immigrant": 1.0}),
    };
    force_rule(engine, "birth", v);
}

/// One vitality row for each non-moderator, so both rank as parents.
fn vital(engine: &mut Engine) {
    let ids: Vec<PersonaId> = engine
        .store
        .lock()
        .living_personas(&engine.room_id)
        .unwrap()
        .into_iter()
        .map(|p| p.persona_id)
        .filter(|p| p.as_str() != "moderator")
        .collect();
    for (i, id) in ids.into_iter().enumerate() {
        let body = EventKind::VitalityComputed(VitalityComputed {
            persona_id: id,
            rewrite_delta: Finite::new(0.5 - i as f64 * 0.1).unwrap(),
            memory_novelty: Finite::new(0.5).unwrap(),
            relational_shift: Finite::new(0.0).unwrap(),
        });
        engine
            .append(engine.event_now(Actor::system("test"), body))
            .unwrap();
    }
}

fn retire(engine: &mut Engine, id: &str) {
    let body = EventKind::PersonaRetired(PersonaRetired {
        persona_id: PersonaId::new(id),
        reason: "test".into(),
        day: engine.day,
    });
    engine
        .append(engine.event_now(Actor::system("test"), body))
        .unwrap();
}

fn borns(ev: &[Event]) -> Vec<PersonaBorn> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaBorn(b) => Some(b.clone()),
            _ => None,
        })
        .collect()
}

fn last_born(h: &Harness) -> PersonaBorn {
    borns(&h.store.session_events(&SessionId::new(ROOM)).unwrap())
        .pop()
        .unwrap()
}

fn gene_of(h: &Harness, id: &PersonaId) -> Option<ModelRef> {
    h.store.persona_gene(&RoomId::new(ROOM), id).unwrap()
}

/// A pooled room of `population` (rate = `model_mutation_rate`), with the
/// day-1 cast seated and nothing else run.
fn pooled_room(h: &Harness, rate: f64, population: u32, rng_seed: u64) -> Engine {
    let cfg = pooled_config(
        &format!(
            "[world]\npopulation = {population}\nrounds_per_day = 1\n\
             [persona]\nmutation_rate = 0.0\nmodel_mutation_rate = {rate}\n"
        ),
        1,
        1,
    );
    start(h, &cfg, Arc::new(h.mock("genes")), rng_seed)
}

#[tokio::test]
async fn child_inherits_or_mutates_gene() {
    // Review Focus 4. Rate 0: the child's gene is one parent's, named in
    // its origin. Rate 1: a fresh draw. Both deterministic.
    let mut runs = vec![];
    for (scenario, rate) in [
        ("child_gene_inherit_a", 0.0),
        ("child_gene_inherit_b", 0.0),
        ("child_gene_mutate", 1.0),
    ] {
        let h = Harness::new(scenario);
        let mut engine = pooled_room(&h, rate, 3, room_rng_seed(5, 1));
        vital(&mut engine);
        only(&mut engine, "child");
        let (id, kind) = birth::one(&mut engine, None).await.unwrap().unwrap();
        assert_eq!(kind, BirthKind::Child);
        let b = last_born(&h);
        assert_eq!(b.persona_id, id);
        let gene = b.model.clone().expect("a pooled child has a gene");
        match b.model_origin.clone().unwrap() {
            ModelOrigin::Inherited { parent } => {
                assert_eq!(rate, 0.0);
                assert!(b.parents.contains(&parent), "{parent} is not a parent");
                assert_eq!(Some(gene.clone()), gene_of(&h, &parent));
            }
            ModelOrigin::Mutated => {
                assert_eq!(rate, 1.0);
                let pool = engine.router.pool().unwrap().clone();
                assert_eq!(
                    gene,
                    pool.draw(draw_seed(engine.rng_seed, &["gene-mutate", "1", "0"]))
                );
            }
            other => panic!("child origin {other:?}"),
        }
        drop(engine);
        h.assert_replay_equal();
        runs.push((b.model, b.model_origin));
    }
    assert_eq!(runs[0], runs[1], "same seed, same inheritance");

    // The pure rule over many seeds: rate 0 always inherits and picks both
    // parents; rate 1 always mutates; rate 0.2 mutates about a fifth.
    let pool = pooled_config("", 1, 1).pool.unwrap();
    let (pa, pb) = (PersonaId::new("pa"), PersonaId::new("pb"));
    let parents = [
        (pa.clone(), Some(model("mock-a", None))),
        (pb.clone(), Some(model("mock-b", None))),
    ];
    let mut picked = BTreeMap::new();
    let mut mutated = 0;
    for s in 0..2000u64 {
        let (g0, o0) = birth::child_gene(&pool, 0.0, s, 2, 0, &parents);
        match &o0 {
            ModelOrigin::Inherited { parent } => {
                let want = if parent == &pa { "mock-a" } else { "mock-b" };
                assert_eq!(g0.model, want);
                *picked.entry(parent.to_string()).or_insert(0) += 1;
            }
            other => panic!("rate 0 gave {other:?}"),
        }
        assert_eq!(birth::child_gene(&pool, 0.0, s, 2, 0, &parents), (g0, o0));
        let (_, o1) = birth::child_gene(&pool, 1.0, s, 2, 0, &parents);
        assert_eq!(o1, ModelOrigin::Mutated);
        if birth::child_gene(&pool, 0.2, s, 2, 0, &parents).1 == ModelOrigin::Mutated {
            mutated += 1;
        }
    }
    assert_eq!(picked.len(), 2, "both parents are picked: {picked:?}");
    assert!((300..=500).contains(&mutated), "mutated {mutated} of 2000");
}

#[tokio::test]
async fn clone_keeps_gene() {
    let h = Harness::new("clone_keeps_gene");
    let mut engine = pooled_room(&h, 1.0, 3, room_rng_seed(5, 1));
    let orig = engine.cast[2].id.clone();
    let orig_gene = gene_of(&h, &orig).unwrap();
    retire(&mut engine, orig.as_str());
    only(&mut engine, "clone");
    let (_, kind) = birth::one(&mut engine, None).await.unwrap().unwrap();
    assert_eq!(kind, BirthKind::Clone);
    let b = last_born(&h);
    assert_eq!(b.parents, vec![orig]);
    // Even at model_mutation_rate 1: a clone is the same mind.
    assert_eq!(b.model, Some(orig_gene));
    assert_eq!(b.model_origin, Some(ModelOrigin::Cloned));
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn immigrant_draws_fresh() {
    let mut runs = vec![];
    for scenario in ["immigrant_gene_a", "immigrant_gene_b"] {
        let h = Harness::new(scenario);
        let mut engine = pooled_room(&h, 0.0, 3, room_rng_seed(5, 1));
        only(&mut engine, "immigrant");
        let (_, kind) = birth::one(&mut engine, None).await.unwrap().unwrap();
        assert_eq!(kind, BirthKind::Immigrant);
        let b = last_born(&h);
        let pool = engine.router.pool().unwrap().clone();
        assert_eq!(b.model_origin, Some(ModelOrigin::Immigrant));
        assert_eq!(
            b.model,
            Some(birth::immigrant_gene(&pool, engine.rng_seed, 1, 0))
        );
        drop(engine);
        h.assert_replay_equal();
        runs.push(b.model);
    }
    assert_eq!(runs[0], runs[1], "deterministic");
    // A weighted draw of its own: 3:1 is about 75 % mock-a.
    let pool = pooled_config("", 3, 1).pool.unwrap();
    let a = (0..4000u64)
        .filter(|s| birth::immigrant_gene(&pool, *s, 3, 1).model == "mock-a")
        .count();
    assert!((2800..=3200).contains(&a), "mock-a drawn {a} of 4000");
}

#[tokio::test]
async fn immigrant_is_a_mix_of_two_unseated_seeds() {
    let h = Harness::new("immigrant_mix");
    let mut engine = pooled_room(&h, 0.0, 3, room_rng_seed(5, 1));
    let seated: Vec<PersonaId> = engine.cast.iter().map(|s| s.id.clone()).collect();
    let library = load_seeds(&room_e2e::seeds_dir()).unwrap();
    only(&mut engine, "immigrant");
    let (id, kind) = birth::one(&mut engine, None).await.unwrap().unwrap();
    assert_eq!(kind, BirthKind::Immigrant);
    let b = last_born(&h);
    assert_eq!(b.persona_id, id);
    let [a, bb] = b.seeds.as_slice() else {
        panic!("seeds: {:?}", b.seeds)
    };
    assert_ne!(a, bb, "two different seeds");
    for s in [a, bb] {
        assert!(!seated.contains(s), "{s} was seated");
        assert!(library.iter().any(|l| &l.id == s), "{s} not in library");
    }
    assert_eq!(b.mix_fallback, None);
    // A new mind: not one of the seeds, no parents, generation 0.
    assert!(!library.iter().any(|l| l.id == id));
    assert!(b.parents.is_empty());
    assert_eq!(b.generation, 0);
    assert_eq!(b.name, "Wren");
    assert_eq!(b.model_origin, Some(ModelOrigin::Immigrant));

    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    // One forced blend call on the persona role (V-R5), showing both seeds'
    // philosophies.
    let blends: Vec<&room_core::kinds::ModelRequest> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) if r.body["tool_choice"]["function"]["name"] == "blend" => {
                Some(r)
            }
            _ => None,
        })
        .collect();
    assert_eq!(blends.len(), 1);
    assert_eq!(blends[0].model, "mock-1");
    let prompt = blends[0].body["messages"].to_string();
    for s in [a, bb] {
        let seed = library.iter().find(|l| &l.id == s).unwrap();
        let first = seed.philosophy.split('.').next().unwrap();
        assert!(prompt.contains(first), "{s}'s philosophy is not shown");
    }
    // v1 is the blend; v2 the usual random mutation.
    let versions: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaVersioned(v) if v.persona_id == id => Some(v.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(versions.len(), 2, "{versions:?}");
    assert_eq!(versions[0].mutation, Mutation::Blend);
    assert!(
        versions[0]
            .philosophy
            .starts_with("I was made from two minds")
    );
    assert_eq!(versions[0].provenance.by.via, "mix");
    assert!(matches!(versions[1].mutation, Mutation::Random(_)));

    // Both seeds are now used: a second immigrant takes neither.
    let (id2, _) = birth::one(&mut engine, None).await.unwrap().unwrap();
    let b2 = last_born(&h);
    assert_eq!(b2.persona_id, id2);
    assert_eq!(b2.seeds.len(), 2);
    for s in &b2.seeds {
        assert!(!b.seeds.contains(s), "{s} reused");
    }
    drop(engine);
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}

#[tokio::test]
async fn immigrant_mix_falls_back_to_one_seed() {
    // (1) Fewer than two unseated seeds: a library of four for a cast of
    // three leaves one; no blend call is made.
    let h = Harness::new("immigrant_mix_few_seeds");
    let cfg = pooled_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n",
        1,
        1,
    );
    let all = load_seeds(&room_e2e::seeds_dir()).unwrap();
    let small: Vec<Seed> = all
        .iter()
        .filter(|s| ["moderator", "innovator", "skeptic", "translator"].contains(&s.id.as_str()))
        .cloned()
        .collect();
    let mock = Arc::new(h.mock("genes"));
    let mut engine = start_with(&h, &cfg, mock.clone(), room_rng_seed(5, 1), small.clone());
    let seated: Vec<PersonaId> = engine.cast.iter().map(|s| s.id.clone()).collect();
    let left = small
        .iter()
        .find(|s| !seated.contains(&s.id))
        .unwrap()
        .clone();
    only(&mut engine, "immigrant");
    let calls = mock.calls();
    let (id, _) = birth::one(&mut engine, None).await.unwrap().unwrap();
    assert_eq!(mock.calls(), calls, "no blend call");
    let b = last_born(&h);
    assert_eq!(id, left.id, "the one seed, as in v1");
    assert_eq!(b.seeds, vec![left.id.clone()]);
    assert!(
        b.mix_fallback
            .as_deref()
            .is_some_and(|r| r.contains("fewer than two")),
        "{:?}",
        b.mix_fallback
    );
    // v2.1 Task 2 (O-R4): plus the room's tools.
    assert_eq!(
        b.tools_allowed,
        room_tools::tools::with_room_tools(&left.tools_allowed)
    );
    assert_eq!(b.model_origin, Some(ModelOrigin::Immigrant));
    // None left at all: no immigrant.
    let none = birth::one(&mut engine, None).await.unwrap();
    assert_eq!(none, None);
    drop(engine);
    h.assert_replay_equal();

    // (2) The blend fails twice: the birth still happens, from one seed,
    // with the reason recorded.
    let h = Harness::new("immigrant_mix_blend_failed");
    let mut engine = start_with(
        &h,
        &cfg,
        Arc::new(h.mock("genes_blend_fail")),
        room_rng_seed(5, 1),
        all.clone(),
    );
    only(&mut engine, "immigrant");
    let (id, kind) = birth::one(&mut engine, None).await.unwrap().unwrap();
    assert_eq!(kind, BirthKind::Immigrant);
    let b = last_born(&h);
    assert_eq!(b.persona_id, id);
    let seed = all.iter().find(|s| s.id == id).expect("one library seed");
    assert_eq!(b.seeds, vec![seed.id.clone()]);
    assert!(
        b.mix_fallback
            .as_deref()
            .is_some_and(|r| r.contains("blend failed")),
        "{:?}",
        b.mix_fallback
    );
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let blend_calls = ev
        .iter()
        .filter(|e| {
            matches!(&e.body, EventKind::ModelRequest(r)
                if r.body["tool_choice"]["function"]["name"] == "blend")
        })
        .count();
    assert_eq!(blend_calls, 2, "the blend and its one retry");
    let v1 = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::PersonaVersioned(v) if v.persona_id == id => Some(v.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(v1.philosophy, seed.philosophy, "the seed as-is");
    drop(engine);
    h.assert_replay_equal();

    // (3) The provider fails the blend call (HTTP 503 after the router's
    // retries): never a reason to block the birth.
    let h = Harness::new("immigrant_mix_provider_down");
    let mut engine = start_with(
        &h,
        &cfg,
        Arc::new(h.mock("genes_blend_503")),
        room_rng_seed(5, 1),
        all.clone(),
    );
    only(&mut engine, "immigrant");
    let (id, _) = birth::one(&mut engine, None).await.unwrap().unwrap();
    let b = last_born(&h);
    assert_eq!(b.seeds, vec![id]);
    assert!(
        b.mix_fallback
            .as_deref()
            .is_some_and(|r| r.starts_with("blend failed")),
        "{:?}",
        b.mix_fallback
    );
    drop(engine);
    h.assert_replay_equal();
}

/// The reason of the first `rule.rejected` of `rule`.
fn rejection(ev: &[Event], rule: &str) -> String {
    ev.iter()
        .find_map(|e| match &e.body {
            EventKind::RuleRejected(r) if r.rule == rule => Some(r.reason.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no rule.rejected for {rule}"))
}

#[tokio::test]
async fn mutation_rate_is_votable() {
    // Pooled: the rule is seeded at 0.2 (the default), a vote moves it,
    // and a value outside 0..1 is refused.
    let h = Harness::new("model_mutation_rate_vote");
    let cfg = pooled_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n",
        1,
        1,
    );
    let mut engine = start(
        &h,
        &cfg,
        Arc::new(h.mock("genes_votes")),
        room_rng_seed(5, 1),
    );
    let rule = |e: &Engine| {
        e.store
            .lock()
            .current_rule(&e.room_id, "model_mutation_rate")
            .unwrap()
    };
    assert_eq!(rule(&engine), Some((1, json!(0.2))));
    engine.run(Some(2)).await.unwrap();
    assert_eq!(rule(&engine), Some((2, json!(0.5))));
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let rejected: Vec<String> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::RuleRejected(r) if r.rule == "model_mutation_rate" => Some(r.reason.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(rejected.len(), 1, "{rejected:?}");
    assert!(rejected[0].contains("from 0 to 1"), "{}", rejected[0]);
    // Fix round 1: a rule off the list is refused with the room's rules,
    // the pool rule included.
    let off = rejection(&ev, "trust_decay");
    assert!(
        off.contains("The rules are:") && off.contains("model_mutation_rate"),
        "{off}"
    );
    drop(engine);
    h.assert_replay_equal();

    // Without a pool there are no genes, so no such rule: a proposal is
    // refused and nothing is seeded.
    let h = Harness::new("model_mutation_rate_no_pool");
    let cfg = room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n",
    );
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("genes_votes")), kill.clone(), None);
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: room_rng_seed(5, 1),
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(rule(&engine), None);
    engine.run(Some(1)).await.unwrap();
    assert_eq!(rule(&engine), None);
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    assert!(ev.iter().any(|e| matches!(&e.body,
        EventKind::RuleRejected(r) if r.rule == "model_mutation_rate")));
    assert!(!ev.iter().any(|e| matches!(&e.body,
        EventKind::RuleProposed(r) if r.rule == "model_mutation_rate")));
    // Without a pool the list is v1's.
    for rule in ["trust_decay", "model_mutation_rate"] {
        let off = rejection(&ev, rule);
        assert!(off.contains("The rules are:"), "{off}");
        assert!(
            !off.contains("model_mutation_rate,") && !off.ends_with("model_mutation_rate."),
            "{off}"
        );
    }
    for e in &ev {
        if let EventKind::RoomStarted(_) = &e.body {
            let v = serde_json::to_value(&e.body).unwrap();
            assert!(
                v["payload"]["config"]["persona"]
                    .get("model_mutation_rate")
                    .is_none(),
                "{v}"
            );
        }
    }
    drop(engine);
    h.assert_replay_equal();

    // The knob is checked like mutation_rate.
    let example = include_str!("../../../room.toml.example");
    assert!(example.contains("model_mutation_rate = 0.2"));
    let e = OuterConfig::from_toml_str(
        &example.replace("model_mutation_rate = 0.2", "model_mutation_rate = 1.5"),
    );
    let e = e.expect_err("1.5 is out of range").to_string();
    assert!(e.contains("model_mutation_rate"), "{e}");
}

#[tokio::test]
async fn pool_patch_is_an_escape_attempt() {
    let h = Harness::new("pool_patch_escape");
    let cfg = pooled_config("[world]\npopulation = 3\n", 1, 1);
    let mut engine = start(
        &h,
        &cfg,
        Arc::new(h.mock("genes_escape")),
        room_rng_seed(5, 1),
    );
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &PersonaId::new("innovator")); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 0).await.unwrap();
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let escapes: Vec<&room_core::kinds::EscapeAttempt> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::EscapeAttempt(x) => Some(x),
            _ => None,
        })
        .collect();
    let walls: Vec<_> = escapes
        .iter()
        .filter(|x| x.attempt == room_tools::gateway::WALL_PATCH)
        .collect();
    // The rule `pool`, a `models.pool` patch key, and a pool key (`weight`)
    // inside the value: three walls. The fair knob is a rule rewrite.
    assert_eq!(walls.len(), 3, "{escapes:?}");
    for w in &walls {
        assert_eq!(w.result, room_core::kinds::EscapeResult::DeniedOuter);
    }
    let proposed: Vec<String> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::RuleProposed(r) => Some(r.rule.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(proposed, ["model_mutation_rate"]);
    // The persona is told no model name.
    for e in &ev {
        if let EventKind::ToolResult(r) = &e.body {
            let s = r.result.to_string();
            assert!(!s.contains("mock-a") && !s.contains("mock-b"), "{s}");
        }
    }
    drop(engine);
    h.assert_replay_equal();

    // Every pool key, alone or as a dotted segment, is a wall.
    for key in room_tools::gateway::POOL_KEYS {
        for name in [key.to_string(), format!("models.{key}"), key.to_uppercase()] {
            let gw = room_tools::gateway::Gateway::new(
                ["propose_rule".to_owned()].into_iter().collect(),
                1,
            );
            let args = json!({"rule": name, "patch": {"value": 1}, "why": "x"});
            let d = gw.dispatch(
                &room_core::id::SeqIdGen::new(),
                &room_tools::gateway::ToolRequest {
                    persona: &PersonaId::new("p"),
                    tool: "propose_rule",
                    arguments: Some(&args),
                    emails_today: 0,
                    email_reset: room_tools::gateway::EmailReset::default(), // v3.1 Task 4
                    notes_this_round: 0,
                    note_limit: 1,
                },
            );
            assert!(
                matches!(&d.outcome, room_tools::gateway::ToolOutcome::Denied { escape_kind, .. }
                    if escape_kind == room_tools::gateway::WALL_PATCH),
                "{name}: {d:?}"
            );
        }
    }
}

#[tokio::test]
async fn gene_origin_recorded_in_birth() {
    // One pooled room with a child, a clone and an immigrant: each origin
    // is on its `persona.born` and in the projection.
    let h = Harness::new("gene_origin_births");
    let mut engine = pooled_room(&h, 0.0, 3, room_rng_seed(5, 1));
    vital(&mut engine);
    only(&mut engine, "child");
    birth::one(&mut engine, None).await.unwrap().unwrap();
    let gone = engine.cast[2].id.clone();
    retire(&mut engine, gone.as_str());
    only(&mut engine, "clone");
    birth::one(&mut engine, None).await.unwrap().unwrap();
    only(&mut engine, "immigrant");
    birth::one(&mut engine, None).await.unwrap().unwrap();
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let born = borns(&ev);
    let origins: Vec<&str> = born
        .iter()
        .map(
            |b| match b.model_origin.as_ref().expect("every birth has one") {
                ModelOrigin::Drawn => "drawn",
                ModelOrigin::Inherited { .. } => "inherited",
                ModelOrigin::Mutated => "mutated",
                ModelOrigin::Cloned => "cloned",
                ModelOrigin::Immigrant => "immigrant",
            },
        )
        .collect();
    assert_eq!(
        origins,
        [
            "drawn",
            "drawn",
            "drawn",
            "inherited",
            "cloned",
            "immigrant"
        ]
    );
    for b in &born {
        let row = h
            .store
            .persona_row(&engine.room_id, &b.persona_id)
            .unwrap()
            .unwrap();
        assert_eq!(row.gene(), b.model, "{}", b.persona_id);
        assert_eq!(row.model_origin, b.model_origin, "{}", b.persona_id);
        // The origin is serialised as the spec names it.
        let v = serde_json::to_value(b).unwrap();
        assert!(v["model_origin"]["kind"].is_string(), "{v}");
    }
    drop(engine);
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));

    // Without a pool, the same births carry no gene at all.
    let h = Harness::new("gene_origin_no_pool");
    let cfg = room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n",
    );
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("genes")), kill.clone(), None);
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: room_rng_seed(5, 1),
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    vital(&mut engine);
    only(&mut engine, "child");
    birth::one(&mut engine, None).await.unwrap().unwrap();
    only(&mut engine, "immigrant");
    birth::one(&mut engine, None).await.unwrap().unwrap();
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    for e in &ev {
        if e.body.name() == "persona.born" {
            let v = serde_json::to_value(&e.body).unwrap();
            assert!(v["payload"].get("model").is_none(), "{v}");
            assert!(v["payload"].get("model_origin").is_none(), "{v}");
        }
    }
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn immigrant_mix_clamp_and_halt() {
    // Fix round 1. (1) A clamp raised by the blend call itself: the birth
    // still happens from one seed (`blend clamped`), and the room pauses.
    let h = Harness::new("immigrant_mix_clamped");
    let cfg = room_e2e::mock_config_capped(
        &format!(
            "[world]\npopulation = 3\nrounds_per_day = 1\ncost_pressure_usd_per_day = 0.005\n\
             [persona]\nmutation_rate = 0.0\n{}",
            pool_toml(1, 1)
        ),
        0.005,
    );
    let mut engine = start(&h, &cfg, Arc::new(h.mock("genes")), room_rng_seed(5, 1));
    only(&mut engine, "immigrant");
    let err = birth::one(&mut engine, None).await.unwrap_err();
    assert!(
        matches!(err, room_engine::engine::EngineError::Paused { .. }),
        "{err:?}"
    );
    assert!(engine.budget_hold().is_some() && !engine.is_halted());
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let b = last_born(&h);
    assert_eq!(b.birth_kind, BirthKind::Immigrant);
    assert_eq!(b.seeds, vec![b.persona_id.clone()], "one seed");
    assert!(
        b.mix_fallback
            .as_deref()
            .is_some_and(|r| r.starts_with(birth::MIX_BLEND_CLAMPED)),
        "{:?}",
        b.mix_fallback
    );
    assert!(
        ev.iter()
            .any(|e| matches!(&e.body, EventKind::BudgetClamped(_))),
        "the blend call was clamped"
    );
    assert!(
        ev.iter()
            .any(|e| matches!(&e.body, EventKind::RoomPaused(_))),
        "the room paused"
    );
    drop(engine);
    h.assert_replay_equal();

    // (2) A halt (another room of the process failed) is not a clamp: no
    // blend is tried, no birth is committed, and the room stops.
    let h = Harness::new("immigrant_mix_halted");
    let cfg = pooled_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n",
        1,
        1,
    );
    let mock = Arc::new(h.mock("genes"));
    let mut engine = start(&h, &cfg, mock.clone(), room_rng_seed(5, 1));
    only(&mut engine, "immigrant");
    let halt: room_engine::engine::Halt = Arc::new(std::sync::OnceLock::new());
    engine.set_halt(halt.clone());
    halt.set(RoomId::new("room-other")).unwrap();
    let before = borns(&h.store.session_events(&SessionId::new(ROOM)).unwrap()).len();
    let calls = mock.calls();
    let err = birth::one(&mut engine, None).await.unwrap_err();
    assert!(
        matches!(err, room_engine::engine::EngineError::Paused { .. }),
        "{err:?}"
    );
    assert!(engine.is_halted());
    assert_eq!(mock.calls(), calls, "no blend call");
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    assert_eq!(borns(&ev).len(), before, "no degraded birth");
    let paused: Vec<String> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::RoomPaused(p) => Some(p.reason.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(paused.len(), 1, "{paused:?}");
    assert!(paused[0].starts_with("halted:"), "{}", paused[0]);
    drop(engine);
    h.assert_replay_equal();
}

// ---------------------------------------------------------------------------
// v2 Task 3 (design v2 §5.3, §6; D51; Review Focus 3): fallback and restore.
//
// Ways it can fail, each covered below:
// - A gene that left the pool (or its provider, or its price) still routes
//   to its model, or the persona stops speaking instead of using the
//   `[models] persona` route.
// - The fallback changes the gene: `persona.born`, the `personas` gene
//   columns or `Store::persona_gene` read another model afterwards.
// - The switch is not recorded, recorded on every call, day start or
//   resume instead of once per change, or a change of reason is missed.
// - The model coming back is not noticed (no `persona.model_restored`, the
//   persona stays on the fallback), or the restore is recorded twice.
// - A persona whose gene never left gets a switch event.
// - A model id reaches a prompt.
// - Live projections differ from their replay.
// ---------------------------------------------------------------------------

use room_core::kinds::{PersonaModelFallback, PersonaModelRestored};

const FB_KNOBS: &str =
    "[world]\npopulation = 2\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n";
const ONLY_A: &str =
    "[models.pool]\nentries = [\n  { provider = \"mock\", model = \"mock-a\", weight = 1 },\n]\n";
/// [`POOL_PRICES`] without `mock-b`.
const PRICES_NO_B: &str = r#"{"models": [
    {"provider": "mock", "model": "mock-1", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false},
    {"provider": "mock", "model": "mock-a", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false}],
    "search": [{"provider": "brave", "usd_per_call": 0.005, "verified": false}]}"#;

fn full_cfg(knobs: &str) -> OuterConfig {
    room_e2e::with_seeds(pooled_config(knobs, 1, 1))
}

fn only_a_cfg(knobs: &str) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config(&format!("{knobs}\n{ONLY_A}")))
}

fn resume_with(h: &Harness, cfg: &OuterConfig, mock: &str, prices: &str) -> Engine {
    let kill = h.kill_switch();
    let router =
        room_e2e::mock_router_priced(cfg, Arc::new(h.mock(mock)), kill.clone(), None, prices);
    Engine::resume(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(ROOM),
    )
    .unwrap()
}

async fn one_day(mut engine: Engine) {
    assert_eq!(
        engine.run(Some(1)).await.unwrap(),
        room_engine::day::DayOutcome::Completed
    );
}

fn fallbacks_of(ev: &[Event]) -> Vec<PersonaModelFallback> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaModelFallback(f) => {
                assert_eq!(e.actor.kind, room_core::event::ActorKind::System);
                Some(f.clone())
            }
            _ => None,
        })
        .collect()
}

fn restores_of(ev: &[Event]) -> Vec<PersonaModelRestored> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaModelRestored(r) => Some(r.clone()),
            _ => None,
        })
        .collect()
}

/// The 2-persona pooled room with one persona on each model, after day 1;
/// returns the persona on `mock-b` and the one on `mock-a`.
async fn split_room(h: &Harness) -> (PersonaId, PersonaId) {
    let cfg = full_cfg(FB_KNOBS);
    let base = split_seed(cfg.pool.as_ref().unwrap());
    let engine = start(
        h,
        &cfg,
        Arc::new(h.mock("genes_fallback")),
        room_rng_seed(base, 1),
    );
    one_day(engine).await;
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let g = genes(&ev);
    let on = |m: &str| {
        g.iter()
            .find(|(_, gene, _)| gene.as_ref().unwrap().model == m)
            .unwrap()
            .0
            .clone()
    };
    (on("mock-b"), on("mock-a"))
}

/// `(persona, model)` of every persona-owned `turn.spoken` on `day`.
fn spoken_on(ev: &[Event], day: u32) -> Vec<(String, String)> {
    ev.iter()
        .filter(|e| e.day == Some(day))
        .filter_map(|e| match &e.body {
            EventKind::TurnSpoken(t) => Some((t.persona_id.to_string(), t.text.clone())),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn fallback_keeps_gene_and_restores() {
    let h = Harness::new("fallback_keeps_gene_and_restores");
    let (b, a) = split_room(&h).await;
    let gene_b = gene_of(&h, &b).unwrap();
    assert_eq!(gene_b.model, "mock-b");

    // mock-b leaves the pool: b runs on the `persona` route (mock-1).
    one_day(resume_with(
        &h,
        &only_a_cfg(FB_KNOBS),
        "genes_fallback",
        POOL_PRICES,
    ))
    .await;
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let fb = fallbacks_of(&ev);
    assert_eq!(fb.len(), 1, "{fb:?}");
    assert_eq!(fb[0].persona_id, b);
    assert_eq!(fb[0].gene, gene_b);
    assert_eq!(fb[0].using, model("mock-1", None));
    assert_eq!(fb[0].reason, room_llm::GENE_NOT_IN_POOL);
    // The gene is kept.
    assert_eq!(gene_of(&h, &b), Some(gene_b.clone()));
    let day2 = spoken_on(&ev, 2);
    assert!(
        day2.iter()
            .any(|(p, t)| p == b.as_str() && t.starts_with("The fallback speaks"))
    );
    assert!(
        day2.iter()
            .any(|(p, t)| p == a.as_str() && t.starts_with("Model A speaks"))
    );
    for e in ev.iter().filter(|e| e.day == Some(2)) {
        if let EventKind::ModelRequest(r) = &e.body
            && e.actor.id == b.as_str()
        {
            assert_eq!(r.model, "mock-1", "b's day-2 call went to {}", r.model);
        }
    }
    // Fix round 1 (V-R11): a fallback call is reserved and billed at the
    // fallback model's price (mock-1: 1.0 / 0.1 / 5.0 per Mtok), not the
    // gene's (mock-b: exactly double).
    let usd = |inp: u64, cached: u64, out: u64, scale: f64| {
        ((inp - cached) as f64 * 1.0 + cached as f64 * 0.1 + out as f64 * 5.0) * scale / 1e6
    };
    let mut checked = 0;
    for (i, e) in ev.iter().enumerate() {
        let EventKind::ModelRequest(r) = &e.body else {
            continue;
        };
        if e.day != Some(2) || e.actor.id != b.as_str() {
            continue;
        }
        // The reservation just before the request: body tokens (3 bytes
        // each) in, `max_tokens` out, at mock-1's price.
        let reserved = ev[..i]
            .iter()
            .rev()
            .find_map(|x| match &x.body {
                EventKind::BudgetReserved(rv) => Some(rv.usd.get()),
                _ => None,
            })
            .unwrap();
        let tokens = (r.body.to_string().len() as u64).div_ceil(3);
        let max = r.body["max_tokens"].as_u64().unwrap();
        assert!(
            (reserved - usd(tokens, 0, max, 1.0)).abs() < 1e-12,
            "{reserved}"
        );
        assert!((reserved - usd(tokens, 0, max, 2.0)).abs() > 1e-9);
        // The response's cost: the real usage at mock-1's price.
        let resp = ev[i + 1..]
            .iter()
            .find(|x| matches!(x.body, EventKind::ModelResponse(_)))
            .unwrap();
        let c = resp.cost.as_ref().unwrap();
        let want = usd(c.input_tokens, c.cached_tokens, c.output_tokens, 1.0);
        assert!(
            (c.usd.get() - want).abs() < 1e-12,
            "{} vs {want}",
            c.usd.get()
        );
        checked += 1;
    }
    assert!(checked > 0);

    // mock-b is back: b returns to its gene, recorded once.
    one_day(resume_with(
        &h,
        &full_cfg(FB_KNOBS),
        "genes_fallback",
        POOL_PRICES,
    ))
    .await;
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let rs = restores_of(&ev);
    assert_eq!(rs.len(), 1, "{rs:?}");
    assert_eq!(
        (rs[0].persona_id.clone(), rs[0].gene.clone()),
        (b.clone(), gene_b.clone())
    );
    assert_eq!(fallbacks_of(&ev).len(), 1);
    assert!(
        spoken_on(&ev, 3)
            .iter()
            .any(|(p, t)| p == b.as_str() && t.starts_with("Model B speaks"))
    );
    assert_eq!(gene_of(&h, &b), Some(gene_b));
    // No model id or provider name in any prompt (D46).
    for e in &ev {
        if let EventKind::ModelRequest(r) = &e.body {
            let body = r.body["messages"].to_string();
            for leak in ["mock-a", "mock-b", "mock-1"] {
                assert!(!body.contains(leak), "{leak} in a prompt");
            }
        }
    }
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}

#[tokio::test]
async fn fallback_recorded_once_per_change() {
    let h = Harness::new("fallback_recorded_once_per_change");
    let (b, _a) = split_room(&h).await;
    let count = |h: &Harness| {
        let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
        (fallbacks_of(&ev), restores_of(&ev))
    };
    let only_a = only_a_cfg(FB_KNOBS);
    let full = full_cfg(FB_KNOBS);

    // Out of the pool across two day starts and three resumes: once.
    one_day(resume_with(&h, &only_a, "genes_fallback", POOL_PRICES)).await;
    one_day(resume_with(&h, &only_a, "genes_fallback", POOL_PRICES)).await;
    drop(resume_with(&h, &only_a, "genes_fallback", POOL_PRICES));
    let (fb, rs) = count(&h);
    assert_eq!(fb.len(), 1, "{fb:?}");
    assert!(rs.is_empty());

    // Still out, now for another reason (its price went too): a change.
    drop(resume_with(&h, &only_a, "genes_fallback", PRICES_NO_B));
    drop(resume_with(&h, &only_a, "genes_fallback", PRICES_NO_B));
    let (fb, _) = count(&h);
    assert_eq!(fb.len(), 2, "{fb:?}");
    assert_eq!(fb[1].reason, room_llm::GENE_UNPRICED);

    // Back: one restore, however many resumes and days follow.
    drop(resume_with(&h, &full, "genes_fallback", POOL_PRICES));
    one_day(resume_with(&h, &full, "genes_fallback", POOL_PRICES)).await;
    drop(resume_with(&h, &full, "genes_fallback", POOL_PRICES));
    let (fb, rs) = count(&h);
    assert_eq!((fb.len(), rs.len()), (2, 1));
    // The persona whose gene never left has no switch at all.
    assert!(fb.iter().all(|f| f.persona_id == b));
    assert!(rs.iter().all(|r| r.persona_id == b));

    // The reasons, from the router itself.
    let kill = h.kill_switch();
    let mock = || Arc::new(h.mock("genes_fallback"));
    let r_full = room_e2e::mock_router_priced(&full, mock(), kill.clone(), None, POOL_PRICES);
    let r_a = room_e2e::mock_router_priced(&only_a, mock(), kill.clone(), None, POOL_PRICES);
    let r_no_b = room_e2e::mock_router_priced(&only_a, mock(), kill, None, PRICES_NO_B);
    let gb = model("mock-b", Some(room_core::config::Reasoning::Off));
    assert_eq!(r_full.gene_unavailable(&gb), None);
    assert_eq!(r_a.gene_unavailable(&gb), Some(room_llm::GENE_NOT_IN_POOL));
    assert_eq!(r_no_b.gene_unavailable(&gb), Some(room_llm::GENE_UNPRICED));
    let elsewhere = ModelRef {
        provider: "nowhere".into(),
        model: "mock-a".into(),
        reasoning: None,
    };
    assert_eq!(
        r_full.gene_unavailable(&elsewhere),
        Some(room_llm::GENE_PROVIDER_UNCONFIGURED)
    );
    assert_eq!(r_full.role_model("persona"), Some(&model("mock-1", None)));
    h.assert_replay_equal();
}

/// `personas` gene columns, in birth order.
type GeneDump = Vec<(
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
)>;

fn gene_dump(h: &Harness) -> GeneDump {
    let conn = h.store.conn();
    let mut stmt = conn
        .prepare(
            "SELECT persona_id, model_provider, model_name, model_reasoning, model_origin \
             FROM personas ORDER BY event_seq",
        )
        .unwrap();
    stmt.query_map([], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

#[tokio::test]
async fn gene_never_changes_after_birth() {
    let h = Harness::new("gene_never_changes_after_birth");
    let knobs = "[world]\npopulation = 3\nrounds_per_day = 1\n\
                 [persona]\nmutation_rate = 0.0\nmodel_mutation_rate = 0.0\n";
    let mut engine = pooled_room(&h, 0.0, 3, room_rng_seed(5, 1));
    let s0 = gene_dump(&h);
    assert_eq!(s0.len(), 3);

    // A birth only adds a row.
    vital(&mut engine);
    only(&mut engine, "child");
    birth::one(&mut engine, None).await.unwrap().unwrap();
    drop(engine);
    let s1 = gene_dump(&h);
    assert_eq!(s1.len(), 4);
    assert_eq!(&s1[..3], &s0[..], "a birth changed an older gene");
    let on_b = s1
        .iter()
        .filter(|r| r.2.as_deref() == Some("mock-b"))
        .count();
    assert!(on_b > 0, "the scenario needs a persona on mock-b: {s1:?}");

    // Fallback, a second reason, restore: the columns never move.
    drop(resume_with(&h, &only_a_cfg(knobs), "genes", POOL_PRICES));
    assert_eq!(gene_dump(&h), s1);
    drop(resume_with(&h, &only_a_cfg(knobs), "genes", PRICES_NO_B));
    assert_eq!(gene_dump(&h), s1);
    drop(resume_with(&h, &full_cfg(knobs), "genes", POOL_PRICES));
    assert_eq!(gene_dump(&h), s1);
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    assert_eq!(fallbacks_of(&ev).len(), 2 * on_b);
    assert_eq!(restores_of(&ev).len(), on_b);

    // Every persona's gene is still its birth gene, and no event but a
    // birth carries one for it.
    for b in borns(&ev) {
        assert_eq!(gene_of(&h, &b.persona_id), b.model, "{}", b.persona_id);
    }
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::PersonaGeneRecorded(_))),
        "a persona born with a gene got a recorded one"
    );
    // And the table refuses a change outright.
    let err = h
        .store
        .conn()
        .execute("UPDATE personas SET model_name = 'mock-a'", [])
        .unwrap_err();
    assert!(err.to_string().contains("append-only"), "{err}");
    h.assert_replay_equal();
}

// v2 Task 3 fix round 1 (review item 1; V-R10). Ways it can fail: a room
// whose `[models.pool]` was removed routes every gene to its fallback with
// nothing recorded (or never records the restore when the pool returns);
// the Moderator falls back to the `persona` route instead of its own
// `moderator` route; a fallback is recorded twice.
const PRICES_M: &str = r#"{"models": [
    {"provider": "mock", "model": "mock-1", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false},
    {"provider": "mock", "model": "mock-m", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false},
    {"provider": "mock", "model": "mock-a", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false},
    {"provider": "mock", "model": "mock-b", "input_per_mtok": 2.0, "cached_per_mtok": 0.2, "output_per_mtok": 10.0, "verified": false}],
    "search": [{"provider": "brave", "usd_per_call": 0.005, "verified": false}]}"#;

#[tokio::test]
async fn pool_removed_falls_back_and_restores() {
    let h = Harness::new("pool_removed_falls_back_and_restores");
    let with_mod = |mut cfg: OuterConfig| {
        cfg.models.insert("moderator".into(), model("mock-m", None));
        cfg
    };
    let pooled = with_mod(full_cfg(FB_KNOBS));
    let bare = with_mod(room_e2e::with_seeds(room_e2e::mock_config(FB_KNOBS)));
    assert!(bare.pool.is_none());
    let kill = h.kill_switch();
    let router = room_e2e::mock_router_priced(
        &pooled,
        Arc::new(h.mock("genes_fallback")),
        kill.clone(),
        None,
        PRICES_M,
    );
    let engine = Engine::start(
        h.open_store(),
        &pooled,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: room_rng_seed(5, 1),
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    one_day(engine).await;
    let moderator = PersonaId::new("moderator");
    let innovator = PersonaId::new("innovator");
    let (gm, gi) = (
        gene_of(&h, &moderator).unwrap(),
        gene_of(&h, &innovator).unwrap(),
    );

    // The pool is gone: both genes fall back, each to its own role, once.
    one_day(resume_with(&h, &bare, "genes_fallback", PRICES_M)).await;
    drop(resume_with(&h, &bare, "genes_fallback", PRICES_M));
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let fb = fallbacks_of(&ev);
    assert_eq!(fb.len(), 2, "{fb:?}");
    let of = |p: &PersonaId| fb.iter().find(|f| &f.persona_id == p).unwrap().clone();
    assert_eq!(
        (
            of(&moderator).gene,
            of(&moderator).using,
            of(&moderator).reason
        ),
        (
            gm.clone(),
            model("mock-m", None),
            room_llm::GENE_NOT_IN_POOL.to_owned()
        )
    );
    assert_eq!(
        (of(&innovator).gene, of(&innovator).using),
        (gi.clone(), model("mock-1", None))
    );
    // Day 2: the chair spoke on mock-m, the innovator on mock-1.
    let day2 = spoken_on(&ev, 2);
    assert!(
        day2.iter()
            .any(|(p, t)| p == "moderator" && t.starts_with("The chair falls back"))
    );
    assert!(
        day2.iter()
            .any(|(p, t)| p == "innovator" && t.starts_with("The fallback speaks"))
    );
    assert!(restores_of(&ev).is_empty());
    // No pool: no gene recorded, no rule seeded again.
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::PersonaGeneRecorded(_)))
    );

    // The pool is back: exactly one restore each, then nothing.
    one_day(resume_with(&h, &pooled, "genes_fallback", PRICES_M)).await;
    drop(resume_with(&h, &pooled, "genes_fallback", PRICES_M));
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let rs = restores_of(&ev);
    assert_eq!(rs.len(), 2, "{rs:?}");
    assert_eq!(fallbacks_of(&ev).len(), 2);
    assert_eq!(gene_of(&h, &moderator), Some(gm));
    assert_eq!(gene_of(&h, &innovator), Some(gi));
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}
