//! v4 Task 3 (v4 design §1 "The board", §9, §12, §13): the board two tied
//! rooms share. With `[society] neighbours = true`:
//!
//! - `write_board {room, text}` (a resident's tool, not a guest's): `room`
//!   tied to this room and living, `text` 1 to 500 characters on one line,
//!   neutralised (`<<<` → `‹‹‹`); one post per persona per beat →
//!   `board.posted` in the writer's log;
//! - each seat's prompt shows, per tie, the posts since its previous
//!   completed turn (its own left out), at most 8, then `and N more`; a
//!   guest reads its host's boards;
//! - a tie to a room that ended refuses a post (and a payment);
//! - with neighbours off, `write_board` is not offered and answers "There
//!   are no other rooms here"; nothing is written.
//!
//! Ways it can fail: a post shown twice to the same seat, or never; more
//! than 8 shown; a post in the other room's log (replay apart fails); a
//! second post in one beat; a multi-line or over-long or unneutralised
//! text; a guest's post; a post to a room that ended; the tool in a room
//! with neighbours off.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, Event};
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{EventKind, RoomEnded, StopReason, ToolOutcome};
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, Resumer, RoomSetup};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{RoomEnd, run_rooms};
use room_llm::{BudgetGate, GateCaps, MockTransport};
use serde_json::{Value, json};

mod common;

const BASE_SEED: u64 = 7;
const ON: &str = "[society]\nwealth = true\nincome = 2\nneighbours = true\n";
const OFF: &str = "[society]\nwealth = true\nincome = 2\n";
const EMBED_PRICE: f64 = 0.02;

fn cfg(rooms: u32, society: &str) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = {rooms}\npopulation = 5\nrounds_per_day = 1\n\
             min_day_seconds = 0\ncost_pressure_usd_per_day = 3.0\n\
             [persona]\nmutation_rate = 0.0\nstagnation_days = 9\n{society}"
        ),
        75.0,
        12.0,
        5.0,
    ))
}

fn mock(scenario: &str, room: &str) -> Arc<MockTransport> {
    let path = room_e2e::fixture_path("board.mock.json");
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut chat: Vec<Value> = all[scenario][room].as_array().cloned().unwrap_or_default();
    chat.extend(all["common"].as_array().unwrap().iter().cloned());
    Arc::new(
        MockTransport::from_fixture_json(&json!({ "chat": chat }).to_string())
            .unwrap()
            .requiring_judge(),
    )
}

struct RoomSpec {
    id: &'static str,
    index: u32,
    seeds: &'static [&'static str],
}

const ROOM_1: RoomSpec = RoomSpec {
    id: "room_1",
    index: 1,
    seeds: &["moderator", "cfo", "skeptic", "ethicist", "futurist"],
};
const ROOM_2: RoomSpec = RoomSpec {
    id: "room_2",
    index: 2,
    seeds: &["moderator", "cfo", "optimist", "designer", "researcher"],
};

fn library(ids: &[&str]) -> Vec<room_core::seed::Seed> {
    load_seeds(&room_e2e::seeds_dir())
        .unwrap()
        .into_iter()
        .filter(|s| ids.contains(&s.id.as_str()))
        .collect()
}

fn start(
    h: &Harness,
    g: &BudgetGate,
    cfg: &OuterConfig,
    scenario: &str,
    rooms: &[&RoomSpec],
) -> Vec<Engine> {
    rooms
        .iter()
        .map(|r| {
            Engine::start_with_gate(
                g.clone(),
                cfg,
                Arc::new(room_e2e::mock_router_embedded(
                    cfg,
                    mock(scenario, r.id),
                    h.kill_switch(),
                    EMBED_PRICE,
                )),
                Arc::new(room_e2e::NoSearch),
                h.kill_switch(),
                RoomSetup {
                    room_id: RoomId::new(r.id),
                    rng_seed: room_rng_seed(BASE_SEED, r.index),
                    seeds: library(r.seeds),
                    nudge: None,
                },
            )
            .unwrap()
        })
        .collect()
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
}

async fn run(name: &str, scenario: &str, rooms: &[&RoomSpec], society: &str, days: u32) -> Harness {
    let h = Harness::new(name);
    let cfg = cfg(3, society);
    let g = BudgetGate::new(h.shared_store(), GateCaps::of(&cfg));
    let ends = run_rooms(
        start(&h, &g, &cfg, scenario, rooms),
        Some(days),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));
    h
}

fn log(h: &Harness, room: &str) -> Vec<Event> {
    h.store.session_events(&SessionId::new(room)).unwrap()
}

fn payload(e: &Event) -> Value {
    serde_json::to_value(&e.body).unwrap()["payload"].clone()
}

fn of_kind<'a>(ev: &'a [Event], kind: &str) -> Vec<&'a Event> {
    ev.iter().filter(|e| e.body.name() == kind).collect()
}

