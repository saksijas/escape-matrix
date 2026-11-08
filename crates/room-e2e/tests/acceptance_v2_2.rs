//! v2.2 acceptance (design v2.2 §5; plan Task 6): two rooms × twelve sim
//! days on the mock with the trait library, every v2.2 feature live at
//! once, in one `room.db` with one budget gate and two `room run`s (days
//! 1–6, then a restart for days 7–12).
//!
//! The fixture (`acceptance_v2_2.mock.json`) is keyed by day and slot, not
//! by persona, so it acts the same in both rooms:
//! - two beats a day and `speak_beats = 2`; on days 1 and 7 the first seat
//!   speaks and gives its other beat to the Moderator (`give_floor`). On
//!   day 1 that is the Innovator, so it has no voice left for beat 2 and
//!   the Moderator has a third; on day 7 the Moderator sits first, and its
//!   gift to itself is refused (nothing given);
//! - `stagnation_days = 2`; the supervisor judges the Moderator
//!   `evolving` always, and every other nominee `stagnant` on days 3, 5,
//!   7, 9 and 11 (`evolving` otherwise). At most one a room a day retires
//!   (the cap), and each retirement forces a birth: children (most),
//!   clones and mixed newcomers, each composed from its expressed atoms;
//! - `mutation_rate = 0.3`, so some births swap an allele;
//! - the chronicler is on, memories older than three days are distilled
//!   and the auditor judges the notes; news arrives on day 10 (the default
//!   cadence). Distil and audit replies are written by [`Scribe`] from the
//!   ids their prompt shows, so the fixture holds no memory id; so is each
//!   daily mutation (it names its day, so it always changes the text).
//!
//! Ways it can fail, each covered below:
//! - A v2.2 feature silently stops being exercised: no grandchild with a
//!   resurfaced recessive, no mutated allele, no strength rise (survival
//!   or parenthood) or fall (retirement), no `floor.given`, no persona out
//!   of voice (or one called after it ran out), no want line in a prompt.
//! - The whole-run G15 scan misses kinds of calls: no supervisor judge, no
//!   chronicle, no distil, no audit or no news in the run it scans.
//! - (G15) An atom id, a historical or archetype source name, a kind used
//!   as a label, or a drifted strength reaches any model request of the
//!   run (turns, reflections, compose, mutate, judge, chronicle, distil,
//!   audit, news days).
//! - A room's log does not replay to exactly its own rows, or the whole
//!   log does not replay to the DB byte for byte.
//! - The spend is over a cap at some point of the log.
//! - A row was updated or deleted, or a table lacks its triggers.
//! - A key reaches the DB, the log, an export, a report or a web page.
//! - A model id or a provider name reaches a recorded request body (D46).
//! - A daily report lacks its `## Traits` section.

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use common::{
    append_only_held, completed, files_under, hour, no_model_in_requests, no_secret_in,
    room_events, rows, walk_spend,
};
use room_core::config::OuterConfig;
use room_core::event::{ActorKind, Event, read_jsonl, write_jsonl};
use room_core::id::RoomId;
use room_core::kinds::{BirthKind, EventKind, SupervisorVerdict};
use room_core::search::BoxFuture;
use room_core::traits::{TraitKind, TraitLibrary};
use room_e2e::Harness;
use room_engine::engine::{Engine, Resumer, RoomSetup};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{Plan, plan_rooms, run_rooms};
use room_engine::search::FakeSearch;
use room_llm::{
    BudgetGate, CallKey, CallKind, GateCaps, HttpRequest, HttpResponse, HttpTransport,
    MockTransport, Router, Secrets, TransportError,
};
use serde_json::json;

const BASE_SEED: u64 = 21;
const DAYS: u32 = 12;
const FIRST_RUN: u32 = 6;
/// Provider and model names no prompt holds by chance.
const PROVIDER: &str = "vexmoor";
const ROLE_MODEL: &str = "vx-kite-1";
const PERSONA_MODEL: &str = "vx-finch-3";
const CHRONICLER: &str = "vx-owl-9";
const SUPERVISOR: &str = "vx-crane-4";

