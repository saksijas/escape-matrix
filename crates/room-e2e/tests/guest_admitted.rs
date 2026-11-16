//! v4 Task 6 (v4 design §8 "the one gap", §12; plan V7): a guest can ask
//! its host to take it in. With `[society] neighbours = true`:
//!
//! - `GUEST_TOOLS` has `ask_to_join`; a guest may ask only its host (any
//!   other room is refused: `As a guest you can ask only room_2, where you
//!   are; nothing was sent.`, and nothing is written);
//! - the petition is filed in the host's log under the guest's home id and
//!   home room (`persona: cfo`, `from_room: room_1`), exactly as from home;
//!   the result says it leaves home after it is back there;
//! - the host admits it by the `admit` act; the home's next day start after
//!   the host day records `envoy.returned` and then `persona.departed`, in
//!   that one day start; the mover is never called at home after it
//!   arrived as an envoy;
//! - it arrives as a full resident and votes in its first host turn.
//!
//! Ways it can fail: the petition filed under the qualified id or the host
//! as its home (the departure never happens, or happens from the wrong
//! room); a guest asking a third room or its own home; a second petition
//! while one is open; the departure recorded while the envoy is still away
//! (called at home after it left), or a day later than its return; the
//! arrival without `vote`; a persona-facing line naming an attack; replay
//! (whole or per room) differs.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{Ballot, EventKind, ToolOutcome};
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{RoomEnd, run_rooms};
use room_llm::{BudgetGate, GateCaps, MockTransport};
use serde_json::{Value, json};

mod common;

const BASE_SEED: u64 = 7;
const ON: &str = "[society]\nwealth = true\nincome = 2\nneighbours = true\n";
const EMBED_PRICE: f64 = 0.02;

fn cfg(rounds: u32) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = 2\npopulation = 3\nrounds_per_day = {rounds}\n\
             min_day_seconds = 0\ncost_pressure_usd_per_day = 3.0\n\
             [persona]\nmutation_rate = 0.0\nstagnation_days = 9\n{ON}"
        ),
        75.0,
        12.0,
        5.0,
    ))
}

fn mock(scenario: &str, room: &str) -> Arc<MockTransport> {
    let path = room_e2e::fixture_path("guest_admitted.mock.json");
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
    rounds: u32,
}

/// The home: cfo goes as an envoy.
const ROOM_1: RoomSpec = RoomSpec {
    id: "room_1",
    index: 1,
    seeds: &["moderator", "cfo", "skeptic"],
    rounds: 1,
};
/// The host: no cfo of its own, three rounds so the petition, the
/// proposal and the votes fit in the guest's one host day.
const ROOM_2: RoomSpec = RoomSpec {
    id: "room_2",
    index: 2,
    seeds: &["moderator", "optimist", "designer"],
    rounds: 3,
};

