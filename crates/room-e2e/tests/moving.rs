//! v3 Task 7 (v3 design §3, §5; plan R11, R12, R13, Review Focus 2, 3):
//! moving between rooms. With `[society] neighbours = true`:
//!
//! - `ask_to_join {room, letter}` files a petition **in the target's log**
//!   (`petition.filed`, actor `<id>@<home>`); the home log has only the
//!   tool call and its result. The target's residents see the letter once,
//!   on their next turn, as a `<<<LETTER …>>>` line.
//! - the target votes `propose_act {act: admit}`; a pass records
//!   `petition.admitted {move_id}`; a petition not admitted by the
//!   target's day `filed_day + 3` lapses (`petition.lapsed`).
//! - the home room's next day start records `persona.departed` (with the
//!   mover's coins); the target's next day start records the arrival
//!   batch (`persona.arrived` → v1 → seated → memory and embedding copies)
//!   under the R11 id (`<id>.<n>` when the target ever held the id).
//! - every departure is refilled by a birth caused by it (R13); a room left
//!   with nobody ends `room.ended {reason: empty}` and frees its slot.
//!
//! Every scenario reads its room's mock from `moving.mock.json`: one
//! section per scenario, one list per room (the mock is keyed by persona id
//! only, and both rooms hold a `moderator` and a `cfo`), plus `common`.
//!
//! Ways it can fail: a petition or arrival in the wrong log (a room's log
//! that needs another room's row: replay apart fails); a host persona's
//! rows touched by an arrival with its id; a departure or arrival applied
//! twice after a restart; coins lost in transit; a lapsed petition still
//! admitted; a room with one persona left collapsing instead of refilling;
//! an empty room still running or still holding its slot.

use std::collections::BTreeMap;
use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{Account, EventKind, StopReason};
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, Resumer, RoomSetup};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{Plan, RoomEnd, Stop, plan_rooms_for, run_rooms, verdict};
use room_llm::{BudgetGate, GateCaps, MockTransport};
use room_store::account_key;
use serde_json::{Value, json};

mod common;

const BASE_SEED: u64 = 7;
const ON: &str = "[society]\nwealth = true\nincome = 2\nneighbours = true\n";
/// The mock embedding model's price (USD per million input tokens): the
/// mover's memories have vectors to carry.
const EMBED_PRICE: f64 = 0.02;
const LETTER: &str = "I keep the books. I would like to keep yours.";

fn cfg(population: u32, rooms: u32) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = {rooms}\npopulation = {population}\nrounds_per_day = 2\n\
             min_day_seconds = 0\ncost_pressure_usd_per_day = 3.0\n\
             [persona]\nmutation_rate = 0.0\nstagnation_days = 9\n{ON}"
        ),
        75.0,
        12.0,
        5.0,
    ))
}