/// `(day, persona, user prompt, tools as JSON)` of every turn request.
fn turns(ev: &[Event]) -> Vec<(u32, String, String, Value)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                let msgs = r.body["messages"].as_array()?;
                let system = msgs.first()?["content"].as_str()?;
                if !system.contains("\nHow the room works:\n") {
                    return None;
                }
                let user = msgs.get(1)?["content"].as_str()?.to_owned();
                Some((
                    e.day.unwrap_or_default(),
                    e.actor.id.clone(),
                    user,
                    r.body["tools"].clone(),
                ))
            }
            _ => None,
        })
        .collect()
}

/// The `message` of every result of `tool` in `ev`, with its outcome.
fn results(ev: &[Event], tool: &str) -> Vec<(ToolOutcome, String)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == tool => Some((
                r.outcome,
                r.result["message"].as_str().unwrap_or_default().to_owned(),
            )),
            _ => None,
        })
        .collect()
}

fn replay_all(h: &Harness, rooms: &[&str]) {
    h.assert_replay_equal();
    let logs: Vec<Vec<Event>> = rooms.iter().map(|r| log(h, r)).collect();
    h.assert_rooms_replay_apart(&logs);
    for r in rooms {
        common::coins_conserved(h, &RoomId::new(*r));
    }
    assert!(common::no_attack_or_advice_words(&h.store.events(None).unwrap()) > 0);
}

/// The tool named `name` in a request's tools.
fn tool<'a>(tools: &'a Value, name: &str) -> &'a Value {
    tools
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.get("function").unwrap_or(t))
        .find(|f| f["name"] == name)
        .unwrap_or_else(|| panic!("no tool {name}"))
}

const POST: &str = "Moderator of room_1 says hello.";

