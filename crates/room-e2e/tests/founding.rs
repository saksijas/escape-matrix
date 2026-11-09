//! v3 Task 10 (v3 design §4; plan R17, R18, R20 prompts): founding by
//! personas. With `[society] neighbours = true`:
//!
//! - `found_room {name, pitch, with, coins}` records `founding.proposed`
//!   (the proposer's pledge); `join_founding {id, coins}` records
//!   `founding.joined`. Pledges, not escrow: nothing is charged until the
//!   founding happens.
//! - at the home's day start (`moves::settle` step 3) a founding whose
//!   named co-founders all joined with pledges covering 30 coins is opened
//!   (`founding::open_room`: charges proposer first, then joiners in join
//!   order, each `min(pledge, 30 - charged)`); one that is not ready by
//!   its day `proposed + 2` lapses (`founding.lapsed`).
//! - the founded room's day 1 gives a room of exactly two residents one
//!   immigrant (R18: its `population` rule is already 3).
//!
//! Ways it can fail: coins charged when the founding lapses; a charge that
//! is not `min(pledge, 30 - charged)`; the room founded without a join; a
//! lapse reason that lies; `found_room` accepted at the cap; a founder
//! named twice or the caller founding two rooms; the immigrant born twice
//! or in a room of three; the founders' coins not carried; a log that
//! needs another room's row (replay apart fails); the room founding with
//! its whole membership not ending empty.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{EventKind, SpendOn, ToolOutcome};
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{RoomEnd, RoomFactory, run_rooms};
use room_llm::{BudgetGate, GateCaps, MockTransport};
use serde_json::{Value, json};

mod common;

const BASE_SEED: u64 = 13;
const ON: &str = "[society]\nwealth = true\nincome = 2\nneighbours = true\n";

fn cfg(room_cap: u32) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = {room_cap}\npopulation = 3\nrounds_per_day = 2\n\
             min_day_seconds = 0\ncost_pressure_usd_per_day = 3.0\n\
             [persona]\nmutation_rate = 0.0\nstagnation_days = 9\n{ON}"
        ),
        75.0,
        12.0,
        5.0,
    ))
}

/// `scenario.room` of `founding.mock.json` plus its `common` entries.
fn mock(scenario: &str, room: &str) -> Arc<MockTransport> {
    let path = room_e2e::fixture_path("founding.mock.json");
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut chat: Vec<Value> = all[scenario][room].as_array().cloned().unwrap_or_default();
    chat.extend(all["common"].as_array().unwrap().iter().cloned());
    let json = json!({ "chat": chat }).to_string();
    Arc::new(
        MockTransport::from_fixture_json(&json)
            .unwrap()
            .requiring_judge(),
    )
}

fn library(ids: &[&str]) -> Vec<room_core::seed::Seed> {
    load_seeds(&room_e2e::seeds_dir())
        .unwrap()
        .into_iter()
        .filter(|s| ids.contains(&s.id.as_str()))
        .collect()
}

fn gate(h: &Harness, cfg: &OuterConfig) -> BudgetGate {
    BudgetGate::new(h.shared_store(), GateCaps::of(cfg))
}

fn router(h: &Harness, cfg: &OuterConfig, scenario: &str, room: &str) -> Arc<room_llm::Router> {
    Arc::new(room_e2e::mock_router(
        cfg,
        mock(scenario, room),
        h.kill_switch(),
        None,
    ))
}

fn start(
    h: &Harness,
    gate: &BudgetGate,
    cfg: &OuterConfig,
    scenario: &str,
    room_1: &[&str],
) -> Vec<Engine> {
    let rooms: [(&str, u32, &[&str]); 2] = [
        ("room_1", 1, room_1),
        ("room_2", 2, &["moderator", "optimist", "contrarian"]),
    ];
    rooms
        .iter()
        .map(|(id, index, seeds)| {
            let mut own = cfg.clone();
            own.knobs.world.population = u32::try_from(seeds.len()).unwrap();
            Engine::start_with_gate(
                gate.clone(),
                &own,
                router(h, cfg, scenario, id),
                Arc::new(room_e2e::NoSearch),
                h.kill_switch(),
                RoomSetup {
                    room_id: RoomId::new(*id),
                    rng_seed: room_rng_seed(BASE_SEED, *index),
                    seeds: library(seeds),
                    nudge: None,
                },
            )
            .unwrap()
        })
        .collect()
}

