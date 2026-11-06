//! v2.1 Task 2 (design v2.1 §3 A4, A5; rulings O-R2, O-R4, O-R5): free
//! speaking. A persona may `pass` its turn, or `ask_floor` for one extra
//! turn in the same round; the chair grants extra turns after everyone has
//! had a turn, in request order, at most one per persona per round, and
//! the Moderator still speaks last. Living personas born before v2.1 are
//! granted the new tools once, by a recorded system event.
//!
//! The scenario (`free_speaking.mock.json`): a room of three (rng seed 7:
//! `innovator`, `video-desk`, `moderator`), two rounds, one day. Round 1:
//! the innovator asks for the floor; video-desk passes and asks too; the
//! innovator's extra turn asks again (refused: an extra turn cannot ask);
//! video-desk speaks in its extra turn; the Moderator's closing turn asks
//! (refused: nobody speaks after it). Round 2 (a challenge round): the
//! innovator asks twice in one turn (the second is refused), video-desk
//! replies empty (a glitch, not a pass), the innovator's challenge turn
//! asks again (refused), the innovator has its one extra turn, then the
//! Moderator.
//!
//! Ways it can fail, each covered below:
//! - A pass is not recorded as `turn.passed { persona_id, round }`, is
//!   recorded as a failure or an escape, shows the model's words instead of
//!   "(passed)", or counts as a reflection failure
//!   (`pass_is_recorded_not_failed`).
//! - An empty reply without `pass` becomes a pass.
//! - `ask_floor` is not recorded as `floor.asked`; an extra turn is granted
//!   twice to one persona in a round, out of request order, before
//!   everyone had a turn, without `floor.granted`, or an extra turn may
//!   itself ask again (`ask_floor_grants_one_extra_turn_per_round`).
//! - The Moderator does not speak last; the challenge turn moves after the
//!   extra turns (`moderator_still_last`).
//! - An extra turn skips the budget gate, or a clamp in it does not pause
//!   the room; on resume the grant is recorded again or the turn is lost
//!   (`extra_turns_respect_caps`).
//! - A persona born before v2.1 never gets `pass` / `ask_floor`, gets them
//!   twice (on every resume), or the gateway still denies them; an old
//!   event changes (`living_personas_get_new_tools_once`).
//! - A notice shown on a passed turn is shown again on the next turn
//!   (`pass_marks_notices_seen`), or a notice lacks the persona id (O-R5).
//! - The prompt still says everyone speaks once, or does not state pass,
//!   ask_floor, extra turns and the Moderator's last word.
//! - The daily report does not count passes and extra turns.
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
    assert_eq!(t.3, "(passed)", "the room sees a pass, not the words");
    assert!(passed[0].seq < t.5, "turn.passed before its turn.spoken");
    // The pass itself is `ok`: not an error, not an escape.
    let pass = results(&ev, "pass");
    assert_eq!(pass.len(), 1);
    assert_eq!(pass[0].0, "ok", "{:?}", pass[0]);
    assert!(
        of(&ev, "escape_attempt")
            .iter()
            .all(|e| !matches!(payload(e)["tool"].as_str(), Some("pass" | "ask_floor"))),
        "a pass or an ask is never an escape"
    );
    // Not a reflection failure: video-desk reflected as everyone did.
    assert!(of(&ev, "reflection.failed").is_empty());
    assert!(
        ev.iter().any(|e| e.actor.id == "video-desk"
            && matches!(&e.body, EventKind::MemoryWritten(_))
            && e.day == Some(1)),
        "video-desk reflected"
    );
    // An empty reply without `pass` stays an empty turn, not a pass.
    let empty = turns
        .iter()
        .find(|t| t.0 == 2 && t.2 == "video-desk")
        .expect("video-desk round 2");
    assert_eq!(empty.3, "");
    assert!(
        passed
            .iter()
            .all(|e| e.turn_id.as_ref().unwrap().as_str() != empty.4)
    );
    // The others see "(passed)" in their recent turns; the transcript too.
    let reqs = turn_requests(&ev);
    assert!(
        reqs.iter()
            .any(|r| r.0 > t.5 && r.3.contains("\n- video-desk: (passed)\n")),
        "the next prompt shows the pass"
    );
    let md = export::transcript_md(&h.store, &RoomId::new(ROOM)).unwrap();
    assert!(md.contains("\n(passed)\n"), "{md}");
    // The report counts passes and extra turns, and a pass is not speech.
    let text = report::render(&h.store, &RoomId::new(ROOM), 1).unwrap();
    assert!(text.contains("\nPasses: 1; extra turns: 3\n"), "{text}");
    assert!(text.contains("- video-desk: 2 turns\n"), "{text}");
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn ask_floor_grants_one_extra_turn_per_round() {
    let h = Harness::new("free_speaking_floor");
    free_room(&h).await;
    let ev = events_of(&h, ROOM);

    let asked: Vec<(u32, String, String, String)> = of(&ev, "floor.asked")
        .iter()
        .map(|e| {
            let p = payload(e);
            assert_eq!(e.actor.id, s(&p["persona_id"]), "the persona's own act");
            assert_eq!(p["round"].as_u64().map(|r| r as u32), e.round);
            (
                e.round.unwrap(),
                s(&p["persona_id"]),
                s(&p["reason"]),
                e.id.to_string(),
            )
        })
        .collect();
    let who: Vec<(u32, &str)> = asked.iter().map(|a| (a.0, a.1.as_str())).collect();
    assert_eq!(
        who,
        [(1, "innovator"), (1, "video-desk"), (2, "innovator")],
        "every ask a first turn of the round made, once per persona"
    );
    assert_eq!(asked[0].2, "I want to answer whoever speaks after me.");

    let granted: Vec<(u32, String, u32, Option<String>, u64)> = of(&ev, "floor.granted")
        .iter()
        .map(|e| {
            let p = payload(e);
            assert_eq!(e.actor.id, "chair");
            (
                e.round.unwrap(),
                s(&p["persona_id"]),
                p["slot"].as_u64().unwrap() as u32,
                e.caused_by.as_ref().map(ToString::to_string),
                e.seq,
            )
        })
        .collect();
    let got: Vec<(u32, &str, u32)> = granted.iter().map(|g| (g.0, g.1.as_str(), g.2)).collect();
    assert_eq!(
        got,
        [
            (1, "innovator", 2),
            (1, "video-desk", 3),
            (2, "innovator", 3)
        ],
        "in request order, after the round's own slots"
    );
    for (g, a) in granted.iter().zip(&asked) {
        assert_eq!(g.3.as_deref(), Some(a.3.as_str()), "caused by its ask");
    }
    // Each grant is followed by that persona's turn in its slot, after
    // every turn the chair's order gave the round.
    let turns = spoken(&ev);
    for g in &granted {
        let t = turns
            .iter()
            .find(|t| t.0 == g.0 && t.1 == g.2)
            .expect("the extra turn");
        assert_eq!(t.2, g.1);
        assert!(t.5 > g.4);
        let firsts = turns
            .iter()
            .filter(|t| t.0 == g.0 && t.1 < 3 && !(g.0 == 1 && t.1 == 2));
        for f in firsts {
            assert!(f.5 < g.4, "extra turn before everyone had a turn: {f:?}");
        }
        let req = of(&ev, "turn.requested")
            .into_iter()
            .find(|e| e.turn_id.as_ref().unwrap().as_str() == t.4)
            .unwrap();
        assert!(s(&payload(req)["reason"]).contains("extra turn"), "{req:?}");
        assert_eq!(
            req.caused_by.as_ref().map(ToString::to_string),
            Some(
                of(&ev, "floor.granted")
                    .iter()
                    .find(|e| e.seq == g.4)
                    .unwrap()
                    .id
                    .to_string()
            )
        );
    }
    // Refused, plainly, nothing recorded: an extra turn asking again, the
    // closing Moderator asking, a second ask in one turn, an ask in a
    // challenge turn after the round's ask.
    let asks = results(&ev, "ask_floor");
    let outcomes: Vec<&str> = asks.iter().map(|a| a.0.as_str()).collect();
    assert_eq!(
        outcomes,
        ["ok", "ok", "failed", "failed", "ok", "failed", "failed"],
        "{asks:#?}"
    );
    assert!(asks[2].1.contains("extra turn"), "{}", asks[2].1);
    assert!(asks[3].1.contains("speaks last"), "{}", asks[3].1);
    assert!(asks[5].1.contains("already asked"), "{}", asks[5].1);
    assert!(asks[6].1.contains("already asked"), "{}", asks[6].1);
    // At most one extra turn per persona per round.
    for round in [1, 2] {
        let mut extra: Vec<&str> = granted
            .iter()
            .filter(|g| g.0 == round)
            .map(|g| g.1.as_str())
            .collect();
        let n = extra.len();
        extra.sort_unstable();
        extra.dedup();
        assert_eq!(extra.len(), n, "round {round}");
    }
    h.assert_replay_equal();
}