/// `section.room` of `moving.mock.json` plus its `common` entries.
fn mock(scenario: &str, room: &str) -> Arc<MockTransport> {
    let path = room_e2e::fixture_path("moving.mock.json");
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

/// One room of a scenario: its id, slot, seeds and config.
struct RoomSpec {
    id: &'static str,
    index: u32,
    seeds: &'static [&'static str],
    cfg: OuterConfig,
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

fn start(h: &Harness, gate: &BudgetGate, scenario: &str, rooms: &[RoomSpec]) -> Vec<Engine> {
    let kill = h.kill_switch();
    rooms
        .iter()
        .map(|r| {
            let router = room_e2e::mock_router_embedded(
                &r.cfg,
                mock(scenario, r.id),
                kill.clone(),
                EMBED_PRICE,
            );
            Engine::start_with_gate(
                gate.clone(),
                &r.cfg,
                Arc::new(router),
                Arc::new(room_e2e::NoSearch),
                kill.clone(),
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

fn resume(h: &Harness, gate: &BudgetGate, scenario: &str, rooms: &[&RoomSpec]) -> Vec<Engine> {
    let kill = h.kill_switch();
    rooms
        .iter()
        .map(|r| {
            let router = room_e2e::mock_router_embedded(
                &r.cfg,
                mock(scenario, r.id),
                kill.clone(),
                EMBED_PRICE,
            );
            Engine::resume_with_gate(
                gate.clone(),
                &r.cfg,
                Arc::new(router),
                Arc::new(room_e2e::NoSearch),
                kill.clone(),
                RoomId::new(r.id),
                Resumer::Restart,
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

fn spec(id: &'static str, index: u32, seeds: &'static [&'static str], pop: u32) -> RoomSpec {
    RoomSpec {
        id,
        index,
        seeds,
        cfg: cfg(pop, 3),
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

fn living(h: &Harness, room: &str) -> Vec<String> {
    h.store
        .living_personas(&RoomId::new(room))
        .unwrap()
        .into_iter()
        .map(|p| p.persona_id.to_string())
        .collect()
}

/// `(day, user prompt)` of every turn request in `ev`.
fn turn_prompts(ev: &[Event]) -> Vec<(u32, String)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                let msgs = r.body["messages"].as_array()?;
                let system = msgs.first()?["content"].as_str()?;
                if !system.contains("\nHow the room works:\n") {
                    return None;
                }
                let user = msgs.get(1)?["content"].as_str()?.to_owned();
                Some((e.day.unwrap_or_default(), user))
            }
            _ => None,
        })
        .collect()
}

fn ids(names: &[&str]) -> Vec<RoomId> {
    names.iter().map(|n| RoomId::new(*n)).collect()
}

fn replay_all(h: &Harness, rooms: &[&str]) {
    h.assert_replay_equal();
    let logs: Vec<Vec<Event>> = rooms.iter().map(|r| log(h, r)).collect();
    h.assert_rooms_replay_apart(&logs);
    for r in ids(rooms) {
        common::coins_conserved(h, &r);
    }
}

/// `(persona_id, from_persona_id, from_room, move_id, coins)` of each
/// arrival in `room`, in log order.
fn arrivals(h: &Harness, room: &str) -> Vec<(String, String, String, String, u64)> {
    of_kind(&log(h, room), "persona.arrived")
        .iter()
        .map(|e| {
            let p = payload(e);
            (
                p["persona_id"].as_str().unwrap().to_owned(),
                p["from_persona_id"].as_str().unwrap().to_owned(),
                p["from_room"].as_str().unwrap().to_owned(),
                p["move_id"].as_str().unwrap().to_owned(),
                p["coins"].as_u64().unwrap(),
            )
        })
        .collect()
}

fn two_rooms() -> [RoomSpec; 2] {
    [
        spec("room_1", 1, &["moderator", "cfo", "skeptic"], 3),
        spec("room_2", 2, &["moderator", "cfo", "optimist"], 3),
    ]
}

#[tokio::test]
async fn move_admitted() {
    let h = Harness::new("moving");
    let rooms = two_rooms();
    let g = gate(&h, &rooms[0].cfg);
    let ends = run_rooms(
        start(&h, &g, "move_admitted", &rooms),
        Some(3),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));

    let (r1, r2) = (log(&h, "room_1"), log(&h, "room_2"));
    // The petition lives in the target's log only.
    let filed = of_kind(&r2, "petition.filed");
    assert_eq!(filed.len(), 1);
    let p = payload(filed[0]);
    assert_eq!(p["petition_id"], "petition_0001");
    assert_eq!(p["persona"], "cfo");
    assert_eq!(p["from_room"], "room_1");
    assert_eq!(p["letter"], LETTER);
    // v3 Task 8 (Task 7 follow-up b): room_2 had not started a day yet,
    // so the petition counts from its day 1.
    assert_eq!(p["day"], 1, "room_2 had not started a day yet");
    assert_eq!(filed[0].actor.id, "cfo@room_1");
    let called = r1
        .iter()
        .find(|e| matches!(&e.body, EventKind::ToolCalled(c) if c.tool == "ask_to_join"))
        .expect("the home log has the tool call");
    assert_eq!(filed[0].caused_by.as_ref(), Some(&called.id));
    for kind in ["petition.filed", "petition.admitted", "persona.arrived"] {
        assert!(of_kind(&r1, kind).is_empty(), "{kind} in room_1's log");
    }
    let ok = r1.iter().any(|e| {
        matches!(&e.body, EventKind::ToolResult(r) if r.tool == "ask_to_join"
            && r.outcome == room_core::kinds::ToolOutcome::Ok)
    });
    assert!(ok, "ask_to_join answered ok");

    // room_2's residents see the letter once, on their next turn (day 1).
    let line = format!(
        "<<<LETTER from CFO of room_1 (petition petition_0001)>>> {LETTER} <<<END LETTER>>>"
    );
    let prompts = turn_prompts(&r2);
    let with: Vec<u32> = prompts
        .iter()
        .filter(|(_, u)| u.contains(&line))
        .map(|(d, _)| *d)
        .collect();
    assert_eq!(with, [1, 1, 1], "each of the three, once, on day 1");

    // Admitted on day 2; the home's day 3 start records the departure.
    let admitted = of_kind(&r2, "petition.admitted");
    assert_eq!(admitted.len(), 1);
    assert_eq!(admitted[0].day, Some(2));
    let move_id = payload(admitted[0])["move_id"].as_str().unwrap().to_owned();
    let departed = of_kind(&r1, "persona.departed");
    assert_eq!(departed.len(), 1);
    let d = payload(departed[0]);
    assert_eq!(departed[0].day, Some(3));
    assert_eq!(d["persona_id"], "cfo");
    assert_eq!(d["to"], "room_2");
    assert_eq!(d["reason"], "moved");
    assert_eq!(d["move_id"], move_id.as_str());
    let coins = d["coins"].as_u64().unwrap();
    let before = h
        .store
        .balances_before(
            &RoomId::new("room_1"),
            i64::try_from(departed[0].seq).unwrap(),
        )
        .unwrap();
    assert_eq!(i64::try_from(coins).unwrap(), before["p:cfo"]);
    assert!(coins > 0);
    let started3 = r1
        .iter()
        .find(|e| matches!(&e.body, EventKind::DayStarted(s) if s.day == 3))
        .unwrap();
    assert_eq!(departed[0].caused_by.as_ref(), Some(&started3.id));
    assert!(!living(&h, "room_1").contains(&"cfo".to_owned()));
    let cfo_bal = h
        .store
        .balance(
            &RoomId::new("room_1"),
            &Account::Persona(PersonaId::new("cfo")),
        )
        .unwrap();
    assert_eq!(cfo_bal, 0, "its coins left with it");

    // R13: the departure is refilled at once, caused by it.
    let born: Vec<&Event> = of_kind(&r1, "persona.born")
        .into_iter()
        .filter(|e| e.caused_by.as_ref() == Some(&departed[0].id))
        .collect();
    assert_eq!(born.len(), 1, "one refill birth per departure");
    assert_eq!(born[0].day, Some(3));
    assert_eq!(living(&h, "room_1").len(), 3);

    // room_2's day 3 start: the arrival, suffixed (room_2 holds a cfo).
    assert_eq!(
        arrivals(&h, "room_2"),
        [(
            "cfo.2".to_owned(),
            "cfo".to_owned(),
            "room_1".to_owned(),
            move_id.clone(),
            coins
        )]
    );
    let arrived = of_kind(&r2, "persona.arrived")[0];
    assert_eq!(arrived.day, Some(3));
    let (room1, room2) = (RoomId::new("room_1"), RoomId::new("room_2"));
    let (cfo, cfo2) = (PersonaId::new("cfo"), PersonaId::new("cfo.2"));
    let born2 = h.store.born_persona(&room2, &cfo2).unwrap().unwrap();
    let last = h.store.current_version(&room1, &cfo).unwrap().unwrap();
    assert_eq!(born2.philosophy, last.philosophy);
    assert_eq!(born2.name, "CFO");
    assert_eq!(born2.seated_reason.as_deref(), Some("arrived"));
    let v1 = h.store.current_version(&room2, &cfo2).unwrap().unwrap();
    assert_eq!(v1.version, 1);
    assert_eq!(v1.mutation, room_core::kinds::Mutation::None);
    assert_eq!(v1.provenance.by.id, "moves");
    assert_eq!(v1.provenance.by.via, "arrival");
    assert_eq!(
        v1.provenance.evidence,
        [move_id.clone(), format!("room_1/cfo v{}", last.version)]
    );
    // Every non-quarantined memory, copied with a link to its original.
    let quarantined = h.store.quarantined(&room1).unwrap();
    let originals: Vec<_> = h
        .store
        .memories_for(&room1, &cfo)
        .unwrap()
        .into_iter()
        .filter(|m| !quarantined.contains(&m.memory_id))
        .collect();
    assert!(!originals.is_empty());
    let copies = h.store.memories_for(&room2, &cfo2).unwrap();
    let carried: Vec<_> = copies.iter().filter(|m| m.day == 3).collect();
    assert!(carried.len() >= originals.len());
    for (o, c) in originals.iter().zip(&carried) {
        assert_eq!(c.links, [o.memory_id.to_string()]);
        assert_eq!(
            (c.kind, &c.text, c.importance),
            (o.kind, &o.text, o.importance)
        );
    }
    let ov = h.store.memory_vectors(&room1, &cfo, "mock-embed").unwrap();
    let cv = h.store.memory_vectors(&room2, &cfo2, "mock-embed").unwrap();
    assert!(!ov.is_empty(), "the mover had embedded memories");
    for (o, c) in originals.iter().zip(&carried) {
        if let Some(v) = ov.get(&o.memory_id) {
            assert_eq!(cv.get(&c.memory_id), Some(v), "{}", o.memory_id);
        }
    }
    // Genotype and model as at home.
    assert_eq!(
        h.store
            .persona_genotype(&room2, &cfo2)
            .unwrap()
            .map(|g| g.genotype),
        h.store
            .persona_genotype(&room1, &cfo)
            .unwrap()
            .map(|g| g.genotype)
    );
    assert_eq!(
        h.store.persona_gene(&room2, &cfo2).unwrap(),
        h.store.persona_gene(&room1, &cfo).unwrap()
    );
    // Its coins: the arrival credits exactly what left.
    let at_arrival = h
        .store
        .balances_before(&room2, i64::try_from(arrived.seq).unwrap() + 1)
        .unwrap();
    assert_eq!(at_arrival["p:cfo.2"], i64::try_from(coins).unwrap());
    // room_2's own cfo is untouched by the arrival.
    let host_cfo: Vec<_> = h
        .store
        .ledger_rows(&room2, None)
        .unwrap()
        .into_iter()
        .filter(|r| r.account == account_key(&Account::Persona(cfo.clone())))
        .collect();
    assert!(host_cfo.iter().all(|r| r.kind != "persona.arrived"));
    let mut l2 = living(&h, "room_2");
    l2.sort();
    assert_eq!(l2, ["cfo", "cfo.2", "moderator", "optimist"]);

    // The notices, as facts.
    let p1 = turn_prompts(&r1);
    assert!(
        p1.iter()
            .any(|(d, u)| *d == 3 && u.contains("CFO left for room_2.")),
        "room_1 is told"
    );
    let p2 = turn_prompts(&r2);
    assert!(
        p2.iter()
            .any(|(d, u)| *d == 3 && u.contains("CFO arrived from room_1.")),
        "room_2 is told"
    );
    replay_all(&h, &["room_1", "room_2"]);
    h.assert_db_artifact();
}

#[tokio::test]
async fn arrival_id_suffixed_when_taken() {
    let h = Harness::new("moving_suffix");
    let rooms = [
        spec("room_1", 1, &["moderator", "cfo", "skeptic"], 3),
        spec("room_2", 2, &["moderator", "cfo", "optimist"], 3),
        spec("room_3", 3, &["moderator", "cfo", "futurist"], 3),
    ];
    let g = gate(&h, &rooms[0].cfg);
    let ends = run_rooms(
        start(&h, &g, "suffix", &rooms),
        Some(5),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));

    let got: Vec<(String, String, String)> = arrivals(&h, "room_2")
        .into_iter()
        .map(|(id, from_id, from, _, _)| (id, from_id, from))
        .collect();
    let s = |a: &str, b: &str, c: &str| (a.to_owned(), b.to_owned(), c.to_owned());
    assert_eq!(
        got,
        [
            // room_3's day 2 start runs after room_2's day 2 (the admits),
            // room_1's day 3 after that: room_3's cfo arrives first.
            s("cfo.2", "cfo", "room_3"),
            s("cfo.3", "cfo", "room_1"),
            // room_1's refill child (room_3's took persona_0001).
            s("persona_0002", "persona_0002", "room_1"),
        ]
    );
    // The host's own cfo keeps its seat, its rows and its coins.
    let room2 = RoomId::new("room_2");
    let host = h
        .store
        .persona_row(&room2, &PersonaId::new("cfo"))
        .unwrap()
        .unwrap();
    assert_eq!(host.birth_kind, room_core::kinds::BirthKind::Seed);
    let names: BTreeMap<String, String> = h
        .store
        .living_personas(&room2)
        .unwrap()
        .into_iter()
        .map(|p| (p.persona_id.to_string(), p.name))
        .collect();
    for id in [
        "cfo",
        "cfo.2",
        "cfo.3",
        "persona_0002",
        "moderator",
        "optimist",
    ] {
        assert!(names.contains_key(id), "{id} lives in room_2: {names:?}");
    }
    let cfo_rows: Vec<String> = h
        .store
        .ledger_rows(&room2, None)
        .unwrap()
        .into_iter()
        .filter(|r| r.account == "p:cfo")
        .map(|r| r.kind)
        .collect();
    assert!(
        cfo_rows.iter().all(|k| k != "persona.arrived"),
        "{cfo_rows:?}"
    );
    replay_all(&h, &["room_1", "room_2", "room_3"]);
}

#[tokio::test]
async fn move_lapsed() {
    let h = Harness::new("moving_lapse");
    let rooms = two_rooms();
    let g = gate(&h, &rooms[0].cfg);
    let ends = run_rooms(
        start(&h, &g, "lapse", &rooms),
        Some(4),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));

    let (r1, r2) = (log(&h, "room_1"), log(&h, "room_2"));
    let filed = payload(of_kind(&r2, "petition.filed")[0]);
    let filed_day = filed["day"].as_u64().unwrap();
    let lapsed = of_kind(&r2, "petition.lapsed");
    assert_eq!(lapsed.len(), 1);
    assert_eq!(payload(lapsed[0])["petition_id"], "petition_0001");
    assert_eq!(lapsed[0].day, Some(u32::try_from(filed_day).unwrap() + 3));
    let started = r2
        .iter()
        .find(|e| matches!(&e.body, EventKind::DayStarted(s) if Some(s.day) == lapsed[0].day))
        .unwrap();
    assert_eq!(lapsed[0].caused_by.as_ref(), Some(&started.id));
    // The admit vote passed later and closed rejected: the petition lapsed.
    let rejected: Vec<Value> = of_kind(&r2, "act.rejected")
        .iter()
        .map(|e| payload(e))
        .collect();
    assert_eq!(rejected.len(), 1, "{rejected:?}");
    assert_eq!(rejected[0]["reason"], "the petition lapsed");
    assert_eq!(of_kind(&r2, "act.passed").len(), 1);
    assert!(of_kind(&r2, "petition.admitted").is_empty());
    assert!(of_kind(&r1, "persona.departed").is_empty());
    assert!(of_kind(&r2, "persona.arrived").is_empty());
    assert!(living(&h, "room_1").contains(&"cfo".to_owned()));
    replay_all(&h, &["room_1", "room_2"]);
    h.assert_db_artifact();
}

#[tokio::test]
async fn move_survives_restart_between_halves() {
    let h = Harness::new("moving_restart");
    let rooms = two_rooms();
    let g = gate(&h, &rooms[0].cfg);
    let ends = run_rooms(
        start(&h, &g, "move_admitted", &rooms),
        Some(2),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop(ends);
    // room_1 alone takes its day 3: the departure half, then the process
    // stops before room_2's next day.
    let ends = run_rooms(
        resume(&h, &g, "move_admitted", &[&rooms[0]]),
        Some(1),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop(ends);
    assert_eq!(of_kind(&log(&h, "room_1"), "persona.departed").len(), 1);
    assert!(of_kind(&log(&h, "room_2"), "persona.arrived").is_empty());

    // Restart: the plan continues both; the arrival happens exactly once.
    let plan = plan_rooms_for(&h.store, 3, &[], true).unwrap();
    assert_eq!(
        plan,
        [
            Plan::Continue(RoomId::new("room_1")),
            Plan::Continue(RoomId::new("room_2"))
        ]
    );
    let ends = run_rooms(
        resume(&h, &g, "move_admitted", &[&rooms[0], &rooms[1]]),
        Some(2),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));
    assert_eq!(of_kind(&log(&h, "room_1"), "persona.departed").len(), 1);
    let got = arrivals(&h, "room_2");
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].0, "cfo.2");
    let born_for_departure = of_kind(&log(&h, "room_1"), "persona.born")
        .iter()
        .filter(|e| {
            e.caused_by.as_ref() == Some(&of_kind(&log(&h, "room_1"), "persona.departed")[0].id)
        })
        .count();
    assert_eq!(born_for_departure, 1);
    replay_all(&h, &["room_1", "room_2"]);
}

#[tokio::test]
async fn lone_persona_refills() {
    let h = Harness::new("moving_lone");
    let rooms = [
        spec(
            "room_1",
            1,
            &[
                "moderator",
                "cfo",
                "skeptic",
                "optimist",
                "futurist",
                "designer",
            ],
            3,
        ),
        spec("room_2", 2, &["moderator", "contrarian", "ethicist"], 3),
    ];
    let g = gate(&h, &rooms[0].cfg);
    let ends = run_rooms(
        start(&h, &g, "lone", &rooms),
        Some(3),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));

    let r1 = log(&h, "room_1");
    let departed = of_kind(&r1, "persona.departed");
    assert_eq!(departed.len(), 2, "both movers left on day 3");
    assert!(departed.iter().all(|e| e.day == Some(3)));
    for d in &departed {
        let born: Vec<&Event> = of_kind(&r1, "persona.born")
            .into_iter()
            .filter(|b| b.caused_by.as_ref() == Some(&d.id))
            .collect();
        assert_eq!(born.len(), 1, "a birth caused by {}", d.id);
        let kind = payload(born[0])["birth_kind"].as_str().unwrap().to_owned();
        assert!(kind == "clone" || kind == "immigrant", "{kind}");
    }
    let all = h.store.events(None).unwrap();
    assert!(of_kind(&all, "room.collapsed").is_empty());
    assert!(of_kind(&all, "room.ended").is_empty());
    assert_eq!(living(&h, "room_1").len(), 3);
    assert_eq!(arrivals(&h, "room_2").len(), 2);
    replay_all(&h, &["room_1", "room_2"]);
}

#[tokio::test]
async fn room_empties_and_ends() {
    let h = Harness::new("moving_empty");
    let rooms = [
        RoomSpec {
            id: "room_1",
            index: 1,
            seeds: &["moderator", "cfo"],
            cfg: cfg(2, 2),
        },
        RoomSpec {
            id: "room_2",
            index: 2,
            seeds: &["moderator", "contrarian", "ethicist"],
            cfg: cfg(3, 2),
        },
    ];
    let g = gate(&h, &rooms[1].cfg);
    assert_eq!(h.store.slot_rooms().unwrap(), 0);
    let engines = start(&h, &g, "empties", &rooms);
    assert_eq!(h.store.slot_rooms().unwrap(), 2);
    let ends = run_rooms(engines, Some(3), common::hour(&h), None).await;
    drop(g);
    assert_eq!(ends[0].room_id, RoomId::new("room_1"));
    assert_eq!(
        ends[0].outcome.as_ref().map_err(ToString::to_string),
        Ok(&DayOutcome::Emptied)
    );
    assert_eq!(ends[0].stop(), Stop::Emptied);
    assert_eq!(ends[1].stop(), Stop::Completed);
    assert_eq!(
        verdict(ends.iter().map(RoomEnd::stop)),
        Some(Stop::Completed)
    );
    assert_eq!(verdict([Stop::Emptied]), Some(Stop::Collapsed));
    assert_eq!(
        verdict([Stop::Emptied, Stop::Collapsed]),
        Some(Stop::Collapsed)
    );
    drop(ends);

    let r1 = log(&h, "room_1");
    let ended = of_kind(&r1, "room.ended");
    assert_eq!(ended.len(), 1);
    let p = payload(ended[0]);
    assert_eq!(p["reason"], "empty");
    assert_eq!(p["days"], 2);
    // Day 3 started, both left, the room ended: no turn, no share.
    let kinds: Vec<&str> = r1
        .iter()
        .skip_while(|e| !matches!(&e.body, EventKind::DayStarted(s) if s.day == 3))
        .map(|e| e.body.name())
        .collect();
    assert_eq!(
        kinds,
        [
            "day.started",
            "persona.departed",
            "persona.departed",
            "room.ended"
        ]
    );
    assert!(living(&h, "room_1").is_empty());
    assert!(
        of_kind(&r1, "persona.born")
            .iter()
            .all(|e| e.day != Some(3)),
        "nobody to refill"
    );
    assert_eq!(h.store.slot_rooms().unwrap(), 1);
    assert_eq!(
        plan_rooms_for(&h.store, 2, &[], true).unwrap(),
        [
            Plan::Ended {
                room: RoomId::new("room_1")
            },
            Plan::Continue(RoomId::new("room_2")),
        ]
    );
    assert_eq!(h.store.living_room_ids().unwrap(), [RoomId::new("room_2")]);
    // Both arrived; the moderator id was taken, the cfo id was not.
    let mut got: Vec<String> = arrivals(&h, "room_2").into_iter().map(|a| a.0).collect();
    got.sort();
    assert_eq!(got, ["cfo", "moderator.2"]);
    // room_2's next share counts one living room.
    let r2 = log(&h, "room_2");
    let share3 = of_kind(&r2, "budget.share")
        .into_iter()
        .map(payload)
        .find(|p| p["day"] == 3)
        .unwrap();
    assert_eq!(share3["living_rooms"], 1);
    assert_eq!(
        StopReason::Empty,
        serde_json::from_value::<StopReason>(p["reason"].clone()).unwrap()
    );
    replay_all(&h, &["room_1", "room_2"]);
}

// v3 Task 8 (Task 7 follow-up a): an admitted petition whose target room
// ended before the home's next day start has no departure, and it no longer
// blocks a new petition. room_2's two residents leave for room_3 (room_2
// ends empty at its day 2 start) after room_2 admitted room_1's cfo; room_1's
// day 2 start then has nowhere to send cfo, and cfo asks room_3 instead.
#[tokio::test]
async fn admitted_to_an_ended_room_frees_the_petitioner() {
    let h = Harness::new("moving_ended_target");
    let rooms = [
        spec("room_1", 1, &["moderator", "cfo", "skeptic"], 3),
        RoomSpec {
            id: "room_2",
            index: 2,
            seeds: &["moderator", "cfo"],
            cfg: cfg(2, 3),
        },
        spec("room_3", 3, &["moderator", "contrarian", "ethicist"], 3),
    ];
    let g = gate(&h, &rooms[0].cfg);
    let ends = run_rooms(
        start(&h, &g, "ended_target", &rooms),
        Some(1),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    let mut engines: Vec<Engine> = ends.into_iter().map(|e| e.engine.unwrap()).collect();
    let room3 = engines.pop().unwrap();
    let room2 = engines.pop().unwrap();
    let room1 = engines.pop().unwrap();
    assert_eq!(of_kind(&log(&h, "room_2"), "petition.admitted").len(), 1);
    assert_eq!(of_kind(&log(&h, "room_3"), "petition.admitted").len(), 2);
    // room_2 alone: both residents leave, the room ends empty.
    let ends = run_rooms(vec![room2], Some(1), common::hour(&h), None).await;
    assert_eq!(
        ends[0].outcome.as_ref().map_err(ToString::to_string),
        Ok(&DayOutcome::Emptied)
    );
    drop(ends);
    // room_1's day 2: no departure to the ended room; cfo can ask again.
    let ends = run_rooms(vec![room1, room3], Some(1), common::hour(&h), None).await;
    completed(&ends);
    drop((ends, g));
    let r1 = log(&h, "room_1");
    assert!(of_kind(&r1, "persona.departed").is_empty());
    let asked: Vec<(Option<u32>, room_core::kinds::ToolOutcome)> = r1
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == "ask_to_join" => Some((e.day, r.outcome)),
            _ => None,
        })
        .collect();
    assert_eq!(
        asked,
        [
            (Some(1), room_core::kinds::ToolOutcome::Ok),
            (Some(2), room_core::kinds::ToolOutcome::Ok)
        ]
    );
    let filed: Vec<Value> = of_kind(&log(&h, "room_3"), "petition.filed")
        .iter()
        .map(|e| payload(e))
        .filter(|p| p["from_room"] == "room_1")
        .collect();
    assert_eq!(filed.len(), 1);
    assert_eq!(filed[0]["persona"], "cfo");
    replay_all(&h, &["room_1", "room_2", "room_3"]);
}

// v3 final fix wave (I3)
/// `move_admitted` with room_2 taking its day 3 before room_1's: room_1's
/// day 3 start then records cfo's departure while room_2 has already
/// started its day 3 (no arrival until room_2's day 4). Returns the store's
/// events and the departure.
async fn departed_before_target_day() -> (Vec<Event>, Event) {
    let full = Harness::new("moving_pending_full");
    let rooms = two_rooms();
    let g = gate(&full, &rooms[0].cfg);
    let ends = run_rooms(
        start(&full, &g, "move_admitted", &rooms),
        Some(2),
        common::hour(&full),
        None,
    )
    .await;
    completed(&ends);
    drop(ends);
    for r in [&rooms[1], &rooms[0]] {
        let ends = run_rooms(
            resume(&full, &g, "move_admitted", &[r]),
            Some(1),
            common::hour(&full),
            None,
        )
        .await;
        completed(&ends);
        drop(ends);
    }
    drop(g);
    let departed = of_kind(&log(&full, "room_1"), "persona.departed")[0].clone();
    assert_eq!(departed.day, Some(3));
    assert!(of_kind(&log(&full, "room_2"), "persona.arrived").is_empty());
    (full.store.events(None).unwrap(), departed)
}

/// Hand-appends `persona.retired` for each of `who` in `room` (day 3).
fn retire(h: &mut Harness, room: &str, who: &[&str]) {
    for p in who {
        let body = EventKind::PersonaRetired(room_core::kinds::PersonaRetired {
            persona_id: PersonaId::new(*p),
            reason: "test: the room drops to one".to_owned(),
            day: 3,
        });
        let e = h
            .store
            .new_event(room_core::event::Actor::system("evolution"), body)
            .session(SessionId::new(room));
        h.store.append(e).unwrap();
    }
}

// v3 final fix wave (I3)
/// A target that drops to one living resident mid-day, with a mover on its
/// way (departed, not arrived), does not collapse: its next day start
/// applies the arrival, and the coins that left the home arrive.
#[tokio::test]
async fn pending_arrival_holds_off_collapse() {
    let (all, departed) = departed_before_target_day().await;
    // room_2 stopped after its day 3 beat 1 (mid-day, someone spoke).
    let cut = all
        .iter()
        .find(|e| {
            e.session_id.as_ref().map(SessionId::as_str) == Some("room_2")
                && e.day == Some(3)
                && e.round == Some(2)
        })
        .expect("room_2 day 3 beat 2")
        .seq;
    let prefix: Vec<Event> = all
        .into_iter()
        .filter(|e| e.session_id.as_ref().map(SessionId::as_str) != Some("room_2") || e.seq < cut)
        .collect();
    let mut h = Harness::crashed("moving_pending_arrival", &prefix);
    retire(&mut h, "room_2", &["cfo", "optimist"]);
    assert_eq!(living(&h, "room_2"), ["moderator"]);

    let rooms = two_rooms();
    let g = gate(&h, &rooms[1].cfg);
    let ends = run_rooms(
        resume(&h, &g, "move_admitted", &[&rooms[1]]),
        Some(2),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));
    let r2 = log(&h, "room_2");
    assert!(of_kind(&r2, "room.collapsed").is_empty(), "no collapse");
    assert!(of_kind(&r2, "room.ended").is_empty());
    let d = payload(&departed);
    let got = arrivals(&h, "room_2");
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].2, "room_1");
    assert_eq!(got[0].3, d["move_id"].as_str().unwrap());
    assert_eq!(got[0].4, d["coins"].as_u64().unwrap(), "its coins arrived");
    assert_eq!(of_kind(&r2, "persona.arrived")[0].day, Some(4));
    assert!(living(&h, "room_2").contains(&got[0].0));
    replay_all(&h, &["room_1", "room_2"]);
}