// Sentinels: what the test's env holds. None may appear in any output.
const CHAT_KEY: &str = "sk-SENTINEL-chat-v22-3b8e";
const SEARCH_KEY: &str = "SENTINEL-brave-v22-d41c";

fn env(name: &str) -> Option<String> {
    Some(
        match name {
            "MOCK_API_KEY" => CHAT_KEY,
            "MOCK_SEARCH_KEY" => SEARCH_KEY,
            _ => return None,
        }
        .to_owned(),
    )
}

fn prices() -> String {
    let chat = |m: &str| {
        format!(
            r#"{{"provider": "{PROVIDER}", "model": "{m}", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false}}"#
        )
    };
    format!(
        r#"{{"models": [{}, {}, {}, {}],
        "search": [{{"provider": "brave", "usd_per_call": 0.005, "verified": false}}]}}"#,
        chat(ROLE_MODEL),
        chat(PERSONA_MODEL),
        chat(CHRONICLER),
        chat(SUPERVISOR),
    )
}

fn cfg() -> OuterConfig {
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
supervisor = {{ provider = "{PROVIDER}", model = "{SUPERVISOR}" }}
chronicler = {{ provider = "{PROVIDER}", model = "{CHRONICLER}" }}

[search]
kind = "brave"
base_url = "mock://unused"
api_key_env = "MOCK_SEARCH_KEY"

[news]
enabled = true
loop_threshold = 1.0

[paths]
db = "room.db"
exports = "exports"
kill_file = "KILL"

[world]
room_cap = 2
population = 4
rounds_per_day = 2
speak_beats = 2
min_day_seconds = 0
[persona]
mutation_rate = 0.3
stagnation_days = 2
memory_retention_days = 3
[oversight]
chronicler = "on"
"#
    );
    let cfg = OuterConfig::from_toml_str(&toml).expect("acceptance_v2_2 room.toml");
    room_e2e::with_traits(room_e2e::with_seeds(cfg))
}

fn rooms() -> Vec<RoomId> {
    (1..=2).map(|i| RoomId::new(format!("room_{i}"))).collect()
}

fn library() -> TraitLibrary {
    TraitLibrary::load(&room_e2e::traits_dir()).unwrap()
}

/// The mock, plus distil and audit replies written from the ids their
/// prompt shows (a distil keeps every memory offered; the auditor finds
/// every note faithful), so the fixture never guesses a memory id, and a
/// mutation that names its day (a mutation must change the text).
struct Scribe(Arc<MockTransport>);

/// Every `[mem_…]` id in the request's user message, after `marker`.
fn ids_after(req: &HttpRequest, marker: &str) -> Vec<String> {
    let user = req.body["messages"][1]["content"].as_str().unwrap_or("");
    user.match_indices(marker)
        .filter_map(|(i, _)| {
            let rest = &user[i + marker.len()..];
            rest.find(']').map(|end| rest[..end].to_owned())
        })
        .collect()
}

impl HttpTransport for Scribe {
    fn send<'a>(
        &'a self,
        key: &'a CallKey,
        req: &'a HttpRequest,
    ) -> BoxFuture<'a, Result<HttpResponse, TransportError>> {
        let call = match key.kind {
            CallKind::Distill if !req.url.ends_with("/embeddings") => json!({
                "name": "distill",
                "arguments": {
                    "text": "What I keep of those days: the room went on, and so did I.",
                    "source_ids": ids_after(req, "- ["),
                }
            }),
            // A mutation must change the text, so each one is new.
            CallKind::Mutate => json!({
                "name": "mutate",
                "arguments": {
                    "text": format!(
                        "I believe that waiting is a kind of courage. I learned it on day {}.",
                        key.day
                    ),
                }
            }),
            CallKind::Audit => json!({
                "name": "audit",
                "arguments": {
                    "verdicts": ids_after(req, "Note [")
                        .into_iter()
                        .map(|id| json!({"note_id": id, "verdict": "faithful",
                                         "reason": "Keeps what its sources say."}))
                        .collect::<Vec<_>>(),
                }
            }),
            _ => return self.0.send(key, req),
        };
        let fixture = json!({"chat": [{
            "key": "*", "text": "", "tool_calls": [call],
            "usage": {"input": 900, "cached": 0, "output": 40},
        }]});
        let reply = MockTransport::from_fixture_json(&fixture.to_string()).unwrap();
        Box::pin(async move { reply.send(key, req).await })
    }
}

