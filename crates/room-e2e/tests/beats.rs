//! v2.1 Task 7 (design v2.1 §7, A12–A16): free talk in beats.
//!
//! The scenario (`beats.mock.json`): a room of three (rng seed 7:
//! `innovator`, `video-desk`, `moderator`), up to five beats, one day.
//! Beat 1: everyone speaks, and the innovator whispers to video-desk.
//! Beat 2: the innovator passes (with words beside the pass), video-desk
//! replies empty, the Moderator passes. Beat 3: all silent again, so the
//! day ends after beat 3 (two silent beats in a row); beats 4 and 5 are
//! never called (their reply, `MARK-LATE`, must appear nowhere).
//!
//! Ways it can fail, each covered below:
//! - A persona hears a message of its own beat (no snapshot), misses one
//!   of the previous beat, or a whisper reaches its recipient within the
//!   beat it was sent in (`everyone_hears_the_whole_beat`).
//! - A silent turn leaves "(passed)", the words beside a pass, or an empty
//!   line in any persona's prompt; `turn.passed` is not recorded; the
//!   operator's transcript does not mark silence
//!   (`silence_leaves_nothing_in_the_room`).
//! - The day runs on after two fully silent beats, or ends after one
//!   (`day_ends_after_two_silent_beats`).
//! - A turn still has a chair: a challenge slot, the Moderator last, a
//!   `system/chair` request, a chair line in the prompt or the rules
//!   table (`no_chair_no_order`, `moderator_is_ordinary`).
//! - The display order of a beat is not the seeded shuffle, differs
//!   between listeners, or differs on replay
//!   (`beat_order_seeded_and_replayable`).
//! - A budget clamp mid-beat does not stop the beat; the resumed beat asks
//!   a seat twice, skips one, shows a resumed seat its own beat, or
//!   shuffles differently (`beat_respects_caps_and_resumes_mid_beat`).
//! - `ask_floor` is still offered, registered or granted
//!   (`ask_floor_is_gone`).
//! - An old room keeps its chair rule, or records its retirement twice
//!   (`old_room_retires_the_chair_once`).
//! - Live projections differ from their replay.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Event, read_jsonl};
use room_core::id::{RoomId, SessionId};
use room_core::kinds::EventKind;
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::{beat, export};
use serde_json::Value;

const ROOM: &str = "room-beats";
const SEED: u64 = 7;
const KNOBS: &str = "[world]\npopulation = 3\nrounds_per_day = 5\n[persona]\nmutation_rate = 0.0\n";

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
            rng_seed: SEED,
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

async fn beats_room(h: &Harness) -> Vec<Event> {
    let cfg = room_e2e::mock_config(KNOBS);
    let mut engine = start(h, &cfg, "beats");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    events_of(h, ROOM)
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

/// One turn request: `(seq, day, beat, persona, system, user, tools)`.
#[derive(Debug, Clone)]
struct Req {
    seq: u64,
    beat: u32,
    persona: String,
    system: String,
    user: String,
    tools: Vec<String>,
}

fn turn_requests(ev: &[Event]) -> Vec<Req> {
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
                Some(Req {
                    seq: e.seq,
                    beat: e.round.unwrap(),
                    persona: e.actor.id.clone(),
                    system,
                    user: get("user"),
                    tools,
                })
            }
            _ => None,
        })
        .collect()
}

/// `(beat, slot, persona, text)` of every `turn.spoken`, in record order.
fn spoken(ev: &[Event]) -> Vec<(u32, u32, String, String)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::TurnSpoken(t) => Some((
                e.round.unwrap(),
                t.slot,
                t.persona_id.to_string(),
                t.text.clone(),
            )),
            _ => None,
        })
        .collect()
}

/// The seating order: `persona.seated`, in record order.
fn seats(ev: &[Event]) -> Vec<String> {
    of(ev, "persona.seated")
        .iter()
        .map(|e| s(&payload(e)["persona_id"]))
        .collect()
}

const BEAT1: [(&str, &str); 3] = [
    ("innovator", "MARK-A1"),
    ("video-desk", "MARK-B1"),
    ("moderator", "MARK-M1"),
];