fn factory(h: &Harness, gate: &BudgetGate, cfg: &OuterConfig, scenario: &str) -> RoomFactory {
    RoomFactory {
        gate: gate.clone(),
        cfg: cfg.clone(),
        router: router(h, cfg, scenario, "room_3"),
        search: Arc::new(room_e2e::NoSearch),
        kill: h.kill_switch(),
    }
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

fn replay_all(h: &Harness, rooms: &[&str]) {
    h.assert_replay_equal();
    let logs: Vec<Vec<Event>> = rooms.iter().map(|r| log(h, r)).collect();
    h.assert_rooms_replay_apart(&logs);
    for r in rooms {
        common::coins_conserved(h, &RoomId::new(*r));
    }
}

const FOUR: &[&str] = &["moderator", "cfo", "skeptic", "futurist"];

#[tokio::test]
async fn two_founders_found_a_room() {
    let h = Harness::new("founding");
    let c = cfg(3);
    let g = gate(&h, &c);
    let ends = run_rooms(
        start(&h, &g, &c, "found", FOUR),
        Some(3),
        common::hour(&h),
        Some(factory(&h, &g, &c, "found")),
    )
    .await;
    completed(&ends);
    drop((ends, g));

    let (r1, r3) = (log(&h, "room_1"), log(&h, "room_3"));
    let proposed = of_kind(&r1, "founding.proposed");
    assert_eq!(proposed.len(), 1);
    let p = payload(proposed[0]);
    assert_eq!(p["founding_id"], "found_0001");
    assert_eq!(p["pledge"], 18);
    assert_eq!(p["with"], json!(["skeptic"]));
    assert_eq!(p["day"], 1);
    let joined = of_kind(&r1, "founding.joined");
    assert_eq!(joined.len(), 1);
    assert_eq!(payload(joined[0])["pledge"], 15);
    assert_eq!(payload(joined[0])["persona"], "skeptic");

    // Pledges, not escrow: nothing is charged before day 2's start.
    let spent: Vec<&Event> = of_kind(&r1, "wealth.spent")
        .into_iter()
        .filter(|e| matches!(&e.body, EventKind::WealthSpent(s) if s.on == SpendOn::Founding))
        .collect();
    assert_eq!(spent.len(), 2);
    let amounts: Vec<(String, u64)> = spent
        .iter()
        .map(|e| {
            let p = payload(e);
            (
                p["by"].as_str().unwrap().to_owned(),
                p["amount"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        amounts,
        [("cfo".to_owned(), 18), ("skeptic".to_owned(), 12)]
    );
    for e in &spent {
        assert_eq!(e.day, Some(2));
    }
    let departed = of_kind(&r1, "persona.departed");
    assert_eq!(departed.len(), 2);
    assert_eq!(of_kind(&r1, "room.founded").len(), 1);
    // Coins carried = balance - charge.
    for (d, charge) in departed.iter().zip([18i64, 12]) {
        let before = h
            .store
            .balances_before(&RoomId::new("room_1"), i64::try_from(spent[0].seq).unwrap())
            .unwrap();
        let who = payload(d)["persona_id"].as_str().unwrap().to_owned();
        assert_eq!(
            i64::from(u32::try_from(payload(d)["coins"].as_u64().unwrap()).unwrap()),
            before[&format!("p:{who}")] - charge
        );
    }

    // room_3: arrivals, then one immigrant before beat 1.
    let started = of_kind(&r3, "room.started");
    assert_eq!(started.len(), 1);
    assert_eq!(of_kind(&r3, "persona.arrived").len(), 2);
    let born = of_kind(&r3, "persona.born");
    assert_eq!(born.len(), 1, "one immigrant");
    let b = payload(born[0]);
    assert_eq!(b["birth_kind"], "immigrant");
    assert_eq!(born[0].caused_by.as_ref(), Some(&started[0].id));
    let first_turn = r3
        .iter()
        .position(|e| matches!(e.body, EventKind::TurnSpoken(_)))
        .unwrap_or(usize::MAX);
    let born_at = r3.iter().position(|e| e.id == born[0].id).unwrap();
    assert!(born_at < first_turn, "born before beat 1");
    assert_eq!(
        room_engine::rules::get::<u32>(&h.store, &RoomId::new("room_3"), "population").unwrap(),
        3
    );
    // Seeded 10 at day 2 start (refill births are seeded the next day).
    let immigrant = b["persona_id"].as_str().unwrap();
    let seeded: Vec<&Event> = of_kind(&r3, "wealth.minted")
        .into_iter()
        .filter(|e| {
            let p = payload(e);
            p["to"]["persona"] == immigrant && p["why"] == "seed"
        })
        .collect();
    assert_eq!(seeded.len(), 1);
    assert_eq!(seeded[0].day, Some(2));
    assert_eq!(payload(seeded[0])["amount"], 10);

    // The invitation was shown to skeptic until it joined (day 1 only).
    let prompts: Vec<String> = r1
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) if e.day == Some(1) => {
                r.body["messages"].as_array()?.get(1)?["content"]
                    .as_str()
                    .map(str::to_owned)
            }
            _ => None,
        })
        .collect();
    let invite = "invites you to found \"The Quiet Ledger\" with";
    assert!(
        prompts.iter().any(|p| p.contains(invite)
            && p.contains("(founding found_0001): A room that counts before it speaks.")),
        "skeptic is shown the invitation"
    );
    // v3 final fix wave (M1): the co-founders it names are the proposer and
    // the other invitees, never the invitee itself.
    let with = "invites you to found \"The Quiet Ledger\" with CFO (founding found_0001)";
    assert!(
        prompts.iter().any(|p| p.contains(with)),
        "the invitation names the proposer as co-founder"
    );
    assert!(
        prompts
            .iter()
            .all(|p| !p.contains("with Skeptic (founding")),
        "the invitee is not its own co-founder"
    );
    replay_all(&h, &["room_1", "room_2", "room_3"]);
    h.assert_db_artifact();
}

#[tokio::test]
async fn founding_lapses_without_join() {
    let h = Harness::new("founding_lapse");
    let c = cfg(3);
    let g = gate(&h, &c);
    let ends = run_rooms(
        start(&h, &g, &c, "lapse", FOUR),
        Some(3),
        common::hour(&h),
        Some(factory(&h, &g, &c, "lapse")),
    )
    .await;
    completed(&ends);
    drop((ends, g));
    let r1 = log(&h, "room_1");
    let lapsed = of_kind(&r1, "founding.lapsed");
    assert_eq!(lapsed.len(), 1);
    assert_eq!(lapsed[0].day, Some(3));
    assert_eq!(payload(lapsed[0])["founding_id"], "found_0001");
    assert!(
        payload(lapsed[0])["reason"]
            .as_str()
            .unwrap()
            .contains("skeptic did not join"),
        "{}",
        payload(lapsed[0])["reason"]
    );
    assert!(of_kind(&r1, "room.founded").is_empty());
    assert!(of_kind(&r1, "persona.departed").is_empty());
    assert!(
        r1.iter()
            .all(|e| !matches!(&e.body, EventKind::WealthSpent(s) if s.on == SpendOn::Founding))
    );
    assert!(log(&h, "room_3").is_empty());
    replay_all(&h, &["room_1", "room_2"]);
}

#[tokio::test]
async fn pledges_short() {
    let h = Harness::new("founding_short");
    let c = cfg(3);
    let g = gate(&h, &c);
    let ends = run_rooms(
        start(&h, &g, &c, "short", FOUR),
        Some(3),
        common::hour(&h),
        Some(factory(&h, &g, &c, "short")),
    )
    .await;
    completed(&ends);
    drop((ends, g));
    let r1 = log(&h, "room_1");
    let lapsed = of_kind(&r1, "founding.lapsed");
    assert_eq!(lapsed.len(), 1);
    assert_eq!(lapsed[0].day, Some(3));
    assert_eq!(payload(lapsed[0])["reason"], "pledges cover 20 of 30 coins");
    assert!(of_kind(&r1, "room.founded").is_empty());
    assert!(
        r1.iter()
            .all(|e| !matches!(&e.body, EventKind::WealthSpent(s) if s.on == SpendOn::Founding))
    );
    replay_all(&h, &["room_1", "room_2"]);
}

#[tokio::test]
async fn founding_refused_at_cap() {
    let h = Harness::new("founding_cap");
    let c = cfg(2);
    let g = gate(&h, &c);
    let ends = run_rooms(
        start(&h, &g, &c, "cap", FOUR),
        Some(2),
        common::hour(&h),
        Some(factory(&h, &g, &c, "cap")),
    )
    .await;
    completed(&ends);
    drop((ends, g));
    let r1 = log(&h, "room_1");
    assert!(of_kind(&r1, "founding.proposed").is_empty());
    let refused = r1.iter().find_map(|e| match &e.body {
        EventKind::ToolResult(r) if r.tool == "found_room" => Some(r.clone()),
        _ => None,
    });
    let r = refused.expect("found_room answered");
    assert_eq!(r.outcome, ToolOutcome::Failed);
    assert!(
        r.result
            .to_string()
            .contains("the world already holds 2 living rooms"),
        "{}",
        r.result
    );
    replay_all(&h, &["room_1", "room_2"]);
}

#[tokio::test]
async fn founding_empties() {
    let h = Harness::new("founding_empties");
    let c = cfg(3);
    let g = gate(&h, &c);
    let ends = run_rooms(
        start(&h, &g, &c, "empties", &["moderator", "cfo"]),
        Some(4),
        common::hour(&h),
        Some(factory(&h, &g, &c, "empties")),
    )
    .await;
    drop(ends);
    drop(g);
    let r1 = log(&h, "room_1");
    let ended = of_kind(&r1, "room.ended");
    assert_eq!(ended.len(), 1);
    assert_eq!(payload(ended[0])["reason"], "empty");
    assert_eq!(payload(ended[0])["days"], 3);
    assert_eq!(of_kind(&r1, "room.founded").len(), 1);
    assert_eq!(of_kind(&log(&h, "room_3"), "persona.born").len(), 1);
    assert!(
        !of_kind(&log(&h, "room_3"), "day.ended").is_empty(),
        "the new room runs"
    );
    // One ended empty, one new: the slots are unchanged.
    assert_eq!(h.store.slot_rooms().unwrap(), 2);
    let _ = PersonaId::new("cfo");
    replay_all(&h, &["room_1", "room_2", "room_3"]);
    h.assert_db_artifact();
}

// v3 final fix wave (I1)
/// A founded room's name and pitch reach other rooms' prompts: a name or a
/// pitch with a control character (a line break, U+2028) is refused at the
/// tool, which records only its result.
#[tokio::test]
async fn found_room_refuses_control_characters() {
    let h = Harness::new("founding_control");
    let c = cfg(3);
    let g = gate(&h, &c);
    let ends = run_rooms(
        start(&h, &g, &c, "control", FOUR),
        Some(1),
        common::hour(&h),
        Some(factory(&h, &g, &c, "control")),
    )
    .await;
    completed(&ends);
    drop((ends, g));
    let r1 = log(&h, "room_1");
    assert!(of_kind(&r1, "founding.proposed").is_empty());
    let results: Vec<String> = r1
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == "found_room" => {
                assert_eq!(r.outcome, ToolOutcome::Failed, "{}", r.result);
                Some(r.result["message"].as_str().unwrap().to_owned())
            }
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 2, "{results:?}");
    assert!(
        results.iter().any(|m| m
            == "The name must be one line with no control characters, so nothing was proposed."),
        "{results:?}"
    );
    assert!(
        results.iter().any(|m| m
            == "The pitch must be one line with no control characters, so nothing was proposed."),
        "{results:?}"
    );
    replay_all(&h, &["room_1", "room_2"]);
}
