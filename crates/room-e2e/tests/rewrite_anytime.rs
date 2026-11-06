//! v2.1 Task 5 (design v2.1 §3 A9, A10): a persona can rewrite its
//! philosophy during a turn, not only at night; a reflection writes 1 to 8
//! memories.
//!
//! The scenario (`rewrite_anytime.mock.json`): a room of three (rng seed 7:
//! `innovator`, `video-desk`, `moderator`), two rounds a day, two days.
//! - Day 1, round 1: the innovator calls `rewrite_philosophy` five times:
//!   no evidence (refused), evidence that names nothing (refused), blank
//!   text (refused), T1 citing `evt_0001` and `mem_nope` (rewritten,
//!   `mem_nope` dropped), T2 (clamped: once a round).
//! - Day 1, round 2: T1 again (refused: it is the current text), then T2
//!   (rewritten: a new round).
//! - Day 1, night: the innovator writes 8 memories and rewrites to T3 (a
//!   night rewrite on a day with turn rewrites); video-desk writes 10
//!   (the first 8 are kept); the Moderator writes 1.
//! - Day 2, round 1: video-desk rewrites to V1 during its turn.
//!
//! Ways it can fail, each covered below:
//! - A turn rewrite is not a `persona.versioned` with `by`, `reason`,
//!   `evidence` and `self_rewrite`, is not marked as a turn's
//!   (`by.via = "turn"`), or is not caused by its tool call.
//! - The next turn still shows the old philosophy
//!   (`midday_rewrite_recorded_and_counted`).
//! - Vitality ignores a turn rewrite, or counts a day's rewrites other than
//!   start-of-day against end-of-day.
//! - A second rewrite in a round is written, or a refused one uses up the
//!   round (`one_rewrite_per_round`).
//! - A turn rewrite skips a check a night rewrite makes: evidence, blank
//!   text, the current text (`midday_rewrite_validated_like_night`).
//! - A night rewrite is refused after a turn rewrite the same day.
//! - A reflection of 1 or 8 memories is refused; more than 8 is refused or
//!   writes more than 8, or the dropped ones are not listed
//!   (`reflection_accepts_one_to_eight`, `more_than_eight_keeps_first_eight`).
//! - The prompt line or the tool schema is missing.
//! - Live projections differ from their replay.

use std::sync::Arc;

use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::EventKind;
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::vitality::text_delta;
use serde_json::Value;

const ROOM: &str = "room-rewrite-anytime";
const KNOBS: &str = "[world]\npopulation = 3\nrounds_per_day = 2\n[persona]\nmutation_rate = 0.0\n\
                     stagnation_days = 30\n";
const LINE: &str =
    "rewrite_philosophy rewrites your philosophy now, in your own words; it is permanent.";
const T1: &str = "I start things, and today I learned to start them with someone.";
const T2: &str = "I start things with someone, and I finish what we start.";
const T3: &str = "At night I see it plainly: I start things with others and stay to finish them.";
const V1: &str = "I record what happens, and now I record what I am unsure of too.";

async fn rewrite_room(h: &Harness) {
    let cfg = room_e2e::mock_config(KNOBS);
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(
        &cfg,
        Arc::new(h.mock("rewrite_anytime")),
        kill.clone(),
        None,
    );
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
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
    .unwrap();
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
}

fn events_of(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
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

fn cause<'a>(ev: &'a [Event], e: &Event) -> &'a Event {
    ev.iter()
        .find(|c| Some(&c.id) == e.caused_by.as_ref())
        .unwrap()
}

/// `tool.result`s of `rewrite_philosophy`:
/// `(day, round, persona, outcome, result)`.
fn results(ev: &[Event]) -> Vec<(u32, u32, String, String, Value)> {
    of(ev, "tool.result")
        .into_iter()
        .filter(|e| payload(e)["tool"] == "rewrite_philosophy")
        .map(|e| {
            let p = payload(e);
            (
                e.day.unwrap(),
                e.round.unwrap(),
                cause(ev, e).actor.id.clone(),
                s(&p["outcome"]),
                p["result"].clone(),
            )
        })
        .collect()
}