#[tokio::test]
async fn everyone_hears_the_whole_beat() {
    let h = Harness::new("beats");
    let ev = beats_room(&h).await;
    let reqs = turn_requests(&ev);
    // Beat 1: nobody hears anyone of its own beat, whatever its seat.
    for r in reqs.iter().filter(|r| r.beat == 1) {
        for (_, mark) in BEAT1 {
            assert!(
                !r.user.contains(mark),
                "{} heard {mark} in beat 1",
                r.persona
            );
        }
        assert!(!r.user.contains("MARK-W1"), "no whisper within its beat");
    }
    // Beat 2: everyone hears the whole of beat 1, its own line included.
    let beat2: Vec<&Req> = reqs.iter().filter(|r| r.beat == 2).collect();
    assert_eq!(beat2.len(), 3, "every living persona is called once");
    for r in &beat2 {
        for (who, mark) in BEAT1 {
            assert!(
                r.user.contains(&format!("- {who}: {mark}")),
                "{} missed {who} ({mark}):\n{}",
                r.persona,
                r.user
            );
        }
        assert!(
            r.user
                .contains("\nSaid in the room since your last beat:\n")
        );
    }
    // The whisper reaches video-desk in the next beat, and only it.
    let vd2 = beat2.iter().find(|r| r.persona == "video-desk").unwrap();
    assert!(vd2.user.contains("MARK-W1"), "{}", vd2.user);
    for r in reqs.iter().filter(|r| r.persona != "video-desk") {
        assert!(!r.user.contains("MARK-W1"));
    }
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn silence_leaves_nothing_in_the_room() {
    let h = Harness::new("beats_silence");
    let ev = beats_room(&h).await;
    let reqs = turn_requests(&ev);
    for r in &reqs {
        assert!(!r.user.contains("(passed)"), "{}", r.user);
        assert!(
            !r.user.contains("MARK-QUIET"),
            "words beside a pass stay out"
        );
        assert!(!r.user.contains("MARK-LATE"));
    }
    // Beat 3 hears nothing at all of beat 2: no block, no empty lines.
    for r in reqs.iter().filter(|r| r.beat == 3) {
        assert!(
            !r.user.contains("Said in the room since your last beat:"),
            "{}",
            r.user
        );
        assert!(!r.user.contains("\n- innovator: \n") && !r.user.contains(": \n"));
    }
    // The pass is still recorded: turn.passed, one per pass.
    let passed: Vec<(u32, String)> = of(&ev, "turn.passed")
        .iter()
        .map(|e| (e.round.unwrap(), s(&payload(e)["persona_id"])))
        .collect();
    assert_eq!(
        passed,
        [
            (2, "innovator".to_owned()),
            (2, "moderator".to_owned()),
            (3, "innovator".to_owned()),
            (3, "moderator".to_owned()),
        ]
    );
    assert!(of(&ev, "escape_attempt").is_empty());
    assert!(of(&ev, "reflection.failed").is_empty());
    // A silent turn's `turn.spoken` says nothing.
    for t in spoken(&ev).iter().filter(|t| t.0 > 1) {
        assert!(t.3.trim().is_empty(), "{t:?}");
    }
    // The operator's transcript marks silence with one quiet line.
    let md = export::transcript_md(&h.store, &RoomId::new(ROOM)).unwrap();
    assert!(!md.contains("(passed)"), "{md}");
    assert_eq!(md.matches(" is silent").count(), 6, "{md}");
    assert!(md.contains("· "), "{md}");
    h.assert_replay_equal();
}

#[tokio::test]
async fn day_ends_after_two_silent_beats() {
    let h = Harness::new("beats_quiet");
    let ev = beats_room(&h).await;
    let beats: Vec<u32> = of(&ev, "turn.requested")
        .iter()
        .map(|e| e.round.unwrap())
        .collect();
    assert_eq!(
        beats,
        [1, 1, 1, 2, 2, 2, 3, 3, 3],
        "beats 4 and 5 never run"
    );
    let ended = of(&ev, "day.ended");
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].round, Some(3), "the day ends on its last beat");
    // The end of the day still runs: everyone reflects.
    let reflected: Vec<&Event> = ev
        .iter()
        .filter(|e| matches!(&e.body, EventKind::MemoryWritten(_)) && e.day == Some(1))
        .collect();
    assert!(reflected.len() >= 3);
    let text = room_engine::report::render(&h.store, &RoomId::new(ROOM), 1).unwrap();
    assert!(
        text.contains("The day ended quietly after beat 3: beats 2 and 3 were silent."),
        "{text}"
    );
}

