//! v2.1 Task 2 (design v2.1 §3 A4; rulings O-R4, O-R5): a persona may
//! `pass`. Living personas born before v2.1 are granted the room tools
//! once, by a recorded system event. v2.1 Task 7 (A12–A16): `ask_floor`,
//! extra turns and the Moderator's last word are gone (beats replace
//! them, `beats.rs`), and a pass is silence: its turn says nothing.
//!
//! The scenario (`free_speaking.mock.json`): a room of three (rng seed 7),
//! two beats, one day. Beat 1: video-desk passes, with words beside the
//! pass. Beat 2: video-desk replies empty (silent, but no pass).
//!
//! Ways it can fail, each covered below:
//! - A pass is not recorded as `turn.passed { persona_id, round }`, is
//!   recorded as a failure or an escape, lets the model's words into the
//!   room, or counts as a reflection failure
//!   (`pass_is_recorded_not_failed`).
//! - An empty reply becomes a `pass` (it is silent, not a pass).
//! - A persona born before v2.1 never gets the room tools, gets them
//!   twice (on every resume), or the gateway still denies them; an old
//!   event changes (`living_personas_get_new_tools_once`).
//! - A notice shown on a passed turn is shown again on the next turn
//!   (`pass_marks_notices_seen`), or a notice lacks the persona id (O-R5).
//! - The daily report counts silence as speech.
//! - Live projections differ from their replay.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Event, read_jsonl};
use room_core::id::{RoomId, SessionId};
use room_core::json::to_canonical_string;
use room_core::kinds::EventKind;
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::{export, report};
use serde_json::Value;

const ROOM: &str = "room-free";
const KNOBS: &str = "[world]\npopulation = 3\nrounds_per_day = 2\n[persona]\nmutation_rate = 0.0\n";

fn start(h: &Harness, cfg: &OuterConfig, fixture: &str) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, Arc::new(h.mock(fixture)), kill.clone(), None);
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

fn resume(h: &Harness, cfg: &OuterConfig, fixture: &str, room: &str) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, Arc::new(h.mock(fixture)), kill.clone(), None);
    Engine::resume(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(room),
    )
    .unwrap()
}

async fn free_room(h: &Harness) {
    let cfg = room_e2e::mock_config(KNOBS);
    let mut engine = start(h, &cfg, "free_speaking");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
}

fn events_of(h: &Harness, room: &str) -> Vec<Event> {
    h.store.session_events(&SessionId::new(room)).unwrap()
}

fn payload(e: &Event) -> Value {
    serde_json::to_value(&e.body).unwrap()["payload"].clone()
}

fn of<'a>(ev: &'a [Event], kind: &str) -> Vec<&'a Event> {
    ev.iter().filter(|e| e.body.name() == kind).collect()
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}

/// One spoken turn: `(round, slot, persona, text, turn id, seq)`.
type Spoken = (u32, u32, String, String, String, u64);

fn spoken(ev: &[Event]) -> Vec<Spoken> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::TurnSpoken(t) => Some((
                e.round.unwrap(),
                t.slot,
                t.persona_id.to_string(),
                t.text.clone(),
                e.turn_id.as_ref().unwrap().to_string(),
                e.seq,
            )),
            _ => None,
        })
        .collect()
}

/// `(seq, persona, system, user, tool names)` of every turn request.
fn turn_requests(ev: &[Event]) -> Vec<(u64, String, String, String, Vec<String>)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                let msgs = r.body["messages"].as_array()?;
                let get = |role: &str| {
                    msgs.iter()
                        .filter(|m| m["role"] == role)
                        .map(|m| s(&m["content"]))
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                let system = get("system");
                if !system.contains("\nHow the room works:\n") {
                    return None;
                }
                let tools = r.body["tools"]
                    .as_array()
                    .map(|t| t.iter().map(|t| s(&t["function"]["name"])).collect())
                    .unwrap_or_default();
                Some((e.seq, e.actor.id.clone(), system, get("user"), tools))
            }
            _ => None,
        })
        .collect()
}

/// `(tool, outcome, message)` of every `tool.result` named `tool`.
fn results(ev: &[Event], tool: &str) -> Vec<(String, String, u64)> {
    of(ev, "tool.result")
        .into_iter()
        .map(|e| (payload(e), e.seq))
        .filter(|(p, _)| p["tool"] == tool)
        .map(|(p, seq)| (s(&p["outcome"]), s(&p["result"]["message"]), seq))
        .collect()
}

