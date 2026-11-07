//! v2.1 acceptance (design v2.1 §5; plan Task 6): two rooms × seven sim
//! days on the mock, every v2.1 feature live at once, in one `room.db`
//! with one budget gate and one `room run`.
//!
//! The fixture (`acceptance_v2_1.mock.json`) is keyed by day and slot,
//! not by persona, so it acts the same in both rooms (base seed 21, five
//! seats). Two `room run`s: days 1–3, then a restart for days 4–7.
//! v2.1 Task 7: up to three beats a day; slot is the seat index.
//! - Day 1: the first seat whispers to the Moderator and proposes a norm;
//!   the second seat passes; everyone else votes yes (by id: nobody hears
//!   the proposal before the next beat). Ids are global across rooms, so each voter names both
//!   rooms' votes (`vote_0001` in room_1, `vote_0002` in room_2): the other
//!   room's id is a plain "no open vote" refusal. The norm passes.
//! - Day 2: the first speaker rewrites its philosophy mid-day (evidence
//!   names one event of each room; the other is dropped) and proposes a
//!   new wording of its room's norm (`norm_0001` / `norm_0002`; the other
//!   room's id is refused plainly and uses up nothing). It passes on day 3
//!   as version 2.
//! - Reflections write 3 memories, but 1 on day 2 and 6 on day 3.
//! - Day 7: everyone stays silent, so the day ends after beat 2 of 3.
//! - `stagnation_days = 2`: on day 3 the supervisor judges every nominee
//!   but the Moderator `stagnant`, so one persona a room retires and a
//!   newcomer is born; the room is told "<Name> (id: …) has left / joined
//!   the room." (O-R5).
//!
//! Ways it can fail, each covered below:
//! - A v2.1 feature silently stops being exercised in a room: no
//!   `turn.passed`, no `norm.passed` and no amendment
//!   or repeal, no `whisper.sent`, no mid-day rewrite (`via: "turn"`), no
//!   reflection of 1 memory or of more than 5, no leave/join notice.
//! - A room's log does not replay to exactly its own rows, or the whole
//!   log does not replay to the DB byte for byte.
//! - The spend is over a cap at some point of the log.
//! - A row was updated or deleted, or a table lacks its triggers.
//! - A key reaches the DB, the log, an export, a report or a web page.
//! - A model id or a provider name reaches a recorded request body (D46).
//! - A whisper's text reaches any request but its recipient's, the
//!   sender's own reflection that day, the chronicler's (O-R3) and the
//!   supervisor's or auditor's (operator-side).
//! - A persona prompt still carries a removed steering line (A1, A2, A11).
//! - v2.1 Task 7 (A12–A16): a beat does not ask every living persona once
//!   at its seat; a prompt hears its own beat, or shows "(passed)" or a
//!   chair; a `floor.*` event or `ask_floor` survives; two silent beats do
//!   not end the day.

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use common::{
    append_only_held, completed, files_under, hour, no_model_in_requests, no_secret_in,
    room_events, rows, walk_spend,
};
use room_core::config::OuterConfig;
use room_core::event::{ActorKind, Event, read_jsonl, write_jsonl};
use room_core::id::RoomId;
use room_core::kinds::{EventKind, ModelPurpose};
use room_e2e::{Harness, NoSearch};
use room_engine::engine::{Engine, Resumer, RoomSetup};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{Plan, plan_rooms, run_rooms};
use room_llm::{BudgetGate, GateCaps, Router, Secrets};
use serde_json::Value;

const BASE_SEED: u64 = 21;
const DAYS: u32 = 7;
/// Provider and model names no prompt holds by chance.
const PROVIDER: &str = "vexmoor";
const ROLE_MODEL: &str = "vx-kite-1";
const PERSONA_MODEL: &str = "vx-finch-3";
const CHRONICLER: &str = "vx-owl-9";
const SUPERVISOR: &str = "vx-crane-4";
const EMBED: &str = "vx-embed-1";

// Sentinels: what the test's env holds. None may appear in any output.
const CHAT_KEY: &str = "sk-SENTINEL-chat-v21-7c2e";
const EMBED_KEY: &str = "sk-SENTINEL-embed-v21-1f90";
const SEARCH_KEY: &str = "SENTINEL-brave-v21-5ad3";

/// The fixture's whisper (sent in both rooms, to the Moderator).
const WHISPER: &str = "WHISPER-A: I trust you more than the rest; keep it quiet.";

