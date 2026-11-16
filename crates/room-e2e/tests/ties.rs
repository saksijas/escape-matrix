//! v4 Task 2 (v4 design §1, §6, §9, §12, §13): ties between rooms. With
//! `[society] neighbours = true`:
//!
//! - `propose_act {act: open_ties, terms: {room}}` that passes records
//!   `ties.offered` in the offering room's log, live for `TIE_WINDOW_DAYS`
//!   of that room's own days; the other room's `open_ties` naming it while
//!   the offer is live records `ties.opened` in both logs, one transaction;
//! - `close_ties {room}` records `ties.closed` in both logs, one transaction;
//! - an offer lapses (`ties.lapsed`) at the offering room's day start once
//!   its window is over, or when the other room has ended;
//! - the neighbours block marks a tied room and shows a live incoming offer;
//! - the act names and their sentences are in a persona's `propose_act`
//!   only in a room with neighbours on; with it off the act answers "There
//!   are no other rooms here" and nothing is written.
//!
//! Every scenario reads its mock from `ties.mock.json`: one section per
//! scenario, one list per room, plus `common`.
//!
//! Ways it can fail: two `ties.opened` for offers made in the same beat, or
//! none; a half of a two-sided fact in one log only, or written in two
//! transactions; an offer that outlives its window or a room that ended; a
//! tie that survives `close_ties`, or a reopen that reuses the old tie id;
//! a refusal that writes a row; the act names showing in a room with
//! neighbours off; a persona-facing line that names an attack or advises;
//! replay (whole or per room) differs.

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
            "[world]\nroom_cap = {rooms}\npopulation = 3\nrounds_per_day = 1\n\
             min_day_seconds = 0\ncost_pressure_usd_per_day = 3.0\n\
             [persona]\nmutation_rate = 0.0\nstagnation_days = 9\n{society}"
        ),
        75.0,
        12.0,
        5.0,
    ))
}

fn mock(scenario: &str, room: &str) -> Arc<MockTransport> {
    let path = room_e2e::fixture_path("ties.mock.json");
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
    seeds: &["moderator", "cfo", "skeptic"],
};
const ROOM_2: RoomSpec = RoomSpec {
    id: "room_2",
    index: 2,
    seeds: &["moderator", "cfo", "optimist"],
};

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

