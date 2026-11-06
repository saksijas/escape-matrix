//! v2 acceptance (design v2 §7; plan Task 7): three rooms × ten sim days
//! on the mock, every v2 feature live at once, in one `room.db` with one
//! budget gate, three `room run`s:
//!
//! - days 1–4 on a two-model pool (`vx-lark-2` weight 2, `vx-wren-5`
//!   weight 1, `reasoning = "off"`);
//! - days 5–7 with `vx-wren-5` taken out of the pool: its living personas
//!   fall back to their role's model (`persona.model_fallback`);
//! - days 8–10 with it back: they return to their gene
//!   (`persona.model_restored`).
//!
//! The supervisor runs on its own `[models] supervisor` role and the
//! chronicler on its own `[models] chronicler` role (PR #20); embeddings
//! are on. The fixture (`acceptance_v2.mock.json`) makes nobody ever
//! rewrite, so every persona with three vitality days is nominated, except
//! for three days after an `evolving` verdict (the cooldown); the judge
//! says `evolving`, except on days 4, 5 and 8, when every nominee but the
//! innovator and the moderator is `stagnant`. At most one a room a day
//! retires (the cap); the nominees after it are `stagnation.deferred`.
//! The refills are children (some with a mutated gene), clones and mixed
//! newcomers. On day 6 the innovator and the moderator, related since day
//! 1, choose a child together. (v2 final fix wave: the base seed is 12
//! and the judge is stagnant on day 5 too, so the capped run still seats
//! a mixed newcomer.)
//!
//! Ways it can fail, each covered below:
//! - A room's log does not replay to exactly its own rows, or the whole
//!   log does not replay to the DB byte for byte.
//! - The spend is over a cap at some point of the log, a grant did not
//!   fit, a clamp did, or a reservation is never (or twice) settled.
//! - A row was updated or deleted, or a table lacks its append-only
//!   triggers.
//! - A key reaches the DB, the log, an export, a report or a web page; or
//!   the sentinel keys never reached the provider (a vacuous check).
//! - A model id or a provider name (embeddings included) reaches any
//!   recorded request body outside its top-level `model` (D46).
//! - A v2 feature silently stops being exercised: no mutated gene, no
//!   mixed newcomer, no chosen birth, no `evolving` verdict, no supervised
//!   retirement, no fallback or no restore, the chronicler or the
//!   supervisor not on its own role, a persona call not on a gene (or its
//!   fallback), no embedding; or any judge, reflection or audit fails.

mod common;

use std::collections::BTreeSet;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use common::{HOUR, append_only_held, files_under, no_model_in_requests, rows, walk_spend};
use room_core::config::OuterConfig;
use room_core::event::{Event, read_jsonl, write_jsonl};
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{
    BirthKind, BirthOrigin, EventKind, ModelOrigin, ModelPurpose, SupervisorVerdict,
};
use room_e2e::{Harness, NoSearch};
use room_engine::day::{DayOutcome, Wait};
use room_engine::engine::{Engine, Resumer, RoomSetup};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{Plan, RoomEnd, Stop, plan_rooms, run_rooms, verdict};
use room_llm::{BudgetGate, GateCaps, MockTransport, Router, Secrets};
use room_tools::KillSwitch;

const BASE_SEED: u64 = 12; // v2 final fix wave: 7 drew no mixed newcomer under the cap
/// Provider and model names no prompt holds by chance.
const PROVIDER: &str = "vexmoor";
/// The moderator's role model (and so the Moderator's fallback, V-R10).
const ROLE_MODEL: &str = "vx-kite-1";
/// The persona role's model: everyone else's fallback, and the blend's.
const PERSONA_MODEL: &str = "vx-finch-3";
const POOL_A: &str = "vx-lark-2";
const POOL_B: &str = "vx-wren-5";
const CHRONICLER: &str = "vx-owl-9";
const SUPERVISOR: &str = "vx-crane-4";
const EMBED: &str = "vx-embed-1";

// Sentinels: what the test's env holds. None may appear in any output.
const CHAT_KEY: &str = "sk-SENTINEL-chat-v2-4e1d";
const EMBED_KEY: &str = "sk-SENTINEL-embed-v2-93ab";
const SEARCH_KEY: &str = "SENTINEL-brave-v2-0c7f";