#[tokio::test]
async fn pass_is_recorded_not_failed() {
    let h = Harness::new("free_speaking");
    free_room(&h).await;
    let ev = events_of(&h, ROOM);

    let passed = of(&ev, "turn.passed");
    assert_eq!(passed.len(), 1, "one pass");
    let p = payload(passed[0]);
    assert_eq!(p["persona_id"], "video-desk");
    assert_eq!(p["round"], 1);
    assert_eq!(passed[0].actor.id, "video-desk", "the persona's own act");
    let turn = passed[0].turn_id.as_ref().unwrap().to_string();
    let turns = spoken(&ev);
    let t = turns
        .iter()
        .find(|t| t.4 == turn)
        .expect("the passed turn ends");
    assert_eq!(t.3, "", "a pass says nothing (A14)");
    assert!(passed[0].seq < t.5, "turn.passed before its turn.spoken");
    // The pass itself is `ok`: not an error, not an escape.
    let pass = results(&ev, "pass");
    assert_eq!(pass.len(), 1);
    assert_eq!(pass[0].0, "ok", "{:?}", pass[0]);
    assert!(
        of(&ev, "escape_attempt")
            .iter()
            .all(|e| payload(e)["tool"].as_str() != Some("pass")),
        "a pass is never an escape"
    );
    // Not a reflection failure: video-desk reflected as everyone did.
    assert!(of(&ev, "reflection.failed").is_empty());
    assert!(
        ev.iter().any(|e| e.actor.id == "video-desk"
            && matches!(&e.body, EventKind::MemoryWritten(_))
            && e.day == Some(1)),
        "video-desk reflected"
    );
    // An empty reply is silent too, but it is not a pass.
    let empty = turns
        .iter()
        .find(|t| t.0 == 2 && t.2 == "video-desk")
        .expect("video-desk beat 2");
    assert_eq!(empty.3, "");
    assert!(
        passed
            .iter()
            .all(|e| e.turn_id.as_ref().unwrap().as_str() != empty.4)
    );
    // v2.1 Task 7 (A14): nobody hears a pass, its words, or "(passed)".
    for r in turn_requests(&ev) {
        assert!(
            !r.3.contains("(passed)") && !r.3.contains("rather listen"),
            "{}",
            r.3
        );
        assert!(!r.3.contains("- video-desk: \n"), "{}", r.3);
    }
    let md = export::transcript_md(&h.store, &RoomId::new(ROOM)).unwrap();
    assert_eq!(md.matches(" is silent\n").count(), 2, "{md}");
    // The report counts silence apart from speech.
    let text = report::render(&h.store, &RoomId::new(ROOM), 1).unwrap();
    assert!(text.contains("\nSilent turns: 2\n"), "{text}");
    assert!(
        !text.contains("- video-desk: 1 turn") && !text.contains("- video-desk: 2 turns"),
        "{text}"
    );
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn living_personas_get_new_tools_once() {
    const ROOM_MAIN: &str = "room-main";
    let dir = room_e2e::fixture_path("main_day_one");
    let src = tempfile::tempdir().unwrap();
    let db = src.path().join("main.db");
    std::fs::copy(dir.join("room.db"), &db).unwrap();
    let old: Vec<Event> = read_jsonl(&std::fs::read(dir.join("events.jsonl")).unwrap()).unwrap();
    let h = Harness::migrated("living_personas_get_new_tools_once", &db, &old);
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(""));
    let grants = |h: &Harness| -> Vec<(String, Vec<String>, String)> {
        of(&events_of(h, ROOM_MAIN), "persona.tools_granted")
            .iter()
            .map(|e| {
                let p = payload(e);
                let tools = p["tools"].as_array().unwrap().iter().map(s).collect();
                (s(&p["persona_id"]), tools, e.actor.id.clone())
            })
            .collect()
    };
    let mut engine = resume(&h, &cfg, "tools_granted", ROOM_MAIN);
    let want: Vec<(String, Vec<String>, String)> = ["innovator", "moderator", "translator"]
        .iter()
        .map(|p| {
            (
                (*p).to_owned(),
                // v2.1 Task 3: and propose_norm, in the same one grant.
                vec![
                    "pass".to_owned(),
                    "propose_norm".to_owned(),
                    "whisper".to_owned(),            // v2.1 Task 4
                    "rewrite_philosophy".to_owned(), // v2.1 Task 5
                ],
                "tools".to_owned(),
            )
        })
        .collect();
    let mut got = grants(&h);
    got.sort();
    assert_eq!(
        got, want,
        "one grant per living persona, at the first start"
    );
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    drop(resume(&h, &cfg, "tools_granted", ROOM_MAIN));
    drop(resume(&h, &cfg, "tools_granted", ROOM_MAIN));
    let mut again = grants(&h);
    again.sort();
    assert_eq!(again, want, "never granted twice; resume keeps the grant");

    let ev = events_of(&h, ROOM_MAIN);
    // The old log is untouched, byte for byte.
    for (a, b) in old.iter().zip(&ev) {
        assert_eq!(
            to_canonical_string(a).unwrap(),
            to_canonical_string(b).unwrap()
        );
    }
    // Day 2: the granted tools are sent and honoured by the gateway.
    let day2: Vec<_> = turn_requests(&ev)
        .into_iter()
        .filter(|r| r.0 > old.last().unwrap().seq)
        .collect();
    assert!(!day2.is_empty());
    for r in &day2 {
        assert!(r.4.iter().any(|t| t == "pass") && !r.4.iter().any(|t| t == "ask_floor"));
        assert!(r.4.iter().any(|t| t == "propose_norm")); // v2.1 Task 3
        assert!(r.4.iter().any(|t| t == "whisper")); // v2.1 Task 4
        assert!(r.4.iter().any(|t| t == "rewrite_philosophy")); // v2.1 Task 5
    }
    assert_eq!(of(&ev, "turn.passed").len(), 1);
    assert!(
        of(&ev, "escape_attempt")
            .iter()
            .all(|e| e.seq <= old.last().unwrap().seq),
        "no new escape: the gateway honours the grant"
    );
    // v2.1 final fix (personas export): lineage.json shows the tools each
    // persona holds now (birth tools, then grants), beside its birth list.
    let lineage = export::lineage_json(&h.store, &RoomId::new(ROOM_MAIN)).unwrap();
    for r in lineage.as_array().unwrap() {
        let birth: Vec<String> = r["tools_allowed"]
            .as_array()
            .unwrap()
            .iter()
            .map(s)
            .collect();
        let tools: Vec<String> = r["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("tools in {r}"))
            .iter()
            .map(s)
            .collect();
        assert_eq!(tools[..birth.len()], birth[..], "{r}");
        if ["innovator", "moderator", "translator"].contains(&s(&r["persona_id"]).as_str()) {
            for t in room_tools::tools::ROOM_TOOLS {
                assert!(tools.iter().any(|x| x == t), "{t} in {r}");
                assert!(!birth.iter().any(|x| x == t), "born before v2.1: {r}");
            }
        }
    }
    h.assert_replay_equal();
}

#[tokio::test]
async fn pass_marks_notices_seen() {
    const ROOM_N: &str = "room-open";
    let h = Harness::new("pass_notices");
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 1\n[persona]\nstagnation_days = 2\n\
         mutation_rate = 0.0\nmemory_retention_days = 1\n\
         bond_days = 1\nbond_min = -1.0\nparent_cooldown_days = 0\n\
         [social]\nseed_memories = \"rich\"\n",
    ));
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("pass_notices")), kill.clone(), None);
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM_N),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(engine.run(Some(4)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events_of(&h, ROOM_N);
    let passed = of(&ev, "turn.passed");
    assert_eq!(passed.len(), 1);
    let who = s(&payload(passed[0])["persona_id"]);
    let reqs: Vec<_> = turn_requests(&ev)
        .into_iter()
        .filter(|r| r.1 == who)
        .collect();
    // The request of the passed turn (the last before the pass) and the
    // next one.
    let at = reqs
        .iter()
        .rposition(|r| r.0 < passed[0].seq)
        .expect("the passed turn's request");
    let notice =
        |l: &&str| l.ends_with(" has left the room.") || l.ends_with(" has joined the room.");
    let shown: Vec<&str> = reqs[at].3.lines().filter(notice).collect();
    assert!(!shown.is_empty(), "the passed turn was shown a notice");
    for l in &shown {
        assert!(l.contains(" (id: "), "O-R5: the id is in {l:?}");
    }
    let next = reqs.get(at + 1).expect("a turn after the pass");
    for l in &shown {
        assert!(!next.3.contains(l), "{l:?} shown again after a pass");
    }
    h.assert_replay_equal();
}

// v2.1 final fix I1: some OpenAI-compatible providers send `"arguments": ""`
// (or whitespace) for a tool without parameters. `pass` must still pass,
// not retry and end as a malformed call.
#[tokio::test]
async fn blank_pass_arguments_still_pass() {
    let h = Harness::new("blank_pass");
    let cfg = room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n",
    );
    let mut engine = start(&h, &cfg, "blank_pass");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events_of(&h, ROOM);

    let mut passed: Vec<String> = of(&ev, "turn.passed")
        .iter()
        .map(|e| s(&payload(e)["persona_id"]))
        .collect();
    passed.sort();
    assert_eq!(
        passed,
        ["innovator", "video-desk"],
        "both blank passes pass"
    );
    let pass = results(&ev, "pass");
    assert_eq!(pass.len(), 2, "one call each, no retry: {pass:?}");
    assert!(pass.iter().all(|p| p.0 == "ok"), "{pass:?}");
    assert!(of(&ev, "escape_attempt").is_empty());
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}