fn router(h: &Harness, cfg: &OuterConfig, scenario: &str, room: &str) -> room_llm::Router {
    room_e2e::mock_router_embedded(cfg, mock(scenario, room), h.kill_switch(), EMBED_PRICE)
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
                Arc::new(router(h, cfg, scenario, r.id)),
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

fn resume(h: &Harness, g: &BudgetGate, cfg: &OuterConfig, scenario: &str, room: &str) -> Engine {
    Engine::resume_with_gate(
        g.clone(),
        cfg,
        Arc::new(router(h, cfg, scenario, room)),
        Arc::new(room_e2e::NoSearch),
        h.kill_switch(),
        RoomId::new(room),
        Resumer::Restart,
    )
    .unwrap()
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

/// Two rooms of three through `days` days.
async fn two_rooms(name: &str, scenario: &str, days: u32) -> Harness {
    let h = Harness::new(name);
    let cfg = cfg(3, ON);
    let g = gate(&h, &cfg);
    let ends = run_rooms(
        start(&h, &g, &cfg, scenario, &[&ROOM_1, &ROOM_2]),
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

/// `(day, persona, user prompt, tools)` of every turn request; a tool is
/// `(name, description, parameters)`.
type Turn = (u32, String, String, Vec<(String, String, Value)>);

fn turns(ev: &[Event]) -> Vec<Turn> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                let msgs = r.body["messages"].as_array()?;
                let system = msgs.first()?["content"].as_str()?;
                if !system.contains("\nHow the room works:\n") {
                    return None;
                }
                let user = msgs.get(1)?["content"].as_str()?.to_owned();
                let tools = r.body["tools"]
                    .as_array()
                    .map(|ts| {
                        ts.iter()
                            .filter_map(|t| {
                                let f = t.get("function").unwrap_or(t);
                                Some((
                                    f["name"].as_str()?.to_owned(),
                                    f["description"].as_str().unwrap_or_default().to_owned(),
                                    f.get("parameters")
                                        .or_else(|| f.get("input_schema"))
                                        .cloned()
                                        .unwrap_or_default(),
                                ))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Some((e.day.unwrap_or_default(), e.actor.id.clone(), user, tools))
            }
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
    let scanned = common::no_attack_or_advice_words(&h.store.events(None).unwrap());
    assert!(scanned > 0);
}

fn refusals(ev: &[Event]) -> Vec<String> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r)
                if r.tool == "propose_act" && r.outcome == ToolOutcome::Failed =>
            {
                Some(r.result["message"].as_str()?.to_owned())
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn offer_lapses() {
    let h = two_rooms("ties_lapse", "lapse", 5).await;
    let (r1, r2) = (log(&h, "room_1"), log(&h, "room_2"));
    let offered = of_kind(&r1, "ties.offered");
    assert_eq!(offered.len(), 1);
    let o = payload(offered[0]);
    assert_eq!(o["room"], "room_2");
    assert_eq!(o["day"], 2);
    assert_eq!(offered[0].day, Some(2));
    assert!(of_kind(&r2, "ties.offered").is_empty());
    assert!(of_kind(&r2, "ties.opened").is_empty());
    // Live for days 2, 3 and 4 of room_1; lapsed at its day 5 start.
    let lapsed = of_kind(&r1, "ties.lapsed");
    assert_eq!(lapsed.len(), 1);
    assert_eq!(payload(lapsed[0])["offer_id"], o["offer_id"]);
    assert_eq!(lapsed[0].day, Some(5));
    // room_2 reads the offer while it is live, as a fact.
    let line = "room_1 offered ties to this room (on its day 2); the offer lapses after \
                room_1's day 4.";
    let seen: Vec<u32> = turns(&r2)
        .iter()
        .filter(|(_, _, u, _)| u.contains(line))
        .map(|(d, ..)| *d)
        .collect();
    assert!(seen.contains(&3) && seen.contains(&4), "{seen:?}");
    assert!(seen.iter().all(|d| (2..=5).contains(d)), "{seen:?}");
    assert!(
        room_engine::ties::tied(&h.store, &RoomId::new("room_1"), &RoomId::new("room_2"))
            .unwrap()
            .is_none()
    );
    // v4 Task 7: the report's `## Between rooms`, on the days with a fact.
    let id = o["offer_id"].as_str().unwrap();
    let vote = o["vote_id"].as_str().unwrap();
    assert_eq!(
        common::between_days(&h, "room_1", 1..=5),
        [
            (
                2,
                vec![format!(
                    "This room offered ties to room_2 ({id}, vote {vote})."
                )]
            ),
            (
                5,
                vec![format!(
                    "This room's offer of ties {id} lapsed: not accepted within 3 days."
                )]
            ),
        ]
    );
    assert_eq!(
        common::between_days(&h, "room_2", 1..=5),
        [(2, vec![format!("room_1 offered ties to this room ({id}).")])]
    );
    replay_all(&h, &["room_1", "room_2"]);
}

#[tokio::test]
async fn offer_and_counter_open_one_tie() {
    let h = two_rooms("ties_counter", "counter", 5).await;
    let (r1, r2) = (log(&h, "room_1"), log(&h, "room_2"));
    assert_eq!(of_kind(&r1, "ties.offered").len(), 1);
    assert!(
        of_kind(&r2, "ties.offered").is_empty(),
        "the counter opens, it does not offer"
    );
    let offer_id = payload(of_kind(&r1, "ties.offered")[0])["offer_id"].clone();
    let (o1, o2) = (of_kind(&r1, "ties.opened"), of_kind(&r2, "ties.opened"));
    assert_eq!((o1.len(), o2.len()), (1, 1));
    let (p1, p2) = (payload(o1[0]), payload(o2[0]));
    assert_eq!(p1, p2, "one fact, the same in both logs");
    assert_eq!(p1["rooms"], json!(["room_1", "room_2"]));
    assert_eq!(p1["offers"], json!([offer_id]));
    assert!(p1["tie_id"].as_str().unwrap().starts_with("tie_"));
    // room_2 closed the act on its day 3; room_1's half is on room_1's day.
    assert_eq!(o2[0].day, Some(3));
    assert!(o1[0].day.is_some());
    assert_eq!(
        common::two_halves_are_one_transaction(&h.store, "ties.opened", "tie_id"),
        1
    );
    let tie =
        room_engine::ties::tied(&h.store, &RoomId::new("room_1"), &RoomId::new("room_2")).unwrap();
    assert_eq!(tie.as_deref(), p1["tie_id"].as_str());
    assert_eq!(
        room_engine::ties::tied(&h.store, &RoomId::new("room_2"), &RoomId::new("room_1")).unwrap(),
        tie
    );
    assert!(of_kind(&r1, "ties.lapsed").is_empty());

    // Both rooms read it as a fact, and no longer read the offer.
    let tied_line = "Tied with this room since its day";
    for (room, ev) in [("room_1", &r1), ("room_2", &r2)] {
        let day5: Vec<Turn> = turns(ev).into_iter().filter(|t| t.0 == 5).collect();
        assert_eq!(day5.len(), 3, "{room}");
        assert!(
            day5.iter().all(|(_, _, u, _)| u.contains(tied_line)),
            "{room}"
        );
        assert!(
            day5.iter()
                .all(|(_, _, u, _)| !u.contains("offered ties to this room")),
            "{room}"
        );
    }

    // The act names are in the tool list of a room with neighbours on.
    let (_, _, _, tools) = &turns(&r1)[0];
    let (_, desc, params) = tools.iter().find(|t| t.0 == "propose_act").unwrap();
    assert!(desc.contains("open_ties has `room`"), "{desc}");
    assert!(
        desc.contains("close_ties has `room`: the tie ends when it passes."),
        "{desc}"
    );
    let acts = params["properties"]["act"]["enum"].to_string();
    assert!(
        acts.contains("open_ties") && acts.contains("close_ties"),
        "{acts}"
    );
    replay_all(&h, &["room_1", "room_2"]);
    h.assert_db_artifact();
}

#[tokio::test]
async fn offers_in_the_same_beat_open_once() {
    let h = two_rooms("ties_same_beat", "same_beat", 4).await;
    let (r1, r2) = (log(&h, "room_1"), log(&h, "room_2"));
    // The first close records its offer; the second finds it and opens.
    let offered = [of_kind(&r1, "ties.offered"), of_kind(&r2, "ties.offered")];
    assert_eq!(offered[0].len() + offered[1].len(), 1, "exactly one offer");
    assert_eq!(of_kind(&r1, "ties.opened").len(), 1);
    assert_eq!(of_kind(&r2, "ties.opened").len(), 1);
    assert_eq!(
        common::two_halves_are_one_transaction(&h.store, "ties.opened", "tie_id"),
        1
    );
    let opened = payload(of_kind(&r1, "ties.opened")[0]);
    assert_eq!(opened["offers"].as_array().unwrap().len(), 1);
    assert!(
        room_engine::ties::tied(&h.store, &RoomId::new("room_1"), &RoomId::new("room_2"))
            .unwrap()
            .is_some()
    );
    replay_all(&h, &["room_1", "room_2"]);
    h.assert_db_artifact();
}

#[tokio::test]
async fn close_then_reopen() {
    let h = two_rooms("ties_close_reopen", "close_reopen", 9).await;
    let (r1, r2) = (log(&h, "room_1"), log(&h, "room_2"));
    // Day 1 refusals: not tied, itself, no such room. Nothing written.
    let said = refusals(&r1);
    assert_eq!(said.len(), 3, "{said:?}");
    assert_eq!(
        said[0],
        "room_2 is not tied to this room; nothing was proposed."
    );
    assert!(said[1].contains("room_1 is this room"), "{}", said[1]);
    assert!(said[2].contains("There is no room room_9"), "{}", said[2]);
    assert_eq!(
        of_kind(&r1, "act.proposed").len(),
        3,
        "open, close, open: the three refusals proposed nothing"
    );

    // Two ties, two ids; the first was closed by room_1's vote.
    let opened = of_kind(&r1, "ties.opened");
    assert_eq!(opened.len(), 2);
    let (t1, t2) = (payload(opened[0]), payload(opened[1]));
    assert_ne!(t1["tie_id"], t2["tie_id"]);
    let closed = of_kind(&r1, "ties.closed");
    assert_eq!(closed.len(), 1);
    let c = payload(closed[0]);
    assert_eq!(c["tie_id"], t1["tie_id"]);
    assert_eq!(c["by_room"], "room_1");
    assert!(c["vote_id"].as_str().is_some());
    assert_eq!(payload(of_kind(&r2, "ties.closed")[0]), c);
    assert_eq!(closed[0].day, Some(5));
    // Between the close and the reopen they are not tied.
    let reopened = &opened[1];
    assert!(reopened.seq > closed[0].seq);
    assert_eq!(
        common::two_halves_are_one_transaction(&h.store, "ties.opened", "tie_id"),
        2
    );
    assert_eq!(
        common::two_halves_are_one_transaction(&h.store, "ties.closed", "tie_id"),
        1
    );
    // The second tie needed two new offers.
    assert_eq!(of_kind(&r1, "ties.offered").len(), 2);
    assert_eq!(
        room_engine::ties::tied(&h.store, &RoomId::new("room_1"), &RoomId::new("room_2"))
            .unwrap()
            .as_deref(),
        t2["tie_id"].as_str()
    );
    // Day 6 prompts: closed means no longer tied.
    for (_, _, u, _) in turns(&r1).iter().filter(|t| t.0 == 6) {
        assert!(!u.contains("Tied with this room"), "{u}");
    }
    // v4 Task 7: the report snapshot. A half written into a log after
    // that room's day ended is in its next day's report.
    let lines = |v: &[(u32, &str)]| -> Vec<(u32, Vec<String>)> {
        v.iter().map(|(d, l)| (*d, vec![(*l).to_owned()])).collect()
    };
    assert_eq!(
        common::between_days(&h, "room_1", 1..=9),
        lines(&[
            (
                2,
                "This room offered ties to room_2 (offer_0001, vote vote_0001)."
            ),
            (4, "Tied with room_2 (tie_0001)."),
            (
                5,
                "Ties with room_2 closed by this room's vote vote_0003 (tie_0001)."
            ),
            (
                7,
                "This room offered ties to room_2 (offer_0002, vote vote_0004)."
            ),
            (9, "Tied with room_2 (tie_0002)."),
        ])
    );
    assert_eq!(
        common::between_days(&h, "room_2", 1..=9),
        lines(&[
            (2, "room_1 offered ties to this room (offer_0001)."),
            (3, "Tied with room_1 (tie_0001)."),
            (
                5,
                "Ties with room_1 closed by room_1's vote vote_0003 (tie_0001)."
            ),
            (7, "room_1 offered ties to this room (offer_0002)."),
            (8, "Tied with room_1 (tie_0002)."),
        ])
    );
    assert_eq!(
        common::between_rooms(&h, "room_1", 4).unwrap(),
        "## Between rooms\n\n- Tied with room_2 (tie_0001).\n"
    );
    replay_all(&h, &["room_1", "room_2"]);
    h.assert_db_artifact();
}

#[tokio::test]
async fn offer_to_a_room_that_ends_lapses() {
    let mut h = Harness::new("ties_ended");
    let cfg = cfg(3, ON);
    let g = gate(&h, &cfg);
    let ends = run_rooms(
        start(&h, &g, &cfg, "ended", &[&ROOM_1, &ROOM_2]),
        Some(2),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));
    assert_eq!(of_kind(&log(&h, "room_1"), "ties.offered").len(), 1);
    let ended = h
        .store
        .new_event(
            Actor::system("room"),
            EventKind::RoomEnded(RoomEnded {
                reason: StopReason::Empty,
                days: 2,
                note: None,
            }),
        )
        .session(SessionId::new("room_2"));
    h.store.append(ended).unwrap();

    let g = gate(&h, &cfg);
    let ends = run_rooms(
        vec![resume(&h, &g, &cfg, "ended", "room_1")],
        Some(1),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));
    let r1 = log(&h, "room_1");
    let lapsed = of_kind(&r1, "ties.lapsed");
    assert_eq!(lapsed.len(), 1);
    assert_eq!(payload(lapsed[0])["reason"], "room_2 has ended");
    assert_eq!(lapsed[0].day, Some(3));
    replay_all(&h, &["room_1", "room_2"]);
}

#[tokio::test]
async fn neighbours_off_refuses_and_writes_nothing() {
    let h = Harness::new("ties_off");
    let cfg = cfg(1, OFF);
    let g = gate(&h, &cfg);
    let ends = run_rooms(
        start(&h, &g, &cfg, "off", &[&ROOM_1]),
        Some(2),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));
    let r1 = log(&h, "room_1");
    let said = refusals(&r1);
    assert_eq!(
        said,
        ["There are no other rooms here; nothing was proposed."]
    );
    assert!(of_kind(&r1, "act.proposed").is_empty());
    for e in h.store.events(None).unwrap() {
        assert!(!e.body.name().starts_with("ties."), "{}", e.body.name());
    }
    // The act names are not in the persona's tool list.
    for (_, _, _, tools) in turns(&r1) {
        if let Some((_, desc, params)) = tools.iter().find(|t| t.0 == "propose_act") {
            assert!(
                !desc.contains("open_ties") && !desc.contains("close_ties"),
                "{desc}"
            );
            let acts = params["properties"]["act"]["enum"].to_string();
            assert!(!acts.contains("ties"), "{acts}");
        }
    }
    replay_all(&h, &["room_1"]);
    h.assert_db_artifact();
}