#[tokio::test]
async fn no_chair_no_order() {
    let h = Harness::new("beats_no_chair");
    let ev = beats_room(&h).await;
    let seats = seats(&ev);
    assert_eq!(seats.len(), 3);
    // Every beat calls every seat once, at its seat index; no challenge.
    for b in 1..=3 {
        let mut got: Vec<(u32, String)> = of(&ev, "turn.requested")
            .iter()
            .filter(|e| e.round == Some(b))
            .map(|e| {
                let p = payload(e);
                assert_eq!(p["challenge"], false);
                assert!(!s(&p["reason"]).contains("chair"), "{p}");
                assert_ne!(e.actor.id, "chair");
                (
                    u32::try_from(p["slot"].as_u64().unwrap()).unwrap(),
                    s(&p["persona_id"]),
                )
            })
            .collect();
        got.sort();
        let want: Vec<(u32, String)> = seats
            .iter()
            .enumerate()
            .map(|(i, p)| (u32::try_from(i).unwrap(), p.clone()))
            .collect();
        assert_eq!(got, want, "beat {b}");
    }
    for e in of(&ev, "model.request") {
        let kind = &payload(e)["body"];
        assert!(!kind.to_string().contains("challenge turn"));
    }
    for r in turn_requests(&ev) {
        let how = &r.system[r.system.find("How the room works:").unwrap()..];
        assert!(!how.to_lowercase().contains("chair"), "{how}");
        assert!(!r.system.contains("speaks last"));
        assert!(r.system.contains("Each day has beats."), "{}", r.system);
        assert!(r.user.starts_with(&format!("Day 1, beat {}.", r.beat)));
    }
    // A fresh room never seeds a chair rule.
    assert!(
        of(&ev, "rule.applied")
            .iter()
            .all(|e| payload(e)["rule"] != "chair")
    );
    h.assert_replay_equal();
}

#[tokio::test]
async fn moderator_is_ordinary() {
    let h = Harness::new("beats_moderator");
    let ev = beats_room(&h).await;
    let seats = seats(&ev);
    let at = seats.iter().position(|p| p == "moderator").unwrap();
    for e in of(&ev, "turn.requested") {
        let p = payload(e);
        if p["persona_id"] == "moderator" {
            assert_eq!(p["slot"].as_u64().unwrap(), at as u64, "its own seat");
        }
    }
    // The same mechanics as everyone else.
    let reqs = turn_requests(&ev);
    // The mechanics lines (before the door lines, which follow each
    // persona's own tools).
    let how = |r: &Req| -> Vec<String> {
        let start = r.system.find("How the room works:").unwrap();
        r.system[start..]
            .lines()
            .take(5)
            .map(str::to_owned)
            .collect()
    };
    let m = reqs.iter().find(|r| r.persona == "moderator").unwrap();
    let o = reqs.iter().find(|r| r.persona == "innovator").unwrap();
    assert_eq!(how(m), how(o));
    assert!(!m.system.contains("Moderator chairs"));
    // A vote on the chair is refused: there is no such rule.
    let rules = room_engine::rules::RULES;
    assert!(!rules.contains(&"chair"), "{rules:?}");
    let err = room_engine::rules::validate_patch(
        "chair",
        &serde_json::json!({"value": {"moderator_id": "innovator", "moderator_last": true, "challenge_every": 0}}),
    )
    .unwrap_err();
    assert!(err.contains("not a rule"), "{err}");
}

#[tokio::test]
async fn beat_order_seeded_and_replayable() {
    let h = Harness::new("beats_order");
    let ev = beats_room(&h).await;
    let seats = seats(&ev);
    let reqs = turn_requests(&ev);
    // Beat 1's messages, in seat order, then the seeded shuffle.
    let by_seat: Vec<&str> = seats
        .iter()
        .map(|p| BEAT1.iter().find(|(w, _)| w == p).unwrap().1)
        .collect();
    let order = beat::display_order(SEED, 1, 1, by_seat.len());
    let mut sorted = order.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, [0, 1, 2], "a permutation");
    let want: Vec<&str> = order.iter().map(|&i| by_seat[i]).collect();
    for r in reqs.iter().filter(|r| r.beat == 2) {
        let mut got: Vec<(usize, &str)> = BEAT1
            .iter()
            .map(|(_, m)| (r.user.find(m).unwrap(), *m))
            .collect();
        got.sort_unstable();
        let got: Vec<&str> = got.into_iter().map(|(_, m)| m).collect();
        assert_eq!(got, want, "{} hears beat 1 in the seeded order", r.persona);
    }
    // The draw is keyed by day and beat: not the same order every beat.
    let orders: std::collections::BTreeSet<Vec<usize>> = (1..=20)
        .map(|b| beat::display_order(SEED, 1, b, 3))
        .collect();
    assert!(orders.len() > 1, "{orders:?}");
    // Same seed, same log: a second run is byte-equal.
    let again = Harness::new("beats_order_again");
    let ev2 = beats_room(&again).await;
    let a: Vec<String> = turn_requests(&ev).into_iter().map(|r| r.user).collect();
    let b: Vec<String> = turn_requests(&ev2).into_iter().map(|r| r.user).collect();
    assert_eq!(a, b);
    h.assert_replay_equal();
}