fn env(name: &str) -> Option<String> {
    Some(
        match name {
            "MOCK_API_KEY" => CHAT_KEY,
            "MOCK_EMBEDDINGS_KEY" => EMBED_KEY,
            "MOCK_SEARCH_KEY" => SEARCH_KEY,
            _ => return None,
        }
        .to_owned(),
    )
}

fn prices() -> String {
    let chat = |m: &str, k: f64| {
        format!(
            r#"{{"provider": "{PROVIDER}", "model": "{m}", "input_per_mtok": {k:?}, "cached_per_mtok": 0.1, "output_per_mtok": {o:?}, "verified": false}}"#,
            o = k * 5.0
        )
    };
    format!(
        r#"{{"models": [{}, {}, {}, {}, {}, {},
        {{"provider": "{e}", "model": "{EMBED}", "input_per_mtok": 0.02, "cached_per_mtok": 0.02, "output_per_mtok": 0.0, "verified": false}}],
        "search": [{{"provider": "brave", "usd_per_call": 0.005, "verified": false}}]}}"#,
        chat(ROLE_MODEL, 1.0),
        chat(PERSONA_MODEL, 1.0),
        chat(POOL_A, 1.0),
        chat(POOL_B, 2.0),
        chat(CHRONICLER, 1.0),
        chat(SUPERVISOR, 1.0),
        e = room_llm::EMBEDDINGS_PROVIDER,
    )
}

/// `room.toml` with the pool `pool` (each entry's model).
fn cfg(pool: &[&str]) -> OuterConfig {
    let entries: String = pool
        .iter()
        .map(|m| {
            let (w, r) = if *m == POOL_B {
                (1, ", reasoning = \"off\"")
            } else {
                (2, "")
            };
            format!("  {{ provider = \"{PROVIDER}\", model = \"{m}\", weight = {w}{r} }},\n")
        })
        .collect();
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
persona = {{ provider = "{PROVIDER}", model = "{PERSONA_MODEL}" }}
supervisor = {{ provider = "{PROVIDER}", model = "{SUPERVISOR}", reasoning = "off" }}
chronicler = {{ provider = "{PROVIDER}", model = "{CHRONICLER}" }}

[models.pool]
entries = [
{entries}]

[embeddings]
kind = "openai_compatible"
base_url = "mock://unused"
api_key_env = "MOCK_EMBEDDINGS_KEY"
model = "{EMBED}"
dimensions = 8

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
min_day_seconds = 0
[persona]
mutation_rate = 0.0
model_mutation_rate = 0.5
memory_retention_days = 30
[oversight]
chronicler = "on"
"#
    );
    room_e2e::with_seeds(OuterConfig::from_toml_str(&toml).expect("acceptance_v2 room.toml"))
}

/// What one `room run` process shares across its rooms.
struct Process {
    gate: BudgetGate,
    router: Arc<Router>,
    kill: Arc<KillSwitch>,
    mock: Arc<MockTransport>,
}

fn process(h: &Harness, cfg: &OuterConfig) -> Process {
    let kill = h.kill_switch();
    let mock = Arc::new(h.mock("acceptance_v2"));
    let keys = Secrets::from_lookup(cfg, env);
    Process {
        gate: BudgetGate::new(h.shared_store(), GateCaps::of(cfg)),
        router: Arc::new(room_e2e::mock_router_keyed(
            cfg,
            mock.clone(),
            kill.clone(),
            &prices(),
            PROVIDER,
            &keys,
        )),
        kill,
        mock,
    }
}

/// Starts or continues every planned room, as `room run` does.
fn engines(p: &Process, cfg: &OuterConfig, plan: &[Plan]) -> Vec<Engine> {
    plan.iter()
        .map(|plan| match plan {
            Plan::Start { room, index } => Engine::start_with_gate(
                p.gate.clone(),
                cfg,
                p.router.clone(),
                Arc::new(NoSearch),
                p.kill.clone(),
                RoomSetup {
                    room_id: room.clone(),
                    rng_seed: room_rng_seed(BASE_SEED, *index),
                    seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
                    nudge: None,
                },
            )
            .unwrap(),
            Plan::Continue(room) => Engine::resume_with_gate(
                p.gate.clone(),
                cfg,
                p.router.clone(),
                Arc::new(NoSearch),
                p.kill.clone(),
                room.clone(),
                Resumer::Restart,
            )
            .unwrap(),
            Plan::Ended { room } => panic!("{room} ended"),
        })
        .collect()
}