#[tokio::test]
async fn moderator_still_last() {
    let h = Harness::new("free_speaking_order");
    free_room(&h).await;
    let ev = events_of(&h, ROOM);
    let order: Vec<(u32, u32, String)> = spoken(&ev).into_iter().map(|t| (t.0, t.1, t.2)).collect();
    let want: Vec<(u32, u32, String)> = [
        (1, 0, "innovator"),
        (1, 1, "video-desk"),
        (1, 2, "innovator"),
        (1, 3, "video-desk"),
        (1, 4, "moderator"),
        (2, 0, "innovator"),
        (2, 1, "video-desk"),
        (2, 2, "innovator"),
        (2, 3, "innovator"),
        (2, 4, "moderator"),
    ]
    .iter()
    .map(|(r, s, p)| (*r, *s, (*p).to_owned()))
    .collect();
    assert_eq!(order, want);
    // Round 2's challenge turn keeps its place, before the extra turns.
    let challenged: Vec<u32> = of(&ev, "turn.requested")
        .iter()
        .filter(|e| payload(e)["challenge"] == true)
        .map(|e| payload(e)["slot"].as_u64().unwrap() as u32)
        .collect();
    assert_eq!(challenged, [2]);
    // The prompt states the mechanics, plainly.
    let reqs = turn_requests(&ev);
    assert!(!reqs.is_empty());
    for (seq, _, system, _, tools) in &reqs {
        assert!(!system.contains("speaks once"), "seq {seq}");
        for line in [
            "- Each day has rounds. In a round everyone seated has a turn; extra turns come \
             after everyone has had theirs, and the Moderator chairs and speaks last.\n",
            "- pass ends your turn without speaking.\n",
            "- ask_floor asks for one extra turn this round; extra turns are given in the \
             order asked, at most one each a round.\n",
        ] {
            assert!(system.contains(line), "seq {seq} lacks {line:?}:\n{system}");
        }
        assert!(tools.iter().any(|t| t == "pass") && tools.iter().any(|t| t == "ask_floor"));
    }
    h.assert_replay_equal();
}