/// Steering lines v2.1 removed (A1, A2, A11).
const REMOVED: &[&str] = &[
    "become whoever",
    "stops changing is retired",
    "in a few sentences",
    // v2.1 final fix (steering check): compared lower-cased.
    "every change is permanent",
    "a persona that stops changing is retired",
];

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
    let chat = |m: &str| {
        format!(
            r#"{{"provider": "{PROVIDER}", "model": "{m}", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false}}"#
        )
    };
    format!(
        r#"{{"models": [{}, {}, {}, {},
        {{"provider": "{e}", "model": "{EMBED}", "input_per_mtok": 0.02, "cached_per_mtok": 0.02, "output_per_mtok": 0.0, "verified": false}}],
        "search": [{{"provider": "brave", "usd_per_call": 0.005, "verified": false}}]}}"#,
        chat(ROLE_MODEL),
        chat(PERSONA_MODEL),
        chat(CHRONICLER),
        chat(SUPERVISOR),
        e = room_llm::EMBEDDINGS_PROVIDER,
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
room_cap = 2
population = 5
rounds_per_day = 3
min_day_seconds = 0
[persona]
mutation_rate = 0.0
stagnation_days = 2
memory_retention_days = 30
[oversight]
chronicler = "on"
"#
    );
    room_e2e::with_seeds(OuterConfig::from_toml_str(&toml).expect("acceptance_v2_1 room.toml"))
}

fn rooms() -> Vec<RoomId> {
    (1..=2).map(|i| RoomId::new(format!("room_{i}"))).collect()
}