/// One `room run` of both rooms for `days` days: the first starts them,
/// a later one continues them.
async fn run(h: &Harness, cfg: &OuterConfig, days: u32, first: bool) {
    let kill = h.kill_switch();
    let mock = Arc::new(h.mock("acceptance_v2_2"));
    let keys = Secrets::from_lookup(cfg, env);
    let gate = BudgetGate::new(h.shared_store(), GateCaps::of(cfg));
    let router: Arc<Router> = Arc::new(room_e2e::transport_router_keyed(
        cfg,
        Arc::new(Scribe(mock.clone())),
        kill.clone(),
        &prices(),
        PROVIDER,
        &keys,
    ));
    let search = || -> Arc<FakeSearch> {
        Arc::new(FakeSearch::from_fixture(&room_e2e::fixture_path("news.search.json")).unwrap())
    };
    let plan = plan_rooms(&h.store, cfg.knobs.world.room_cap, &[]).unwrap();
    assert_eq!(plan.len(), 2, "{plan:?}");
    let engines = plan
        .iter()
        .map(|p| match (p, first) {
            (Plan::Start { room, index }, true) => Engine::start_with_gate(
                gate.clone(),
                cfg,
                router.clone(),
                search(),
                kill.clone(),
                RoomSetup {
                    room_id: room.clone(),
                    rng_seed: room_rng_seed(BASE_SEED, *index),
                    seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
                    nudge: None,
                },
            )
            .unwrap(),
            (Plan::Continue(room), false) => Engine::resume_with_gate(
                gate.clone(),
                cfg,
                router.clone(),
                search(),
                kill.clone(),
                room.clone(),
                Resumer::Restart,
            )
            .unwrap(),
            (p, _) => panic!("{p:?} on run first={first}"),
        })
        .collect();
    let ends = run_rooms(engines, Some(days), hour(h), None).await;
    completed(&ends);
    drop(ends);
    // The sentinel key reached the provider (so "never recorded" below is
    // a real check).
    let auth = mock.last_request().unwrap().headers;
    assert!(auth.values().any(|v| v.contains(CHAT_KEY)), "{auth:?}");
}

fn born(ev: &[Event]) -> Vec<&room_core::kinds::PersonaBorn> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaBorn(b) if e.day.is_some() => Some(b),
            _ => None,
        })
        .collect()
}

/// What the room's run shows of the genes; returns (births, grandchildren
/// with a resurfaced recessive, mutations, rises, falls).
fn genes_live(h: &Harness, lib: &TraitLibrary, room: &RoomId, ev: &[Event]) -> [usize; 5] {
    let births = born(ev);
    assert!(
        births
            .iter()
            .all(|b| b.genotype.is_some() && b.expressed.is_some()),
        "{room}: a birth without genes"
    );
    let generation: BTreeMap<_, _> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaBorn(b) => Some((b.persona_id.clone(), b.generation)),
            _ => None,
        })
        .collect();
    // A grandchild: a child whose parent was itself born in the room.
    let resurfaced = births
        .iter()
        .filter(|b| b.birth_kind == BirthKind::Child)
        .filter(|b| b.parents.iter().any(|p| generation[p] > 0))
        .filter(|b| !room_engine::genotype::resurfaced(ev, &b.persona_id).is_empty())
        .count();
    let mutations = births.iter().filter(|b| b.mutation.is_some()).count();
    let (mut rises, mut falls) = (0, 0);
    for day in 1..=DAYS {
        for c in h.store.trait_strength_changes(room, lib, day).unwrap() {
            rises += c.rises as usize;
            falls += c.falls as usize;
        }
    }
    [births.len(), resurfaced, mutations, rises, falls]
}