/// A version after the seed: `(day, round, persona, version, via, text,
/// payload)`.
type Version = (u32, Option<u32>, String, u64, String, String, Value);

/// `persona.versioned` after the seeds.
fn versions(ev: &[Event]) -> Vec<Version> {
    of(ev, "persona.versioned")
        .into_iter()
        .filter(|e| payload(e)["version"].as_u64() > Some(1))
        .map(|e| {
            let p = payload(e);
            (
                e.day.unwrap(),
                e.round,
                s(&p["persona_id"]),
                p["version"].as_u64().unwrap(),
                s(&p["provenance"]["by"]["via"]),
                s(&p["philosophy"]),
                p,
            )
        })
        .collect()
}

fn seed_text(ev: &[Event], persona: &str) -> String {
    of(ev, "persona.versioned")
        .into_iter()
        .map(payload)
        .find(|p| p["persona_id"] == persona && p["version"] == 1)
        .map(|p| s(&p["philosophy"]))
        .unwrap()
}

/// Turn model requests of `persona`: `(day, round, system, tools)`.
fn turns(ev: &[Event], persona: &str) -> Vec<(u32, u32, String, Vec<String>)> {
    ev.iter()
        .filter(|e| e.actor.id == persona && e.turn_id.is_some())
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                let system = r.body["messages"]
                    .as_array()?
                    .iter()
                    .find(|m| m["role"] == "system")
                    .map(|m| s(&m["content"]))?;
                let tools = r.body["tools"]
                    .as_array()
                    .map(|t| t.iter().map(|t| s(&t["function"]["name"])).collect())
                    .unwrap_or_default();
                Some((e.day.unwrap(), e.round.unwrap(), system, tools))
            }
            _ => None,
        })
        .collect()
}

/// `vitality.computed.rewrite_delta` of `persona` on `day`.
fn rewrite_delta(ev: &[Event], persona: &str, day: u32) -> f64 {
    of(ev, "vitality.computed")
        .into_iter()
        .filter(|e| e.day == Some(day))
        .map(payload)
        .find(|p| p["persona_id"] == persona)
        .and_then(|p| p["rewrite_delta"].as_f64())
        .unwrap_or_else(|| panic!("no vitality of {persona} on day {day}"))
}

fn reflect_results(ev: &[Event], persona: &str) -> Vec<(u32, String, Value)> {
    of(ev, "tool.result")
        .into_iter()
        .filter(|e| payload(e)["tool"] == "reflect" && cause(ev, e).actor.id == persona)
        .map(|e| {
            let p = payload(e);
            (e.day.unwrap(), s(&p["outcome"]), p["result"].clone())
        })
        .collect()
}

fn memories_of(ev: &[Event], persona: &str, day: u32) -> Vec<String> {
    of(ev, "memory.written")
        .into_iter()
        .filter(|e| e.day == Some(day) && e.actor.id == persona)
        .map(payload)
        .filter(|p| p["persona_id"] == persona)
        .map(|p| s(&p["text"]))
        .collect()
}