/// A wait advances the fake clock an hour and yields.
fn hour(
    h: &Harness,
) -> impl Fn(&RoomId, Wait) -> Pin<Box<dyn Future<Output = ()>>> + Clone + 'static {
    let clock = h.clock.clone();
    move |_, _| {
        clock.advance_millis(HOUR);
        Box::pin(tokio::task::yield_now())
    }
}

fn rooms() -> Vec<RoomId> {
    (1..=3).map(|i| RoomId::new(format!("room_{i}"))).collect()
}

fn room_events(h: &Harness, room: &RoomId) -> Vec<Event> {
    h.store
        .session_events(&SessionId::new(room.as_str()))
        .unwrap()
}

fn completed(ends: &[RoomEnd]) {
    for e in ends {
        assert_eq!(
            e.outcome.as_ref().map_err(ToString::to_string),
            Ok(&DayOutcome::Completed),
            "{}",
            e.room_id
        );
    }
    assert_eq!(
        verdict(ends.iter().map(RoomEnd::stop)),
        Some(Stop::Completed)
    );
}

/// One `room run` of `days` days on `cfg`.
async fn run(h: &Harness, cfg: &OuterConfig, days: u32, first: bool) {
    let p = process(h, cfg);
    let plan = plan_rooms(&h.store, cfg.knobs.world.room_cap, &[]).unwrap();
    if first {
        assert!(plan.iter().all(|p| matches!(p, Plan::Start { .. })));
    } else {
        assert_eq!(
            plan,
            rooms().into_iter().map(Plan::Continue).collect::<Vec<_>>()
        );
    }
    let ends = run_rooms(engines(&p, cfg, &plan), Some(days), hour(h)).await;
    completed(&ends);
    drop(ends);
    // The sentinel keys reached the provider (so "never recorded" below is
    // a real check).
    let auth = p.mock.last_request().unwrap().headers;
    assert!(
        auth.values()
            .any(|v| v.contains(CHAT_KEY) || v.contains(EMBED_KEY)),
        "{auth:?}"
    );
}

/// The routed model of a recorded request.
fn routed(e: &Event) -> Option<(&str, ModelPurpose)> {
    match &e.body {
        EventKind::ModelRequest(r) => Some((r.body.get("model")?.as_str()?, r.purpose)),
        _ => None,
    }
}