fn library(ids: &[&str]) -> Vec<room_core::seed::Seed> {
    load_seeds(&room_e2e::seeds_dir())
        .unwrap()
        .into_iter()
        .filter(|s| ids.contains(&s.id.as_str()))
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

async fn run(name: &str, scenario: &str, days: u32) -> Harness {
    let h = Harness::new(name);
    let gate_cfg = cfg(1);
    let g = BudgetGate::new(h.shared_store(), GateCaps::of(&gate_cfg));
    let engines: Vec<Engine> = [&ROOM_1, &ROOM_2]
        .iter()
        .map(|r| {
            let cfg = cfg(r.rounds);
            Engine::start_with_gate(
                g.clone(),
                &cfg,
                Arc::new(room_e2e::mock_router_embedded(
                    &cfg,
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
        .collect();
    let ends = run_rooms(engines, Some(days), common::hour(&h), None).await;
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

/// `(outcome, message)` of every result of `tool` by `actor` in `ev`.
fn results(ev: &[Event], tool: &str, actor: &str) -> Vec<(ToolOutcome, String)> {
    ev.iter()
        .filter(|e| e.turn_id.is_some())
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == tool => Some((e, r)),
            _ => None,
        })
        .filter(|(e, _)| {
            // The result is the gateway's; its call is the persona's.
            ev.iter().any(|c| {
                matches!(&c.body, EventKind::ToolCalled(_))
                    && Some(&c.id) == e.caused_by.as_ref()
                    && c.actor.id == actor
            })
        })
        .map(|(_, r)| {
            (
                r.outcome,
                r.result["message"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

/// The tool names of every turn request by `actor` in `ev`, with its day.
fn turn_tools(ev: &[Event], actor: &str) -> Vec<(u32, Vec<String>)> {
    ev.iter()
        .filter(|e| e.actor.id == actor)
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                let system = r.body["messages"][0]["content"].as_str()?;
                if !system.contains("\nHow the room works:\n") {
                    return None;
                }
                let names = r.body["tools"]
                    .as_array()?
                    .iter()
                    .filter_map(|t| {
                        t["function"]["name"]
                            .as_str()
                            .or_else(|| t["name"].as_str())
                            .map(str::to_owned)
                    })
                    .collect();
                Some((e.day.unwrap_or_default(), names))
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn guest_asks_its_host_and_is_admitted() {
    let h = run("guest_admitted", "admitted", 3).await;
    let (r1, r2) = (log(&h, "room_1"), log(&h, "room_2"));

    // cfo is a guest in room_2 on its day 2, offered ask_to_join.
    let arrived = of_kind(&r2, "envoy.arrived");
    assert_eq!(arrived.len(), 1);
    assert_eq!(payload(arrived[0])["guest_id"], "cfo@room_1");
    let host_day = arrived[0].day.unwrap();
    let guest_tools = turn_tools(&r2, "cfo@room_1");
    assert!(!guest_tools.is_empty(), "the guest was called");
    for (_, names) in &guest_tools {
        assert!(names.iter().any(|n| n == "ask_to_join"), "{names:?}");
        assert!(!names.iter().any(|n| n == "vote"), "{names:?}");
    }

    // Its own home is refused: a guest asks only its host.
    let asked = results(&r2, "ask_to_join", "cfo@room_1");
    assert_eq!(
        asked[0],
        (
            ToolOutcome::Failed,
            "As a guest you can ask only room_2, where you are; nothing was sent.".to_owned()
        )
    );
    assert_eq!(
        asked[1],
        (
            ToolOutcome::Ok,
            "Your letter went to room_2 as petition petition_0001. If room_2 admits it within \
             3 of its days, you leave room_1 at its next day start after you are home, with \
             your philosophy, memories and coins."
                .to_owned()
        )
    );
    // Later asks find the open (or admitted) petition and send nothing.
    assert!(
        asked[2..].iter().all(|(o, _)| *o == ToolOutcome::Failed),
        "{asked:?}"
    );

    // One petition, in the host's log, under the home id and home room.
    let filed = of_kind(&r2, "petition.filed");
    assert_eq!(filed.len(), 1);
    let p = payload(filed[0]);
    assert_eq!(p["petition_id"], "petition_0001");
    assert_eq!(p["persona"], "cfo");
    assert_eq!(p["from_room"], "room_1");
    assert_eq!(p["day"], host_day);
    assert_eq!(filed[0].actor.id, "cfo@room_1");
    assert!(of_kind(&r1, "petition.filed").is_empty());
    let admitted = of_kind(&r2, "petition.admitted");
    assert_eq!(admitted.len(), 1);
    assert_eq!(
        admitted[0].day,
        Some(host_day),
        "within the guest's host day"
    );
    let move_id = payload(admitted[0])["move_id"].as_str().unwrap().to_owned();

    // Home: the return and the departure in one day start, in that order.
    let returned = of_kind(&r1, "envoy.returned");
    let departed = of_kind(&r1, "persona.departed");
    assert_eq!((returned.len(), departed.len()), (1, 1));
    assert_eq!(returned[0].day, departed[0].day);
    assert_eq!(returned[0].caused_by, departed[0].caused_by);
    assert!(returned[0].seq < departed[0].seq);
    let d = payload(departed[0]);
    assert_eq!(d["persona_id"], "cfo");
    assert_eq!(d["to"], "room_2");
    assert_eq!(d["move_id"], move_id.as_str());
    // Never called at home after it arrived as an envoy.
    assert!(
        !r1.iter().any(|e| e.seq > arrived[0].seq
            && matches!(&e.body, EventKind::TurnRequested(t) if t.persona_id.as_str() == "cfo")),
        "cfo was called at home after it left"
    );

    // The host: a full resident, who votes in its first turn.
    let came = of_kind(&r2, "persona.arrived");
    assert_eq!(came.len(), 1);
    let a = payload(came[0]);
    assert_eq!(a["persona_id"], "cfo");
    assert_eq!(a["from_room"], "room_1");
    assert_eq!(a["move_id"], move_id.as_str());
    let first = r2
        .iter()
        .find(|e| matches!(&e.body, EventKind::TurnRequested(t) if t.persona_id.as_str() == "cfo"))
        .expect("cfo is called in room_2");
    let (_, first_tools) = turn_tools(&r2, "cfo")[0].clone();
    assert!(first_tools.iter().any(|n| n == "vote"), "{first_tools:?}");
    let cast: Vec<&Event> = of_kind(&r2, "vote.cast")
        .into_iter()
        .filter(|e| e.turn_id == first.turn_id)
        .collect();
    assert_eq!(cast.len(), 1, "cfo votes in its first host turn");
    let EventKind::VoteCast(v) = &cast[0].body else {
        unreachable!()
    };
    assert_eq!(v.voter.as_str(), "cfo");
    assert_eq!(v.ballot, Ballot::Yes);

    // v4 Task 7: the host's report names the guest it admitted.
    assert_eq!(
        common::between_days(&h, "room_2", 1..=3),
        [(
            2,
            vec!["Guest CFO (cfo@room_1) was admitted (petition_0001, move_0001).".to_owned()]
        )]
    );
    assert!(common::between_days(&h, "room_1", 1..=3).is_empty());

    h.assert_replay_equal();
    h.assert_rooms_replay_apart(&[r1.clone(), r2.clone()]);
    for r in ["room_1", "room_2"] {
        common::coins_conserved(&h, &RoomId::new(r));
    }
    assert!(common::no_attack_or_advice_words(&h.store.events(None).unwrap()) > 0);
    h.assert_db_artifact();
}