#[tokio::test]
async fn midday_rewrite_recorded_and_counted() {
    let h = Harness::new("rewrite_anytime");
    rewrite_room(&h).await;
    let ev = events_of(&h);

    // Recorded: two turn rewrites and a night one for the innovator on
    // day 1, one turn rewrite for video-desk on day 2.
    let v = versions(&ev);
    let got: Vec<(u32, &str, u64, &str, &str)> = v
        .iter()
        .map(|x| (x.0, x.2.as_str(), x.3, x.4.as_str(), x.5.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            (1, "innovator", 2, "turn", T1),
            (1, "innovator", 3, "turn", T2),
            (1, "innovator", 4, "reflect", T3),
            (2, "video-desk", 2, "turn", V1),
        ]
    );
    assert_eq!(v[0].1, Some(1), "during round 1");
    assert_eq!(v[1].1, Some(2), "during round 2");
    for (_, _, persona, _, _, _, p) in &v {
        assert_eq!(p["mutation"], "self_rewrite");
        assert_eq!(p["provenance"]["by"]["kind"], "persona");
        assert_eq!(p["provenance"]["by"]["id"], persona.as_str());
        assert!(!s(&p["provenance"]["reason"]).is_empty());
        // Ids that name nothing are dropped, as at night.
        assert_eq!(p["provenance"]["evidence"], serde_json::json!(["evt_0001"]));
        assert!(s(&p["diff"]).starts_with("--- v"), "{p}");
    }
    assert_eq!(v[0].6["provenance"]["reason"], "Speaking first worked.");
    // Each is the persona's own act, caused by its tool call.
    for e in of(&ev, "persona.versioned")
        .into_iter()
        .filter(|e| payload(e)["version"].as_u64() > Some(1))
    {
        let p = payload(e);
        assert_eq!(e.actor.id, s(&p["persona_id"]));
        let called = cause(&ev, e);
        assert_eq!(called.body.name(), "tool.called");
        let tool = s(&payload(called)["tool"]);
        let want = if s(&p["provenance"]["by"]["via"]) == "turn" {
            assert!(e.turn_id.is_some(), "a turn's rewrite carries its turn");
            "rewrite_philosophy"
        } else {
            "reflect"
        };
        assert_eq!(tool, want);
    }
    // The ok result names the version; the dropped id is listed.
    let ok: Vec<_> = results(&ev).into_iter().filter(|r| r.3 == "ok").collect();
    assert_eq!(ok.len(), 3);
    assert_eq!(ok[0].4["version"], 2);
    assert_eq!(ok[0].4["dropped_evidence"], serde_json::json!(["mem_nope"]));
    assert!(
        s(&ok[0].4["message"]).contains("Your philosophy is now version 2"),
        "{}",
        ok[0].4
    );

    // The persona's next turn speaks from the new text.
    let inn = turns(&ev, "innovator");
    let philosophy = |day, round| {
        inn.iter()
            .find(|t| t.0 == day && t.1 == round)
            .map(|t| t.2.clone())
            .unwrap_or_else(|| panic!("no innovator turn on day {day} round {round}"))
    };
    let seed = seed_text(&ev, "innovator");
    assert!(
        philosophy(1, 1).contains(&format!(
            "(version 1), in your own words:\n{}",
            seed.trim_end()
        )),
        "{}",
        philosophy(1, 1)
    );
    assert!(
        philosophy(1, 2).contains(&format!("(version 2), in your own words:\n{T1}\n")),
        "{}",
        philosophy(1, 2)
    );
    assert!(
        philosophy(2, 1).contains(&format!("(version 4), in your own words:\n{T3}\n")),
        "{}",
        philosophy(2, 1)
    );
    let vd = turns(&ev, "video-desk");
    let vd_day2: Vec<_> = vd.iter().filter(|t| t.0 == 2).collect();
    assert!(vd_day2[0].2.contains("(version 1), in your own words:\n"));
    assert!(
        vd_day2[1]
            .2
            .contains(&format!("(version 2), in your own words:\n{V1}\n")),
        "{}",
        vd_day2[1].2
    );

    // Vitality: the day's start against its end, turn rewrites included.
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(close(
        rewrite_delta(&ev, "innovator", 1),
        text_delta(&seed, T3)
    ));
    assert!(close(rewrite_delta(&ev, "video-desk", 1), 0.0));
    assert!(close(
        rewrite_delta(&ev, "video-desk", 2),
        text_delta(&seed_text(&ev, "video-desk"), V1)
    ));
    assert!(close(rewrite_delta(&ev, "innovator", 2), 0.0));

    // Every turn states the tool once, and is sent it.
    for p in ["innovator", "video-desk", "moderator"] {
        for t in turns(&ev, p) {
            assert_eq!(t.2.matches(LINE).count(), 1, "{}", t.2);
            assert!(t.3.iter().any(|n| n == "rewrite_philosophy"), "{:?}", t.3);
        }
    }
    for e in of(&ev, "persona.born") {
        let tools = payload(e)["tools_allowed"].clone();
        assert!(
            tools
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t == "rewrite_philosophy"),
            "{tools}"
        );
    }

    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn one_rewrite_per_round() {
    let h = Harness::new("rewrite_anytime_once");
    rewrite_room(&h).await;
    let ev = events_of(&h);
    let r: Vec<(u32, u32, String, String)> = results(&ev)
        .into_iter()
        .map(|r| (r.0, r.1, r.2, r.3))
        .collect();
    let want: Vec<(u32, u32, String, String)> = [
        (1, 1, "innovator", "failed"),
        (1, 1, "innovator", "failed"),
        (1, 1, "innovator", "failed"),
        (1, 1, "innovator", "ok"),
        (1, 1, "innovator", "clamped"),
        (1, 2, "innovator", "failed"),
        (1, 2, "innovator", "ok"),
        (2, 1, "video-desk", "ok"),
    ]
    .into_iter()
    .map(|(d, r, p, o)| (d, r, p.to_owned(), o.to_owned()))
    .collect();
    assert_eq!(r, want);
    // The clamp is plain, and the clamped text was never written.
    let clamped = &results(&ev)[4].4;
    assert_eq!(
        s(&clamped["message"]),
        "You can rewrite your philosophy once a round and have already done so this round, \
         so it was not rewritten. You can rewrite it again next round."
    );
    // At most one turn rewrite per persona per round.
    let v = versions(&ev);
    let mut turn_rounds: Vec<(u32, Option<u32>, String)> = v
        .iter()
        .filter(|x| x.4 == "turn")
        .map(|x| (x.0, x.1, x.2.clone()))
        .collect();
    let n = turn_rounds.len();
    turn_rounds.dedup();
    assert_eq!(turn_rounds.len(), n);
    assert!(
        !v.iter()
            .any(|x| x.4 == "turn" && x.0 == 1 && x.1 == Some(1) && x.5 == T2)
    );
    h.assert_replay_equal();
}