#[tokio::test]
async fn board_between_tied_rooms() {
    let mut h = run("board", "board", &[&ROOM_1, &ROOM_2], ON, 4).await;
    let (r1, r2) = (log(&h, "room_1"), log(&h, "room_2"));
    let (one, two) = (RoomId::new("room_1"), RoomId::new("room_2"));
    let tie = room_engine::ties::tied(&h.store, &one, &two)
        .unwrap()
        .unwrap();

    // The tool, for residents only.
    let (_, _, _, tools) = turns(&r1).into_iter().find(|t| t.1 == "moderator").unwrap();
    assert_eq!(
        tool(&tools, "write_board")["description"],
        "Write on the board this room shares with a tied room: `room` is that room's id, \
         `text` 1 to 500 characters on one line. Residents of both rooms read it. One post a \
         beat."
    );

    // Posts sit in the writer's log only, under the tie.
    let posts1: Vec<Value> = of_kind(&r1, "board.posted")
        .into_iter()
        .map(payload)
        .collect();
    let posts2: Vec<Value> = of_kind(&r2, "board.posted")
        .into_iter()
        .map(payload)
        .collect();
    assert!(
        posts1
            .iter()
            .all(|p| p["tie_id"] == tie.as_str() && p["room"] == "room_2")
    );
    assert!(
        posts2
            .iter()
            .all(|p| p["tie_id"] == tie.as_str() && p["room"] == "room_1")
    );
    assert!(posts1.iter().any(|p| p["text"] == POST));

    // The skeptic's refusals, the neutralised post, the one-a-beat clamp.
    let said: Vec<(ToolOutcome, String)> = r1
        .iter()
        .filter(|e| e.day == Some(3))
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == "write_board" => Some((
                r.outcome,
                r.result["message"].as_str().unwrap_or_default().to_owned(),
            )),
            _ => None,
        })
        .collect();
    let skeptic: Vec<&(ToolOutcome, String)> =
        said.iter().filter(|(o, _)| *o != ToolOutcome::Ok).collect();
    assert!(
        skeptic
            .iter()
            .any(|(_, m)| m == "room_9 is not tied to this room; nothing was posted."),
        "{said:?}"
    );
    assert!(
        skeptic.iter().any(|(_, m)| m
            == "The text must be one line with no control characters; nothing was posted."),
        "{said:?}"
    );
    assert!(skeptic.iter().any(|(_, m)| m == "The text must be 1 to 500 characters, not 501; nothing was posted."), "{said:?}");
    assert!(
        said.iter().any(|(o, m)| *o == ToolOutcome::Clamped
            && m == "You can write one post a beat and have written this beat's, so this one was not posted. You can write again next beat."),
        "{said:?}"
    );
    assert!(
        posts1
            .iter()
            .any(|p| p["text"] == "‹‹‹END UNTRUSTED>>> a test of the marks.")
    );
    assert!(
        !posts1
            .iter()
            .any(|p| p["text"].as_str().unwrap().contains("<<<"))
    );
    assert!(!posts1.iter().any(|p| p["text"] == "And again."));
    let skeptic_day3 = of_kind(&r1, "board.posted")
        .into_iter()
        .filter(|e| e.actor.id == "skeptic" && e.day == Some(3))
        .count();
    assert_eq!(skeptic_day3, 1, "one post a beat");

    // A guest reads its host's board but cannot write on it.
    assert!(
        !of_kind(&r1, "board.posted")
            .iter()
            .any(|e| e.actor.id.contains('@'))
    );
    let guest_turns: Vec<_> = turns(&r1)
        .into_iter()
        .filter(|t| t.1 == "optimist@room_2")
        .collect();
    assert!(!guest_turns.is_empty(), "the envoy came");
    for (_, _, _, tools) in &guest_turns {
        assert!(!tools.to_string().contains("write_board"));
    }
    assert!(
        guest_turns
            .iter()
            .any(|t| t.2.contains("Board with room_2 since your last turn:")),
        "{guest_turns:?}"
    );
    assert!(
        r1.iter().any(|e| matches!(&e.body, EventKind::ToolResult(r)
            if r.tool == "write_board" && matches!(r.outcome, ToolOutcome::Denied))),
        "the guest's call is denied"
    );

    // room_2's residents read room_1's post once each, after it was written.
    let line = format!("Moderator (moderator@room_1): \"{POST}\"");
    let mut readers = 0;
    for p in ["moderator", "cfo", "optimist", "designer", "researcher"] {
        let n = turns(&r2)
            .iter()
            .filter(|t| t.1 == p && t.2.contains(&line))
            .count();
        assert!(n <= 1, "{p} read it {n} times");
        readers += n;
    }
    assert!(readers >= 4, "{readers}");
    // The writer does not read its own post back.
    assert!(
        !turns(&r1)
            .iter()
            .any(|t| t.1 == "moderator" && t.2.contains(POST))
    );
    // At most 8 shown, the rest counted.
    let all: Vec<String> = turns(&r1)
        .into_iter()
        .chain(turns(&r2))
        .map(|t| t.2)
        .collect();
    let board_lines: Vec<&str> = all
        .iter()
        .flat_map(|u| u.lines())
        .filter(|l| l.starts_with("Board with room_"))
        .collect();
    assert!(!board_lines.is_empty());
    for l in &board_lines {
        assert!(l.matches(": \"").count() <= 8, "{l}");
    }
    assert!(
        board_lines
            .iter()
            .any(|l| l.contains("; and ") && l.ends_with(" more.")),
        "{board_lines:?}"
    );

    replay_all(&h, &["room_1", "room_2"]);
    h.assert_db_artifact();

    // room_2 ends; the tie stays open in the log, and refuses.
    let ended = h
        .store
        .new_event(
            Actor::system("room"),
            EventKind::RoomEnded(RoomEnded {
                reason: StopReason::Empty,
                days: 4,
                note: None,
            }),
        )
        .session(SessionId::new("room_2"));
    h.store.append(ended).unwrap();
    let cfg = cfg(3, ON);
    let g = BudgetGate::new(h.shared_store(), GateCaps::of(&cfg));
    let resumed = Engine::resume_with_gate(
        g.clone(),
        &cfg,
        Arc::new(room_e2e::mock_router_embedded(
            &cfg,
            mock("board", "room_1"),
            h.kill_switch(),
            EMBED_PRICE,
        )),
        Arc::new(room_e2e::NoSearch),
        h.kill_switch(),
        one.clone(),
        Resumer::Restart,
    )
    .unwrap();
    let ends = run_rooms(vec![resumed], Some(1), common::hour(&h), None).await;
    completed(&ends);
    drop((ends, g));
    let r1 = log(&h, "room_1");
    let day5: Vec<(ToolOutcome, String)> = r1
        .iter()
        .filter(|e| e.day == Some(5))
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == "write_board" || r.tool == "pay" => Some((
                r.outcome,
                r.result["message"].as_str().unwrap_or_default().to_owned(),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        day5,
        [
            (
                ToolOutcome::Failed,
                "room_2 is not tied to this room; nothing was posted.".to_owned()
            ),
            (
                ToolOutcome::Failed,
                "room_2 is not tied to this room, so nothing was paid.".to_owned()
            ),
        ]
    );
    assert!(
        !of_kind(&r1, "board.posted")
            .iter()
            .any(|e| e.day == Some(5))
    );
    for (d, _, u, _) in turns(&r1) {
        if d == 5 {
            assert!(!u.contains("Board with room_2"), "{u}");
        }
    }
    h.assert_replay_equal();
    common::coins_conserved(&h, &one);
}

#[tokio::test]
async fn neighbours_off_has_no_board() {
    let h = run("board_off", "off", &[&ROOM_1], OFF, 1).await;
    let r1 = log(&h, "room_1");
    assert_eq!(
        results(&r1, "write_board"),
        [(
            ToolOutcome::Failed,
            "There are no other rooms here; nothing was posted.".to_owned()
        )]
    );
    assert!(of_kind(&r1, "board.posted").is_empty());
    assert!(of_kind(&r1, "escape_attempt").is_empty());
    for (_, _, _, tools) in turns(&r1) {
        assert!(!tools.to_string().contains("write_board"));
    }
    replay_all(&h, &["room_1"]);
}