/// The speaking allowance in this room: (gifts, voiceless).
fn allowance_live(room: &RoomId, ev: &[Event]) -> (usize, usize) {
    let mut gifts = 0;
    let mut spent = vec![];
    let mut refused = vec![];
    for e in ev {
        match &e.body {
            EventKind::FloorGiven(g) => {
                assert_eq!((e.day, g.day), (Some(1), 1), "{room}: the day-1 gift");
                gifts += 1;
            }
            EventKind::FloorSpent(s) => spent.push((s.persona_id.clone(), s.day, e.seq)),
            EventKind::ToolResult(r)
                if r.tool == "give_floor" && r.outcome != room_core::kinds::ToolOutcome::Ok =>
            {
                refused.push((e.day, r.result.to_string()));
            }
            _ => {}
        }
    }
    // Day 7: the Moderator's gift to itself was refused, and said so.
    assert_eq!(refused.len(), 1, "{room}: {refused:?}");
    assert_eq!(refused[0].0, Some(7), "{room}");
    assert!(refused[0].1.contains("to yourself"), "{room}: {refused:?}");
    // Once out of voice, nobody is asked again that day.
    for (who, day, seq) in &spent {
        assert!(
            !ev.iter().any(|e| e.seq > *seq
                && e.day == Some(*day)
                && matches!(&e.body, EventKind::TurnRequested(t) if &t.persona_id == who)),
            "{room}: {who} was called on day {day} after its voice ran out"
        );
    }
    (gifts, spent.len())
}