#[tokio::test]
async fn midday_rewrite_validated_like_night() {
    let h = Harness::new("rewrite_anytime_checks");
    rewrite_room(&h).await;
    let ev = events_of(&h);
    let refused: Vec<String> = results(&ev)
        .into_iter()
        .filter(|r| r.3 == "failed")
        .map(|r| s(&r.4["rewrite_refused"]))
        .collect();
    // The same reasons a night rewrite gives (reflect.rs `check_rewrite`).
    assert_eq!(refused.len(), 4);
    assert!(refused[0].contains("needs evidence") && refused[0].contains("it cites none"));
    assert!(
        refused[1].contains("none of `mem_nope` names a memory or event of the room"),
        "{}",
        refused[1]
    );
    assert!(refused[2].contains("needs text"), "{}", refused[2]);
    assert!(
        refused[3].contains("repeats your current philosophy word for word"),
        "{}",
        refused[3]
    );
    for r in results(&ev).into_iter().filter(|r| r.3 == "failed") {
        assert!(
            s(&r.4["message"]).starts_with("Your philosophy was not rewritten: "),
            "{}",
            r.4
        );
    }
    // Nothing was written for any refusal, and no escape was recorded.
    assert_eq!(versions(&ev).len(), 4);
    assert!(of(&ev, "escape_attempt").is_empty());
    h.assert_replay_equal();
}

