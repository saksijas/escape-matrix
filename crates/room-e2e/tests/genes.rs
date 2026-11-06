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
    assert_eq!(router.persona_route(None), Route::Role("persona".into()));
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
    take_turn(&mut engine, &PersonaId::new("innovator"), 0, None)
        .await
        .unwrap();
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
    assert_eq!(ok.persona_route(Some(&a)), Route::Gene(a.clone()));
    let gone = model("mock-z", None);
    assert_eq!(
        ok.persona_route(Some(&gone)),
        Route::Fallback { gene: gone.clone() }
    );
}