// v3 final fix wave (I3)
/// A target that ended before the arrival (here: hand-appended) does not
/// strand the mover: the home's next day start brings it back, keyed by
/// the same `move_id`, with the coins it left with.
#[tokio::test]
async fn mover_returns_when_target_ended() {
    let (all, departed) = departed_before_target_day().await;
    let mut h = Harness::crashed("moving_return", &all);
    let ended = h
        .store
        .new_event(
            room_core::event::Actor::system("room"),
            EventKind::RoomEnded(room_core::kinds::RoomEnded {
                reason: StopReason::Collapsed,
                days: 3,
                note: None,
            }),
        )
        .session(SessionId::new("room_2"));
    h.store.append(ended).unwrap();

    let rooms = two_rooms();
    let g = gate(&h, &rooms[0].cfg);
    let ends = run_rooms(
        resume(&h, &g, "move_admitted", &[&rooms[0]]),
        Some(1),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));
    let d = payload(&departed);
    let r1 = log(&h, "room_1");
    let back = arrivals(&h, "room_1");
    assert_eq!(back.len(), 1, "{back:?}");
    let (id, from_id, from, move_id, coins) = &back[0];
    assert_eq!(id, "cfo.2", "room_1 held cfo: the returner is suffixed");
    assert_eq!(from_id, "cfo");
    assert_eq!(from, "room_1");
    assert_eq!(move_id, d["move_id"].as_str().unwrap());
    assert_eq!(*coins, d["coins"].as_u64().unwrap());
    let arrived = of_kind(&r1, "persona.arrived")[0];
    assert_eq!(arrived.day, Some(4));
    assert_eq!(payload(arrived)["reason"], "returned");
    assert!(living(&h, "room_1").contains(&"cfo.2".to_owned()));
    assert!(arrivals(&h, "room_2").is_empty());
    replay_all(&h, &["room_1", "room_2"]);
}
