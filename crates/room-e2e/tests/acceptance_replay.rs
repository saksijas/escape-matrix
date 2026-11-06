//! v0 acceptance (design §7, spec §17; plan Task 12): a three-day room with
//! a rewrite, a passed vote, a retirement, a birth, a queued action and a
//! web search, then the operator's approve and reply, then the JSON export
//! bundle (design §5.8).
//!
//! Ways it can fail, each covered below:
//! - A bundle file from design §5.8's list is missing, or the bundle holds
//!   files the list does not name.
//! - The bundle is not deterministic (two writes of the same log differ).
//! - `events.jsonl` in the bundle is not the room's log line for line
//!   (count ≠ `last_seq`), or the projections rebuilt from that file differ
//!   from the live tables anywhere in the whole database.
//! - A `persona_versions` row lacks `by`, `reason`, or (past v1, outside a
//!   random mutation) `evidence`.
//! - A key value reaches any exported file.
//! - The scenario silently stops covering one of its acts (rewrite, vote,
//!   retire, birth, action, search).

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use room_core::event::{read_jsonl, write_jsonl};
use room_core::id::{ActionId, RoomId, SessionId};
use room_core::kinds::{BirthKind, EventKind, Mutation, ToolOutcome};
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::export;
use room_engine::personas::load_seeds;
use room_engine::search::FakeSearch;
use room_llm::{ApiKey, MockTransport};
use room_store::rebuild;

const ROOM: &str = "room-acceptance";
const KEY: &str = "sk-acceptance-never-exported";
const KNOBS: &str = "[world]\npopulation = 3\nrounds_per_day = 2\n\
                     [persona]\nmutation_rate = 0.0\nstagnation_days = 1\n";