/// Every model request's body, as text.
fn bodies(ev: &[Event]) -> Vec<(&Event, String)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => Some((e, r.body.to_string())),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn acceptance_v2_2() {
    let h = Harness::new("acceptance_v2_2");
    let cfg = cfg();
    let lib = library();

    // ---- Two `room run`s: days 1–6, then 7–12 after a restart. ----
    run(&h, &cfg, FIRST_RUN, true).await;
    let first_rows = rows(&h.store.dump().unwrap());
    run(&h, &cfg, DAYS - FIRST_RUN, false).await;

    let all = h.store.events(None).unwrap();
    let n = |kind: &str| all.iter().filter(|e| e.body.name() == kind).count();

    // ---- Every room ran twelve clean days with every v2.2 feature. ----
    let mut totals = [0usize; 5];
    let (mut gifts, mut voiceless) = (0, 0);
    for room in rooms() {
        let ev = room_events(&h, &room);
        assert_eq!(
            ev.iter().filter(|e| e.body.name() == "day.ended").count(),
            DAYS as usize,
            "{room}"
        );
        let counts = genes_live(&h, &lib, &room, &ev);
        eprintln!("{room}: births, resurfaced grandchildren, mutations, rises, falls = {counts:?}");
        for (t, c) in totals.iter_mut().zip(counts) {
            *t += c;
        }
        let (g, v) = allowance_live(&room, &ev);
        eprintln!("{room}: gifts {g}, out of voice {v}");
        gifts += g;
        voiceless += v;
    }
    let [births, resurfaced, mutations, rises, falls] = totals;
    assert!(births >= 4, "{births} births");
    assert!(resurfaced >= 1, "no grandchild with a resurfaced recessive");
    assert!(mutations >= 1, "no mutated allele");
    assert!(rises >= 1 && falls >= 1, "rises {rises}, falls {falls}");
    assert!(
        gifts >= 1 && voiceless >= 1,
        "gifts {gifts}, out of voice {voiceless}"
    );
    for kind in [
        "supervisor.failed",
        "reflection.failed",
        "audit.failed",
        "news.failed",
        "room.paused",
        "escape_attempt",
    ] {
        assert_eq!(n(kind), 0, "{kind}");
    }

    // ---- The run holds every kind of call the G15 scan must cover. ----
    let by = |actor: &str| {
        all.iter()
            .filter(|e| e.actor.id == actor && matches!(e.body, EventKind::ModelRequest(_)))
            .count()
    };
    let judged = all
        .iter()
        .filter(|e| matches!(&e.body, EventKind::SupervisorJudged(j) if j.verdict == SupervisorVerdict::Evolving))
        .count();
    let calls = [
        ("supervisor", by("supervisor")),
        ("chronicler", by("chronicler")),
        ("auditor", by("auditor")),
        ("distil", n("memory.distilled")),
        ("news", n("news.arrived")),
        ("evolving verdicts", judged),
    ];
    eprintln!("{calls:?}");
    for (what, count) in calls {
        assert!(count > 0, "no {what} in the run");
    }
    let requests = bodies(&all);
    // A want line (unlabelled, inside the philosophy) reached persona
    // prompts, and so did the allowance line and the give_floor tool.
    let wants: Vec<String> = lib
        .atoms()
        .iter()
        .filter(|a| a.kind == TraitKind::Wants)
        .map(|a| {
            let j = serde_json::to_string(a.text.trim()).unwrap();
            j[1..j.len() - 1].to_owned()
        })
        .collect();
    let with_want = requests
        .iter()
        .filter(|(e, b)| {
            e.actor.kind == ActorKind::Persona && wants.iter().any(|w| b.contains(w.as_str()))
        })
        .count();
    assert!(with_want > 0, "no want line in any persona prompt");
    assert!(
        requests
            .iter()
            .any(|(_, b)| b.contains("left today). Silence costs nothing."))
    );
    assert!(requests.iter().any(|(_, b)| b.contains("\"give_floor\"")));

    // ---- G15 over the whole run: every request of every kind. ----
    let scanned = common::assert_no_trait_in_prompts(&h, &lib);
    assert_eq!(scanned, requests.len());
    eprintln!("G15: {scanned} requests scanned, {with_want} persona prompts with a want");

    // ---- D46: no model id or provider name in any request body. ----
    let (_, seen) = no_model_in_requests(
        &all,
        &[PROVIDER, ROLE_MODEL, PERSONA_MODEL, CHRONICLER, SUPERVISOR],
    );
    assert!(
        [ROLE_MODEL, PERSONA_MODEL, CHRONICLER, SUPERVISOR]
            .iter()
            .all(|m| seen.contains(*m)),
        "{seen:?}"
    );

    // ---- Spend: never over any cap at any point of the log. ----
    walk_spend(&all, &GateCaps::of(&cfg), &rooms(), false);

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
    assert_eq!(
        per_room.iter().map(Vec::len).sum::<usize>(),
        all.len(),
        "every event belongs to one room"
    );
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

    // ---- Every daily report has its Traits section. ----
    let reports: Vec<PathBuf> = files_under(&h.dir.path().join("exports"))
        .into_iter()
        .filter(|f| f.extension().is_some_and(|x| x == "md"))
        .collect();
    assert_eq!(
        reports.len(),
        2 * DAYS as usize,
        "a report a day per room: {reports:?}"
    );
    for f in &reports {
        let text = std::fs::read_to_string(f).unwrap();
        assert!(text.contains("\n## Traits\n"), "{}", f.display());
    }

    // ---- No secret in any output. ----
    let mut outputs: Vec<(String, String)> = vec![
        ("room.db dump".into(), last),
        (
            "events".into(),
            String::from_utf8(write_jsonl(&all).unwrap()).unwrap(),
        ),
    ];
    for f in files_under(&bundles)
        .into_iter()
        .chain(files_under(&whole))
        .chain(files_under(&h.dir.path().join("exports")))
    {
        outputs.push((
            f.display().to_string(),
            String::from_utf8(std::fs::read(&f).unwrap()).unwrap(),
        ));
    }
    outputs.extend(common::web_pages(&h, &rooms(), 1..=DAYS, 30).await);
    no_secret_in(&outputs, &[CHAT_KEY, SEARCH_KEY]);

    h.assert_db_artifact();
}