/// The spend before each `budget.reserved` plus its estimate, and whether
/// the call it reserves for is a chat call.
fn needs(all: &[Event]) -> Vec<(u64, f64, bool)> {
    let mut spent = 0.0f64;
    let mut out = vec![];
    for (i, e) in all.iter().enumerate() {
        if let EventKind::BudgetReserved(r) = &e.body {
            let chat = all
                .get(i + 1)
                .is_some_and(|n| matches!(&n.body, EventKind::ModelRequest(m) if m.body.get("messages").is_some()));
            out.push((e.seq, spent + r.usd.get(), chat));
        }
        if let Some(c) = &e.cost {
            spent += c.usd.get();
        }
    }
    out
}

#[tokio::test]
async fn extra_turns_respect_caps() {
    // A probe run: the caps then sit between the most any call before the
    // first grant needed and what the first extra turn's call needs.
    let (cap, probe_order) = {
        let probe = Harness::new("free_speaking_probe");
        free_room(&probe).await;
        let all = probe.store.events(None).unwrap();
        let grant = all
            .iter()
            .find(|e| e.body.name() == "floor.granted")
            .expect("a grant")
            .seq;
        let n = needs(&all);
        let before = n
            .iter()
            .filter(|x| x.0 < grant)
            .map(|x| x.1)
            .fold(0.0, f64::max);
        let extra = n
            .iter()
            .find(|x| x.0 > grant && x.2)
            .expect("the extra turn's call")
            .1;
        assert!(extra > before, "{extra} vs {before}");
        let order: Vec<(u32, u32, String)> =
            spoken(&all).into_iter().map(|t| (t.0, t.1, t.2)).collect();
        ((before + extra) / 2.0, order)
    };
    let h = Harness::new("free_speaking_cap");
    let capped = room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = 1\npopulation = 3\nrounds_per_day = 2\n\
             cost_pressure_usd_per_day = {cap:?}\n[persona]\nmutation_rate = 0.0\n"
        ),
        cap,
        cap,
        cap,
    );
    let mut engine = start(&h, &capped, "free_speaking");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Paused);
    drop(engine);
    let ev = events_of(&h, ROOM);
    assert_eq!(of(&ev, "floor.granted").len(), 1, "the first grant");
    assert_eq!(of(&ev, "budget.clamped").len(), 1);
    assert_eq!(ev.last().unwrap().body.name(), "room.paused");
    let turns = spoken(&ev);
    assert!(
        !turns.iter().any(|t| t.0 == 1 && t.1 == 2),
        "the clamped extra turn did not speak"
    );
    // Resumed under room.toml's own caps: the extra turn is taken again,
    // the grant is not recorded twice, and the day ends as the probe did.
    let uncapped = room_e2e::with_seeds(room_e2e::mock_config(KNOBS));
    let mut engine = resume(&h, &uncapped, "free_speaking", ROOM);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events_of(&h, ROOM);
    let grants: Vec<(u32, String)> = of(&ev, "floor.granted")
        .iter()
        .map(|e| (e.round.unwrap(), s(&payload(e)["persona_id"])))
        .collect();
    assert_eq!(grants.len(), 3, "{grants:?}");
    let order: Vec<(u32, u32, String)> = spoken(&ev).into_iter().map(|t| (t.0, t.1, t.2)).collect();
    assert_eq!(order, probe_order);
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
                    "ask_floor".to_owned(),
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
        assert!(r.4.iter().any(|t| t == "pass") && r.4.iter().any(|t| t == "ask_floor"));
        assert!(r.4.iter().any(|t| t == "propose_norm")); // v2.1 Task 3
        assert!(r.4.iter().any(|t| t == "whisper")); // v2.1 Task 4
        assert!(r.4.iter().any(|t| t == "rewrite_philosophy")); // v2.1 Task 5
    }
    assert_eq!(of(&ev, "turn.passed").len(), 1);
    assert_eq!(of(&ev, "floor.asked").len(), 1);
    assert_eq!(of(&ev, "floor.granted").len(), 1);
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
         mutation_rate = 0.0\nmemory_retention_days = 1\n[social]\nseed_memories = \"rich\"\n",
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