fn files_under(dir: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p.strip_prefix(dir).unwrap();
                out.insert(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out
}

#[tokio::test]
async fn acceptance_replay() {
    let h = Harness::new("acceptance_replay");
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(KNOBS));
    let kill = h.kill_switch();
    let mock: Arc<MockTransport> = Arc::new(h.mock("acceptance_replay"));
    let router = room_e2e::mock_router(&cfg, mock, kill.clone(), Some(ApiKey::new(KEY.to_owned())));
    let search =
        FakeSearch::from_fixture(&room_e2e::fixture_path("action_queue.search.json")).unwrap();
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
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
    .unwrap();
    assert_eq!(engine.run(Some(3)).await.unwrap(), DayOutcome::Completed);
    drop(engine);

    let mut h = h;
    // The operator's writes: approve the queued email, then answer it.
    let action = h
        .store
        .session_events(&SessionId::new(ROOM))
        .unwrap()
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ActionRequested(a) => Some(a.action_id.clone()),
            _ => None,
        })
        .expect("a queued action");
    room_engine::actions::approve(&mut h.store, &action, Some("go ahead".into())).unwrap();
    room_engine::actions::reply(&mut h.store, &ActionId::new(action.as_str()), "Keep going.")
        .unwrap();

    // Every act the scenario is about happened.
    let ev = h.store.session_events(&SessionId::new(ROOM)).unwrap();
    let has = |f: &dyn Fn(&EventKind) -> bool| ev.iter().any(|e| f(&e.body));
    assert!(
        has(
            &|k| matches!(k, EventKind::PersonaVersioned(v) if v.mutation == Mutation::SelfRewrite)
        ),
        "a self-rewrite"
    );
    assert!(
        has(&|k| matches!(k, EventKind::VoteClosed(v) if v.passed)),
        "a passed vote"
    );
    assert!(
        has(
            &|k| matches!(k, EventKind::RuleApplied(r) if r.rule == "rounds_per_day" && r.to_version == 2)
        ),
        "the vote's rule applied"
    );
    assert!(
        has(&|k| matches!(k, EventKind::PersonaRetired(_))),
        "a retirement"
    );
    assert!(
        has(&|k| matches!(k, EventKind::PersonaBorn(b) if b.birth_kind != BirthKind::Seed)),
        "a birth"
    );
    assert!(
        has(&|k| matches!(k, EventKind::ActionApproved(_))),
        "an approved action"
    );
    assert!(
        has(&|k| matches!(k, EventKind::HumanReplied(_))),
        "an operator reply"
    );
    assert!(
        has(
            &|k| matches!(k, EventKind::ToolResult(r) if r.tool == "web_search" && r.outcome == ToolOutcome::Ok)
        ),
        "a web search"
    );

    // The bundle: exactly design §5.8's file list.
    let out = h.dir.path().join("exports").join(ROOM);
    let written = export::write_bundle(&h.store, &RoomId::new(ROOM), &out).unwrap();
    let on_disk = files_under(&out);
    let written: BTreeSet<String> = written
        .iter()
        .map(|p| {
            p.strip_prefix(&out)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    assert_eq!(written, on_disk, "write_bundle returns what it wrote");

    let mut expected: BTreeSet<String> = [
        "room.json",
        "transcript.json",
        "transcript.md",
        "lineage.json",
        "rules.json",
        "escapes.json",
        "actions.json",
        "commons.json", // v1 Task 4
        "norms.json",   // v2.1 Task 6
        "costs.json",
        "events.jsonl",
        "reports/day-1.md",
        "reports/day-2.md",
        "reports/day-3.md",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let versions: Vec<(String, u32, String, String, String, String, String)> = {
        let mut stmt = h
            .store
            .conn()
            .prepare(
                "SELECT persona_id, version, by_kind, by_id, reason, evidence, mutation \
                 FROM persona_versions ORDER BY event_seq",
            )
            .unwrap();
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    };
    let personas: BTreeSet<String> = versions.iter().map(|v| v.0.clone()).collect();
    for (id, version, ..) in &versions {
        expected.insert(format!("personas/{id}.v{version}.json"));
    }
    for id in &personas {
        expected.insert(format!("memories/{id}.json"));
    }
    assert_eq!(on_disk, expected);

    // Provenance on every version (design §7; plan Global Constraints:
    // evidence may be empty only for seeds and random mutations).
    for (id, version, by_kind, by_id, reason, evidence, mutation) in &versions {
        assert!(!by_kind.is_empty() && !by_id.is_empty(), "{id} v{version}");
        assert!(!reason.is_empty(), "{id} v{version}");
        let evidence: Vec<String> = serde_json::from_str(evidence).unwrap();
        if *version > 1 && !mutation.starts_with("random:") {
            assert!(!evidence.is_empty(), "{id} v{version} cites nothing");
        }
    }

    // events.jsonl is the whole log, and alone rebuilds the whole DB.
    let jsonl = std::fs::read(out.join("events.jsonl")).unwrap();
    let events = read_jsonl(&jsonl).unwrap();
    assert_eq!(
        u64::try_from(events.len()).unwrap(),
        h.store.last_seq().unwrap()
    );
    assert_eq!(jsonl, write_jsonl(&h.store.events(None).unwrap()).unwrap());
    let rebuilt = rebuild(&events, None).unwrap();
    assert_eq!(rebuilt.dump().unwrap(), h.store.dump().unwrap());
    h.assert_replay_equal();

    // Deterministic: a second write of the same log is byte-identical.
    let again = h.dir.path().join("again");
    export::write_bundle(&h.store, &RoomId::new(ROOM), &again).unwrap();
    for rel in &on_disk {
        assert_eq!(
            std::fs::read(out.join(rel)).unwrap(),
            std::fs::read(again.join(rel)).unwrap(),
            "{rel}"
        );
    }

    // No key value in any exported file.
    for rel in &on_disk {
        let text = std::fs::read_to_string(out.join(rel)).unwrap();
        assert!(!text.contains(KEY), "{rel} holds the key");
    }

    // A few contents the read commands rely on.
    let read_json = |rel: &str| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(out.join(rel)).unwrap()).unwrap()
    };
    let room = read_json("room.json");
    assert_eq!(room["room_id"], ROOM);
    assert_eq!(room["rng_seed"], "7");
    let actions = read_json("actions.json");
    assert_eq!(actions[0]["state"], "approved");
    assert_eq!(actions[0]["replies"][0]["text"], "Keep going.");
    let lineage = read_json("lineage.json");
    assert!(
        lineage
            .as_array()
            .unwrap()
            .iter()
            .any(|p| !p["retired_day"].is_null())
    );
    let transcript = std::fs::read_to_string(out.join("transcript.md")).unwrap();
    assert!(transcript.contains("## Day 3"), "{transcript}");
    assert!(transcript.contains("Three rounds a day, please."));
    let costs = read_json("costs.json");
    assert!(costs["total_usd"].as_f64().unwrap() > 0.0);
    assert_eq!(costs["searches"]["calls"], 2);

    // write_all: every room under full/<date>/<room>/.
    let root = h.dir.path().join("all");
    let dirs = export::write_all(&h.store, &root).unwrap();
    assert_eq!(dirs.len(), 1);
    assert!(dirs[0].starts_with(root.join("full")));
    assert!(dirs[0].ends_with(ROOM));
    assert!(dirs[0].join("events.jsonl").exists());
    // Final whole-branch review M1: the room-less events beside the rooms.
    assert!(
        dirs[0]
            .parent()
            .unwrap()
            .join(export::SHARED_DIR)
            .join("events.jsonl")
            .exists()
    );

    h.assert_artifact(&RoomId::new(ROOM));
}