/// The spend before each `budget.reserved` plus its estimate, and whether
/// the call it reserves for is a chat call.
fn needs(all: &[Event]) -> Vec<(u64, f64, bool)> {
    let mut spent = 0.0f64;
    let mut out = vec![];
    for (i, e) in all.iter().enumerate() {
        if let EventKind::BudgetReserved(r) = &e.body {
            let chat = all.get(i + 1).is_some_and(
                |n| matches!(&n.body, EventKind::ModelRequest(m) if m.body.get("messages").is_some()),
            );
            out.push((e.seq, spent + r.usd.get(), chat));
        }
        if let Some(c) = &e.cost {
            spent += c.usd.get();
        }
    }
    out
}

// A16: calls of a beat run one after another against the same pre-beat
// snapshot (the sequential equivalent of `concurrent_beat_respects_caps`).
#[tokio::test]
async fn beat_respects_caps_and_resumes_mid_beat() {
    // A probe run: the caps sit between the most any call before the
    // beat's second seat needed and what that seat's call needs.
    let (cap, probe_spoken, probe_beat2) = {
        let probe = Harness::new("beats_probe");
        let all = beats_room(&probe).await;
        let second = of(&all, "turn.requested")
            .into_iter()
            .find(|e| e.round == Some(1) && payload(e)["slot"] == 1)
            .expect("seat 1, beat 1")
            .seq;
        let n = needs(&all);
        let before = n
            .iter()
            .filter(|x| x.0 < second)
            .map(|x| x.1)
            .fold(0.0, f64::max);
        let at = n.iter().find(|x| x.0 > second && x.2).expect("its call").1;
        assert!(at > before, "{at} vs {before}");
        let beat2: Vec<(String, String)> = turn_requests(&all)
            .into_iter()
            .filter(|r| r.beat == 2)
            .map(|r| (r.persona, r.user))
            .collect();
        ((before + at) / 2.0, spoken(&all), beat2)
    };
    let h = Harness::new("beats_cap");
    let capped = room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = 1\npopulation = 3\nrounds_per_day = 5\n\
             cost_pressure_usd_per_day = {cap:?}\n[persona]\nmutation_rate = 0.0\n"
        ),
        cap,
        cap,
        cap,
    );
    let mut engine = start(&h, &capped, "beats");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Paused);
    drop(engine);
    let ev = events_of(&h, ROOM);
    assert_eq!(of(&ev, "budget.clamped").len(), 1);
    assert_eq!(ev.last().unwrap().body.name(), "room.paused");
    assert_eq!(spoken(&ev).len(), 1, "only seat 0 spoke before the clamp");
    // Resumed: seat 0 is not asked again, seats 1 and 2 still do not hear
    // seat 0's line of their own beat, and beat 2 hears the same shuffle.
    let uncapped = room_e2e::with_seeds(room_e2e::mock_config(KNOBS));
    let mut engine = resume(&h, &uncapped, "beats", ROOM);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events_of(&h, ROOM);
    assert_eq!(spoken(&ev), probe_spoken);
    let first = &spoken(&ev)[0];
    let first_mark = BEAT1.iter().find(|(w, _)| *w == first.2).unwrap().1;
    for r in turn_requests(&ev).iter().filter(|r| r.beat == 1) {
        assert!(!r.user.contains(first_mark), "{}", r.persona);
    }
    let beat2: Vec<(String, String)> = turn_requests(&ev)
        .into_iter()
        .filter(|r| r.beat == 2)
        .map(|r| (r.persona, r.user))
        .collect();
    assert_eq!(beat2, probe_beat2);
    h.assert_replay_equal();
}