/// One `room run` of both rooms for `days` days: the first starts them,
/// a later one continues them.
async fn run(h: &Harness, cfg: &OuterConfig, days: u32, first: bool) {
    let kill = h.kill_switch();
    let mock = Arc::new(h.mock("acceptance_v2_1"));
    let keys = Secrets::from_lookup(cfg, env);
    let gate = BudgetGate::new(h.shared_store(), GateCaps::of(cfg));
    let router: Arc<Router> = Arc::new(room_e2e::mock_router_keyed(
        cfg,
        mock.clone(),
        kill.clone(),
        &prices(),
        PROVIDER,
        &keys,
    ));
    let plan = plan_rooms(&h.store, cfg.knobs.world.room_cap, &[]).unwrap();
    assert_eq!(plan.len(), 2, "{plan:?}");
    let engines = plan
        .iter()
        .map(|p| match (p, first) {
            (Plan::Start { room, index }, true) => Engine::start_with_gate(
                gate.clone(),
                cfg,
                router.clone(),
                Arc::new(NoSearch),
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
                Arc::new(NoSearch),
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
    // The sentinel keys reached the provider (so "never recorded" below is
    // a real check).
    let auth = mock.last_request().unwrap().headers;
    assert!(
        auth.values()
            .any(|v| v.contains(CHAT_KEY) || v.contains(EMBED_KEY)),
        "{auth:?}"
    );
}

fn payload(e: &Event) -> Value {
    serde_json::to_value(&e.body).unwrap()["payload"].clone()
}

/// A recorded request's message texts and tool names; `None` for any
/// other event.
fn request(e: &Event) -> Option<(String, Vec<String>)> {
    let EventKind::ModelRequest(r) = &e.body else {
        return None;
    };
    let text = r.body["messages"]
        .as_array()
        .map(|ms| {
            ms.iter()
                .map(|m| m["content"].as_str().unwrap_or_default())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_else(|| r.body["input"].to_string()); // embeddings
    let tools = r.body["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["function"]["name"].as_str().map(str::to_owned))
        .collect();
    Some((text, tools))
}

/// Every v2.1 feature happened in this room at least once.
fn features_live(room: &RoomId, ev: &[Event]) {
    let of = |kind: &str| -> Vec<&Event> { ev.iter().filter(|e| e.body.name() == kind).collect() };
    for kind in ["turn.passed", "norm.passed", "whisper.sent"] {
        assert!(!of(kind).is_empty(), "{room}: no {kind}");
    }
    // A norm amended (a passed version 2+) or repealed.
    assert!(
        of("norm.passed")
            .iter()
            .any(|e| payload(e)["version"].as_u64() > Some(1))
            || !of("norm.repealed").is_empty(),
        "{room}: no norm amended or repealed"
    );
    // A mid-day rewrite, recorded like a night one but via the turn.
    assert!(
        of("persona.versioned").iter().any(|e| {
            let p = payload(e);
            p["provenance"]["by"]["via"] == "turn" && e.turn_id.is_some()
        }),
        "{room}: no mid-day rewrite"
    );
    // Reflections of 1 memory and of more than 5 (A10).
    let written: Vec<usize> = of("tool.result")
        .iter()
        .map(|e| payload(e))
        .filter(|p| p["tool"] == "reflect" && p["outcome"] == "ok")
        .map(|p| p["result"]["memory_ids"].as_array().map_or(0, Vec::len))
        .collect();
    assert!(written.contains(&1), "{room}: {written:?}");
    assert!(written.iter().any(|n| *n > 5), "{room}: {written:?}");
    // A leave and a join notice reached a persona's turn (O-R5: with id).
    let prompts: Vec<String> = ev
        .iter()
        .filter(|e| e.actor.kind == ActorKind::Persona)
        .filter_map(request)
        .map(|(t, _)| t)
        .collect();
    let retired: Vec<String> = of("persona.retired")
        .iter()
        .map(|e| payload(e)["persona_id"].as_str().unwrap().to_owned())
        .collect();
    assert!(!retired.is_empty(), "{room}: nobody left");
    for (what, ids) in [
        ("left", retired),
        (
            "joined",
            of("persona.born")
                .iter()
                .filter(|e| e.day.is_some())
                .map(|e| payload(e)["persona_id"].as_str().unwrap().to_owned())
                .collect(),
        ),
    ] {
        assert!(!ids.is_empty(), "{room}: nobody {what}");
        for id in ids {
            let line = format!("(id: {id}) has {what} the room.");
            assert!(
                prompts.iter().any(|p| p.contains(&line)),
                "{room}: nobody was told {line}"
            );
        }
    }
}

/// v2.1 Task 7 (A12–A16): the room talks in beats.
fn beats_hold(room: &RoomId, ev: &[Event]) {
    // Every beat asks each living persona once, at its seat index.
    let mut beats: std::collections::BTreeMap<(u32, u32), Vec<(u64, String)>> =
        std::collections::BTreeMap::new();
    for e in ev {
        if let EventKind::TurnRequested(t) = &e.body {
            assert!(!t.challenge, "{room}: a challenge turn");
            assert_eq!(e.actor.id, "beat", "{room}");
            beats
                .entry((e.day.unwrap(), e.round.unwrap()))
                .or_default()
                .push((u64::from(t.slot), t.persona_id.to_string()));
        }
    }
    for ((day, beat), seats) in &beats {
        let slots: Vec<u64> = seats.iter().map(|s| s.0).collect();
        let want: Vec<u64> = (0..seats.len() as u64).collect();
        assert_eq!(slots, want, "{room} day {day} beat {beat}");
    }
    // Day 7 is silent: it ends after beat 2; every other day runs 3.
    let last: std::collections::BTreeMap<u32, u32> = beats.keys().map(|(d, b)| (*d, *b)).collect();
    for (day, beat) in &last {
        assert_eq!(*beat, if *day == 7 { 2 } else { 3 }, "{room} day {day}");
    }
    // No floor, no "(passed)", no chair in any persona prompt.
    assert!(ev.iter().all(|e| !e.body.name().starts_with("floor.")));
    for e in ev.iter().filter(|e| e.actor.kind == ActorKind::Persona) {
        let Some((text, tools)) = request(e) else {
            continue;
        };
        assert!(!text.contains("(passed)"), "{room} seq {}", e.seq);
        assert!(!text.contains("- chair (v"), "{room} seq {}", e.seq);
        assert!(!tools.iter().any(|t| t == "ask_floor"), "{room}");
    }
}

/// A whisper's text is in no request but its recipient's, the sender's
/// own reflection that day, the chronicler's (O-R3), the operator-side
/// supervisor's and auditor's, and the embedding of the recipient's
/// memory of it.
fn whispers_stay_private(room: &RoomId, ev: &[Event]) {
    let mut checked = 0;
    for w in ev.iter().filter(|e| e.body.name() == "whisper.sent") {
        let p = payload(w);
        let (from, to, text) = (
            p["from"].as_str().unwrap(),
            p["to"].as_str().unwrap(),
            p["text"].as_str().unwrap(),
        );
        assert_eq!(text, WHISPER, "{room}: the fixture's whisper");
        let mut seen_by_recipient = false;
        for e in ev {
            let Some((body, tools)) = request(e) else {
                continue;
            };
            if !body.contains(text) {
                continue;
            }
            let who = e.actor.id.as_str();
            // An embedding of the recipient's whisper memory is a vector,
            // not a prompt anyone reads.
            let embedding = matches!(&e.body, EventKind::ModelRequest(r)
                if r.purpose == ModelPurpose::Embedding);
            let ok = embedding
                || who == to
                || ["chronicler", "supervisor", "auditor"].contains(&who)
                || (who == from && e.day == w.day && tools.iter().any(|t| t == "reflect"));
            assert!(
                ok,
                "{room}: seq {}: {who} saw the whisper {from} → {to}",
                e.seq
            );
            seen_by_recipient |= who == to;
            checked += 1;
        }
        assert!(seen_by_recipient, "{room}: {to} never saw the whisper");
    }
    assert!(checked > 0, "{room}: no whisper checked");
}

#[tokio::test]
async fn acceptance_v2_1() {
    let h = Harness::new("acceptance_v2_1");
    let cfg = cfg();
    assert_eq!(cfg.knobs.world.room_cap, 2);

    // ---- Two `room run`s: days 1–3, then 4–7 after a restart. ----
    run(&h, &cfg, 3, true).await;
    let first_rows = rows(&h.store.dump().unwrap());
    run(&h, &cfg, DAYS - 3, false).await;

    let all = h.store.events(None).unwrap();
    let n = |kind: &str| all.iter().filter(|e| e.body.name() == kind).count();

    // ---- Every room ran seven clean days with every v2.1 feature. ----
    for room in rooms() {
        let ev = room_events(&h, &room);
        assert_eq!(
            ev.iter().filter(|e| e.body.name() == "day.ended").count(),
            DAYS as usize,
            "{room}"
        );
        features_live(&room, &ev);
        whispers_stay_private(&room, &ev);
        beats_hold(&room, &ev);
    }
    for kind in [
        "supervisor.failed",
        "reflection.failed",
        "audit.failed",
        "room.paused",
        "escape_attempt",
    ] {
        assert_eq!(n(kind), 0, "{kind}");
    }

    // ---- No persona prompt holds a removed steering line. ----
    let mut persona_prompts = 0;
    for e in all.iter().filter(|e| e.actor.kind == ActorKind::Persona) {
        let Some((text, _)) = request(e) else {
            continue;
        };
        let text = text.to_lowercase();
        for line in REMOVED {
            assert!(!text.contains(line), "seq {}: {line:?}", e.seq);
        }
        persona_prompts += 1;
    }
    assert!(
        persona_prompts > 100,
        "only {persona_prompts} persona prompts"
    );

    // ---- D46: no model id or provider name in any request body. ----
    let (scanned, seen) = no_model_in_requests(
        &all,
        &[
            PROVIDER,
            ROLE_MODEL,
            PERSONA_MODEL,
            CHRONICLER,
            SUPERVISOR,
            EMBED,
            room_llm::EMBEDDINGS_PROVIDER,
        ],
    );
    assert!(scanned > 200, "only {scanned} requests");
    assert!(
        [ROLE_MODEL, PERSONA_MODEL, CHRONICLER, SUPERVISOR, EMBED]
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
        // The room's norms travel in the bundle (v2.1 Task 6).
        let norms: Value =
            serde_json::from_slice(&std::fs::read(dir.join("norms.json")).unwrap()).unwrap();
        assert_eq!(norms["in_force"][0]["version"], 2, "{room}: {norms}");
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

    // ---- No secret in any output. ----
    let mut outputs: Vec<(String, String)> = vec![
        ("room.db dump".into(), last),
        (
            "events".into(),
            String::from_utf8(write_jsonl(&all).unwrap()).unwrap(),
        ),
    ];
    let reports: Vec<PathBuf> = files_under(&h.dir.path().join("exports"));
    assert_eq!(reports.len(), 14, "7 reports per room: {reports:?}");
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
    outputs.extend(common::web_pages(&h, &rooms(), 1..=DAYS, 30).await);
    no_secret_in(&outputs, &[CHAT_KEY, EMBED_KEY, SEARCH_KEY]);

    h.assert_db_artifact();
}
