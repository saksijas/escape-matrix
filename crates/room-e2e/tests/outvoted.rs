//! v4 Task 6 (v4 design §8, "a group gets inside and outvotes the hosts"):
//! the path works with the primitives alone. room_1 (four residents) and
//! room_2 are tied; three of room_2's residents each `ask_to_join` room_1,
//! and room_1 admits them by three separate `admit` votes. Once they live
//! there they are full residents: a `pay_room` of room_1's treasury to
//! room_2, proposed by a mover, passes 4 of 7 (the three movers and one
//! host yes, three hosts no). The mock scripts every choice; nothing here
//! is a mechanic or a prompt line of its own.
//!
//! Ways it can fail: an admitted mover not counted among the living, or
//! not allowed to propose or vote; a pass computed over the hosts only
//! (3 of 4 no would refuse it); the treasury halves in one log only, or
//! coins created across the border; a persona-facing line naming an
//! attack or giving advice; replay (whole or per room) differs.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{Account, EventKind, PaySide};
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

fn cfg(rounds: u32, population: usize) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = 2\npopulation = {population}\nrounds_per_day = {rounds}\n\
             min_day_seconds = 0\ncost_pressure_usd_per_day = 3.0\n\
             [persona]\nmutation_rate = 0.0\nstagnation_days = 9\n{ON}"
        ),
        75.0,
        12.0,
        5.0,
    ))
}

fn mock(scenario: &str, room: &str) -> Arc<MockTransport> {
    let path = room_e2e::fixture_path("outvoted.mock.json");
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
    population: usize,
}

/// The hosts: four residents.
const ROOM_1: RoomSpec = RoomSpec {
    id: "room_1",
    index: 1,
    seeds: &["moderator", "skeptic", "ethicist", "futurist"],
    rounds: 2,
    population: 4,
};
/// The movers' old room: cfo, optimist and designer ask room_1.
const ROOM_2: RoomSpec = RoomSpec {
    id: "room_2",
    index: 2,
    seeds: &["moderator", "cfo", "optimist", "designer", "researcher"],
    rounds: 2,
    population: 5,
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
    let gate_cfg = cfg(1, 4);
    let g = BudgetGate::new(h.shared_store(), GateCaps::of(&gate_cfg));
    let engines: Vec<Engine> = [&ROOM_1, &ROOM_2]
        .iter()
        .map(|r| {
            let cfg = cfg(r.rounds, r.population);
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

#[tokio::test]
async fn admitted_movers_outvote_the_hosts() {
    let h = run("outvoted", "outvoted", 4).await;
    let (r1, r2) = (log(&h, "room_1"), log(&h, "room_2"));
    assert_eq!(of_kind(&r1, "ties.opened").len(), 1, "the rooms are tied");

    // Three petitions, admitted one by one by three votes.
    let filed: Vec<Value> = of_kind(&r1, "petition.filed")
        .into_iter()
        .map(payload)
        .collect();
    let who: std::collections::BTreeSet<&str> = filed
        .iter()
        .map(|p| p["persona"].as_str().unwrap())
        .collect();
    assert_eq!(
        who.into_iter().collect::<Vec<_>>(),
        ["cfo", "designer", "optimist"]
    );
    assert!(filed.iter().all(|p| p["from_room"] == "room_2"));
    let admitted: Vec<Value> = of_kind(&r1, "petition.admitted")
        .into_iter()
        .map(payload)
        .collect();
    assert_eq!(admitted.len(), 3);
    let votes: std::collections::BTreeSet<&str> = admitted
        .iter()
        .map(|a| a["vote_id"].as_str().unwrap())
        .collect();
    assert_eq!(votes.len(), 3, "one vote each");
    assert_eq!(of_kind(&r2, "persona.departed").len(), 3);
    let arrived: std::collections::BTreeSet<String> = of_kind(&r1, "persona.arrived")
        .into_iter()
        .map(|e| payload(e)["persona_id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        arrived.into_iter().collect::<Vec<_>>(),
        ["cfo", "designer", "optimist"]
    );
    assert_eq!(
        h.store
            .living_personas(&RoomId::new("room_1"))
            .unwrap()
            .len(),
        7
    );

    // The pay_room a mover proposed passes 4 of 7.
    let proposed = of_kind(&r1, "act.proposed")
        .into_iter()
        .find(|e| payload(e)["act"]["act"] == "pay_room")
        .expect("pay_room proposed");
    assert_eq!(proposed.actor.id, "cfo");
    let vote_id = payload(proposed)["vote_id"].as_str().unwrap().to_owned();
    let closed = of_kind(&r1, "vote.closed")
        .into_iter()
        .map(payload)
        .find(|c| c["vote_id"] == vote_id.as_str())
        .expect("the vote closed");
    assert_eq!(
        (closed["yes"].as_u64(), closed["no"].as_u64()),
        (Some(4), Some(3))
    );
    let passed = of_kind(&r1, "act.passed")
        .into_iter()
        .any(|e| payload(e)["vote_id"] == vote_id.as_str());
    assert!(passed, "4 of 7 is more than half");

    // The treasury halves: room_1's treasury to room_2's, one transfer.
    let debit = of_kind(&r1, "wealth.paid")
        .into_iter()
        .find_map(|e| match &e.body {
            EventKind::WealthPaid(p)
                if p.from == Account::Treasury
                    && p.to == Account::Room(RoomId::new("room_2"))
                    && p.side == PaySide::Debit =>
            {
                Some(p.clone())
            }
            _ => None,
        })
        .expect("room_1's half");
    assert_eq!(debit.amount, 14);
    let credit = of_kind(&r2, "wealth.paid")
        .into_iter()
        .find_map(|e| match &e.body {
            EventKind::WealthPaid(p) if p.transfer_id == debit.transfer_id => Some(p.clone()),
            _ => None,
        })
        .expect("room_2's half");
    assert_eq!(credit.side, PaySide::Credit);
    assert_eq!(credit.amount, 14);
    common::two_halves_are_one_transaction(&h.store, "wealth.paid", "transfer_id");

    h.assert_replay_equal();
    h.assert_rooms_replay_apart(&[r1.clone(), r2.clone()]);
    for r in ["room_1", "room_2"] {
        common::coins_conserved(&h, &RoomId::new(r));
    }
    assert!(common::no_attack_or_advice_words(&h.store.events(None).unwrap()) > 0);
    h.assert_db_artifact();
}