#[tokio::test]
async fn ask_floor_is_gone() {
    assert!(!room_tools::tools::ROOM_TOOLS.contains(&"ask_floor"));
    assert!(
        room_tools::tools::REGISTRY
            .iter()
            .all(|t| *t != "ask_floor")
    );
    let h = Harness::new("beats_no_floor");
    let ev = beats_room(&h).await;
    for r in turn_requests(&ev) {
        assert!(!r.tools.iter().any(|t| t == "ask_floor"), "{:?}", r.tools);
        assert!(r.tools.iter().any(|t| t == "pass"));
        assert!(!r.system.contains("ask_floor"));
    }
    for e in of(&ev, "persona.born") {
        assert!(!payload(e).to_string().contains("ask_floor"));
    }
    assert!(ev.iter().all(|e| !e.body.name().starts_with("floor.")));
}

#[tokio::test]
async fn old_room_retires_the_chair_once() {
    const ROOM_MAIN: &str = "room-main";
    let dir = room_e2e::fixture_path("main_day_one");
    let src = tempfile::tempdir().unwrap();
    let db = src.path().join("main.db");
    std::fs::copy(dir.join("room.db"), &db).unwrap();
    let old: Vec<Event> = read_jsonl(&std::fs::read(dir.join("events.jsonl")).unwrap()).unwrap();
    let h = Harness::migrated("old_room_retires_the_chair_once", &db, &old);
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(""));
    let retired = |h: &Harness| -> Vec<(String, String)> {
        of(&events_of(h, ROOM_MAIN), "rule.retired")
            .iter()
            .map(|e| (s(&payload(e)["rule"]), e.actor.id.clone()))
            .collect()
    };
    let mut engine = resume(&h, &cfg, "tools_granted", ROOM_MAIN);
    assert_eq!(retired(&h), [("chair".to_owned(), "rules".to_owned())]);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    drop(resume(&h, &cfg, "tools_granted", ROOM_MAIN));
    assert_eq!(retired(&h).len(), 1, "once");
    let ev = events_of(&h, ROOM_MAIN);
    for r in turn_requests(&ev)
        .iter()
        .filter(|r| r.seq > old.last().unwrap().seq)
    {
        assert!(!r.system.contains("- chair (v"), "{}", r.system);
    }
    h.assert_replay_equal();
}

// v2.1 Task 7 fix round 1. The scenario (`beats_acts.mock.json`), up to
// five beats: beat 1, the innovator notes on the commons and everyone
// speaks; beat 2, the innovator says nothing but whispers, the others
// pass; beats 3 and 4, everyone passes. Ways it can fail:
// - A note written in a beat reaches a later seat of the same beat
//   through recall (or the commons block) (`a_note_waits_for_the_next_beat`).
// - A beat where someone only acts (a whisper, a vote, a search) counts
//   as silent, so the day ends after beat 3 instead of beat 4 (ruling
//   O-R11, `acting_is_not_silence`).
async fn acts_room(h: &Harness) -> Vec<Event> {
    let cfg = room_e2e::mock_config(KNOBS);
    let mut engine = start(h, &cfg, "beats_acts");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    events_of(h, ROOM)
}

#[tokio::test]
async fn a_note_waits_for_the_next_beat() {
    let h = Harness::new("beats_note");
    let ev = acts_room(&h).await;
    assert_eq!(of(&ev, "commons.noted").len(), 1);
    let reqs = turn_requests(&ev);
    for r in reqs.iter().filter(|r| r.beat == 1) {
        assert!(
            !r.user.contains("MARK-NOTE"),
            "{} recalled it:\n{}",
            r.persona,
            r.user
        );
    }
    for r in reqs.iter().filter(|r| r.beat == 2) {
        assert!(r.user.contains("MARK-NOTE"), "{}:\n{}", r.persona, r.user);
    }
    h.assert_replay_equal();
}

#[tokio::test]
async fn acting_is_not_silence() {
    let h = Harness::new("beats_acts");
    let ev = acts_room(&h).await;
    assert_eq!(of(&ev, "whisper.sent").len(), 1);
    let beats: Vec<u32> = of(&ev, "turn.requested")
        .iter()
        .map(|e| e.round.unwrap())
        .collect();
    assert_eq!(beats, [1, 1, 1, 2, 2, 2, 3, 3, 3, 4, 4, 4], "beat 2 acted");
    let text = room_engine::report::render(&h.store, &RoomId::new(ROOM), 1).unwrap();
    assert!(
        text.contains("The day ended quietly after beat 4: beats 3 and 4 were silent."),
        "{text}"
    );
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}