#[tokio::test]
async fn acceptance_v2() {
    let h = Harness::new("acceptance_v2");
    let full = cfg(&[POOL_A, POOL_B]);
    let only_a = cfg(&[POOL_A]);
    assert_eq!(full.knobs.world.room_cap, 3, "the v1 default");
    assert_eq!(full.chronicler_role(), "chronicler");
    assert_eq!(full.supervisor_role(), "supervisor");

    // ---- Three `room run`s: the pool, B out, B back. ----
    run(&h, &full, 4, true).await;
    let first_rows = rows(&h.store.dump().unwrap());
    let fallback_from = h.store.events(None).unwrap().len();
    run(&h, &only_a, 3, false).await;
    let restore_from = h.store.events(None).unwrap().len();
    run(&h, &full, 3, false).await;

    let all = h.store.events(None).unwrap();
    assert!(all.windows(2).all(|w| w[0].seq < w[1].seq));
    let n = |kind: &str| all.iter().filter(|e| e.body.name() == kind).count();

    // ---- Every room ran ten clean days. ----
    for room in rooms() {
        let ev = room_events(&h, &room);
        let n = |kind: &str| ev.iter().filter(|e| e.body.name() == kind).count();
        assert_eq!(n("day.ended"), 10, "{room}");
        assert!(n("memory.embedded") > 0, "{room}: memory vectors");
        assert!(n("supervisor.judged") > 0, "{room}: the supervisor ran");
    }
    for kind in [
        "supervisor.failed",
        "reflection.failed",
        "audit.failed",
        "room.paused",
    ] {
        assert_eq!(n(kind), 0, "{kind}");
    }

    // ---- Births: a mutated gene, a mixed newcomer, a chosen child. ----
    let born: Vec<(&Event, &room_core::kinds::PersonaBorn)> = all
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaBorn(b) if e.day.is_some() => Some((e, b)),
            _ => None,
        })
        .collect();
    assert!(
        born.iter().all(|(_, b)| b.model.is_some()),
        "every birth has a gene"
    );
    assert!(
        born.iter()
            .any(|(_, b)| matches!(b.model_origin, Some(ModelOrigin::Mutated))),
        "a mutated gene"
    );
    assert!(
        born.iter()
            .any(|(_, b)| b.birth_kind == BirthKind::Immigrant && b.seeds.len() == 2),
        "a mixed newcomer"
    );
    assert!(
        born.iter()
            .any(|(_, b)| b.origin == Some(BirthOrigin::Chosen)),
        "a chosen birth"
    );

    // ---- The supervisor: an `evolving` verdict, and a retirement only
    // where a nomination and a `stagnant` verdict agree. ----
    let judged = |v: SupervisorVerdict| {
        all.iter()
            .filter(move |e| matches!(&e.body, EventKind::SupervisorJudged(j) if j.verdict == v))
    };
    assert!(judged(SupervisorVerdict::Evolving).count() > 0);
    let stagnant: Vec<&Event> = judged(SupervisorVerdict::Stagnant).collect();
    let retired: Vec<&Event> = all
        .iter()
        .filter(|e| matches!(e.body, EventKind::PersonaRetired(_)))
        .collect();
    assert!(!retired.is_empty(), "a supervised retirement");
    // v2 final fix wave (C1): at most one a room a day, and deferrals.
    let mut per_day = BTreeSet::new();
    for r in &retired {
        assert!(
            per_day.insert((r.session_id.clone(), r.day)),
            "seq {}: a second stagnation retirement that day",
            r.seq
        );
    }
    assert!(n("stagnation.deferred") > 0, "the cap deferred someone");
    assert_eq!(retired.len(), stagnant.len());
    for r in &retired {
        let cause = r.caused_by.as_ref().expect("a retirement has a cause");
        let verdict = stagnant
            .iter()
            .find(|e| &e.id == cause)
            .unwrap_or_else(|| panic!("seq {}: retired without a stagnant verdict", r.seq));
        let EventKind::SupervisorJudged(j) = &verdict.body else {
            unreachable!()
        };
        assert!(
            all.iter().any(|e| e.seq < verdict.seq
                && e.session_id == verdict.session_id
                && matches!(&e.body, EventKind::StagnationNominated(s)
                    if s.persona_id == j.persona_id)),
            "{}: judged without a nomination",
            j.persona_id
        );
    }

    // ---- Fallback while B is out of the pool, restore when it is back. ----
    let fell: Vec<&Event> = all[fallback_from..restore_from]
        .iter()
        .filter(|e| matches!(e.body, EventKind::PersonaModelFallback(_)))
        .collect();
    assert!(!fell.is_empty(), "a fallback");
    for f in &fell {
        let EventKind::PersonaModelFallback(fb) = &f.body else {
            unreachable!()
        };
        assert_eq!(fb.gene.model, POOL_B);
        // V-R10: the Moderator falls back to its own role, others to `persona`.
        let role = if fb.persona_id.as_str() == "moderator" {
            ROLE_MODEL
        } else {
            PERSONA_MODEL
        };
        assert_eq!(fb.using.model, role, "{}", fb.persona_id);
        // v2 final fix wave (C1): with one retirement a day the judge's
        // stagnant days span the fallback window; a persona retired
        // there is never restored.
        let retired_meanwhile = all[fallback_from..restore_from].iter().any(|e| {
            e.session_id == f.session_id
                && matches!(&e.body, EventKind::PersonaRetired(r) if r.persona_id == fb.persona_id)
        });
        if retired_meanwhile {
            continue;
        }
        assert!(
            all[restore_from..]
                .iter()
                .any(|e| e.session_id == f.session_id
                    && matches!(&e.body, EventKind::PersonaModelRestored(r)
                    if r.persona_id == fb.persona_id)),
            "{} never restored",
            fb.persona_id
        );
    }
    assert!(
        all[restore_from..]
            .iter()
            .any(|e| matches!(e.body, EventKind::PersonaModelRestored(_))),
        "a restore"
    );
    assert_eq!(
        all[..fallback_from]
            .iter()
            .chain(&all[restore_from..])
            .filter(|e| matches!(e.body, EventKind::PersonaModelFallback(_)))
            .count(),
        0,
        "a fallback only while B is out"
    );

    // ---- Routing: chronicler and supervisor on their own roles, persona
    // calls on a gene (or, days 5–7, the fallback), embeddings on. ----
    let models_of = |actor: &str| -> BTreeSet<&str> {
        all.iter()
            .filter(|e| e.actor.id == actor)
            .filter_map(routed)
            .map(|(m, _)| m)
            .collect()
    };
    assert_eq!(models_of("chronicler"), BTreeSet::from([CHRONICLER]));
    assert_eq!(
        all.iter()
            .filter(|e| e.actor.id == "chronicler" && routed(e).is_some())
            .count(),
        30,
        "the chronicler told every room's every day"
    );
    assert_eq!(models_of("supervisor"), BTreeSet::from([SUPERVISOR]));
    let turns: BTreeSet<&str> = all
        .iter()
        .filter(|e| e.actor.kind == room_core::event::ActorKind::Persona)
        .filter_map(routed)
        .filter(|(_, p)| *p == ModelPurpose::Chat)
        .map(|(m, _)| m)
        .collect();
    assert!(
        turns.contains(POOL_A) && turns.contains(POOL_B),
        "{turns:?}"
    );
    assert!(
        all.iter()
            .filter_map(routed)
            .any(|(m, p)| m == EMBED && p == ModelPurpose::Embedding),
        "embed requests recorded"
    );

    // ---- D46: no model id or provider name in any request body. ----
    let (scanned, seen) = no_model_in_requests(
        &all,
        &[
            PROVIDER,
            ROLE_MODEL,
            PERSONA_MODEL,
            POOL_A,
            POOL_B,
            CHRONICLER,
            SUPERVISOR,
            EMBED,
            room_llm::EMBEDDINGS_PROVIDER,
        ],
    );
    assert!(scanned > 300, "only {scanned} requests");
    assert!(
        seen.contains(EMBED) && seen.contains(ROLE_MODEL) && seen.contains(PERSONA_MODEL),
        "{seen:?}"
    );

    // ---- Spend: never over any cap at any point of the log. ----
    walk_spend(&all, &GateCaps::of(&full), &rooms(), false);

    // ---- Replay: each room's events.jsonl alone, and all together. ----
    let bundles = h.dir.path().join("bundles");
    let mut per_room = vec![];
    for room in rooms() {
        let dir = bundles.join(room.as_str());
        room_engine::export::write_bundle(&h.store, &room, &dir).unwrap();
        let bytes = std::fs::read(dir.join("events.jsonl")).unwrap();
        assert_eq!(bytes, write_jsonl(&room_events(&h, &room)).unwrap());
        per_room.push(read_jsonl(&bytes).unwrap());
    }
    let joined: usize = per_room.iter().map(Vec::len).sum();
    assert_eq!(joined, all.len(), "every event belongs to one room");
    h.assert_rooms_replay_apart(&per_room);
    h.assert_replay_equal();
    let whole = h.dir.path().join("all");
    room_engine::export::write_all(&h.store, &whole).unwrap();

    // ---- No row was ever updated. ----
    let last = h.store.dump().unwrap();
    let lost: Vec<String> = first_rows.difference(&rows(&last)).cloned().collect();
    assert!(lost.is_empty(), "rows changed or removed: {lost:?}");
    append_only_held(&h, 20);
    assert_eq!(
        h.store.dump().unwrap(),
        last,
        "a rejected write changed a row"
    );

    // ---- No secret in any output. ----
    let mut outputs: Vec<(String, String)> = vec![
        ("room.db dump".into(), last),
        (
            "events".into(),
            String::from_utf8(write_jsonl(&all).unwrap()).unwrap(),
        ),
    ];
    let reports: Vec<PathBuf> = files_under(&h.dir.path().join("exports"));
    assert_eq!(reports.len(), 30, "10 reports per room: {reports:?}");
    for f in files_under(&bundles)
        .into_iter()
        .chain(files_under(&whole))
        .chain(reports)
    {
        outputs.push((
            f.display().to_string(),
            String::from_utf8(std::fs::read(&f).unwrap()).unwrap(),
        ));
    }
    outputs.extend(common::web_pages(&h, &rooms(), 1..=10, 60).await);
    for (name, text) in &outputs {
        for s in [CHAT_KEY, EMBED_KEY, SEARCH_KEY] {
            assert!(!text.contains(s), "{name} holds {s}");
        }
    }

    h.assert_db_artifact();
}