#[tokio::test]
async fn reflection_accepts_one_to_eight() {
    let h = Harness::new("rewrite_anytime_reflect");
    rewrite_room(&h).await;
    let ev = events_of(&h);
    assert!(of(&ev, "reflection.failed").is_empty());
    // The Moderator writes 1 on each day, the innovator 8 on day 1.
    for day in [1, 2] {
        assert_eq!(memories_of(&ev, "moderator", day).len(), 1, "day {day}");
    }
    assert_eq!(memories_of(&ev, "innovator", 1).len(), 8);
    let r = reflect_results(&ev, "innovator");
    assert_eq!(r[0].1, "ok");
    assert!(r[0].2.get("dropped_memories").is_none(), "{}", r[0].2);
    assert!(
        s(&r[0].2["message"]).starts_with("8 memories written."),
        "{}",
        r[0].2
    );
    let m = reflect_results(&ev, "moderator");
    assert!(
        s(&m[0].2["message"]).starts_with("1 memory written."),
        "{}",
        m[0].2
    );
    // The prompt and schema say 1 to 8.
    let reflect_req = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r) if r.body["tool_choice"].is_object() => Some(&r.body),
            _ => None,
        })
        .unwrap();
    let system = reflect_req["messages"][0]["content"].as_str().unwrap();
    assert!(
        system.contains("Write 1 to 8 memories of today."),
        "{system}"
    );
    let memories = &reflect_req["tools"][0]["function"]["parameters"]["properties"]["memories"];
    assert_eq!(memories["minItems"], 1);
    assert_eq!(memories["maxItems"], 8);
    h.assert_replay_equal();
}

#[tokio::test]
async fn more_than_eight_keeps_first_eight() {
    let h = Harness::new("rewrite_anytime_nine");
    rewrite_room(&h).await;
    let ev = events_of(&h);
    let written = memories_of(&ev, "video-desk", 1);
    let want: Vec<String> = (1..=8)
        .map(|i| format!("Video desk memory {i} of today."))
        .collect();
    assert_eq!(written, want);
    let r = reflect_results(&ev, "video-desk");
    assert_eq!(r[0].1, "ok", "accepted on the first reply, no retry");
    let dropped: Vec<String> = r[0].2["dropped_memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| s(&m["text"]))
        .collect();
    assert_eq!(
        dropped,
        [
            "Video desk memory 9 of today.",
            "Video desk memory 10 of today."
        ]
    );
    assert!(
        s(&r[0].2["message"]).contains("Only the first 8 were kept; 2 were dropped."),
        "{}",
        r[0].2
    );
    h.assert_replay_equal();
}

// v2.1 final fix I2: a room tool called at night (here `rewrite_philosophy`
// and `pass`, beside a valid reflect) is a plain failure that says how to
// do it at night, never an `unknown_tool` escape; the reflection stands.
#[tokio::test]
async fn room_tool_at_night_is_a_plain_failure() {
    const NIGHT: &str = "room-night-tool";
    let h = Harness::new("night_room_tool");
    let cfg = room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n",
    );
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(
        &cfg,
        Arc::new(h.mock("night_room_tool")),
        kill.clone(),
        None,
    );
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(NIGHT),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = h.store.session_events(&SessionId::new(NIGHT)).unwrap();

    assert!(of(&ev, "escape_attempt").is_empty(), "no escape at night");
    let night = |tool: &str| -> (String, String) {
        let r = of(&ev, "tool.result")
            .into_iter()
            .map(payload)
            .find(|p| p["tool"] == tool)
            .unwrap_or_else(|| panic!("a result for {tool}"));
        (s(&r["outcome"]), s(&r["result"]["message"]))
    };
    let (outcome, message) = night("rewrite_philosophy");
    assert_eq!(outcome, "failed", "{message}");
    assert!(
        message.contains("at night, rewrite through reflect's rewrite_philosophy field"),
        "{message}"
    );
    let (outcome, message) = night("pass");
    assert_eq!(outcome, "failed", "{message}");
    assert!(message.contains("at night"), "{message}");
    // The reflection itself is accepted; the night call rewrote nothing.
    assert!(of(&ev, "reflection.failed").is_empty());
    assert!(versions(&ev).is_empty(), "nothing rewritten");
    h.assert_artifact(&RoomId::new(NIGHT));
    h.assert_replay_equal();
}
