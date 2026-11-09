//! v3 Task 9 (v3 design §4–§6; plan Architecture, R14, R15, R18, R19,
//! Review Focus 2): founded rooms start in a running process.
//!
//! [`founding::open_room`] is the home side of a founding (Task 10 adds the
//! persona tools that trigger it; here a day-start hook on room_1 calls it
//! with a fixed [`FoundOrder`] at its day 2 start): the charges
//! (`wealth.spent {on: founding}`, destroyed), one `persona.departed
//! {reason: founded}` per founder and `room.founded`, in one transaction;
//! then the engine tells `run_rooms`, whose [`RoomFactory`] builds the new
//! room ([`Engine::found_with_gate`]: `room.started {founding}`, the rules
//! with `population` per R18, the founders' arrivals) and spawns it on the
//! same `LocalSet`. A process that stops between `room.founded` and the new
//! room's `room.started` leaves a founded-but-unstarted room, which the next
//! `room run` plans as [`Plan::Found`] and starts exactly once.
//!
//! Ways it can fail: the new room never runs (or runs only after the others
//! end); its log needs a row only the home's log makes (replay apart
//! fails); coins of the founding stay somewhere or are counted twice; a
//! crash after `room.founded` loses the room or starts it twice; a room
//! over `room_cap` is founded anyway, or the refusal charges or moves
//! someone; a factory error leaves the other rooms running.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{EventId, PersonaId, RoomId, SessionId};
use room_core::kinds::{EventKind, SpendOn};
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, EngineError, Resumer, RoomSetup};
use room_engine::founding::{FoundOrder, FoundingHook, open_room};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{Plan, RoomEnd, RoomFactory, Stop, plan_rooms_for, run_rooms};
use room_llm::{BudgetGate, GateCaps, MockTransport};
use serde_json::{Value, json};

mod common;

const BASE_SEED: u64 = 11;
const ON: &str = "[society]\nwealth = true\nincome = 2\nneighbours = true\n";
const FOUNDING_ID: &str = "found_test";

fn cfg(room_cap: u32, seeds: bool) -> OuterConfig {
    let c = room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = {room_cap}\npopulation = 3\nrounds_per_day = 2\n\
             min_day_seconds = 0\ncost_pressure_usd_per_day = 3.0\n\
             [persona]\nmutation_rate = 0.0\nstagnation_days = 9\n{ON}"
        ),
        75.0,
        12.0,
        5.0,
    );
    if seeds { room_e2e::with_seeds(c) } else { c }
}

/// `room` of `founded_runtime.mock.json` plus its `common` entries.
fn mock(room: &str) -> Arc<MockTransport> {
    let path = room_e2e::fixture_path("founded_runtime.mock.json");
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut chat: Vec<Value> = all[room].as_array().cloned().unwrap_or_default();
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

fn router(h: &Harness, cfg: &OuterConfig, room: &str) -> Arc<room_llm::Router> {
    Arc::new(room_e2e::mock_router(
        cfg,
        mock(room),
        h.kill_switch(),
        None,
    ))
}

/// The order room_1's day 2 start executes: cfo and skeptic found a room.
fn order() -> FoundOrder {
    FoundOrder {
        founding_id: FOUNDING_ID.to_owned(),
        name: "The Quiet Ledger".to_owned(),
        pitch: "A room that counts before it speaks.".to_owned(),
        founders: vec![PersonaId::new("cfo"), PersonaId::new("skeptic")],
        charges: [(PersonaId::new("cfo"), 18), (PersonaId::new("skeptic"), 12)]
            .into_iter()
            .collect(),
    }
}

/// Opens [`order`] at room_1's day 2 start. Fix round 1: it calls
/// `open_room` twice (as a resumed day start would) and both calls must
/// agree, with the second writing nothing. With `stop_all`, it then pulls
/// the kill switch (stop-all right after the founding).
fn hook_with(stop_all: Option<Arc<room_tools::KillSwitch>>) -> FoundingHook {
    Arc::new(move |engine: &mut Engine, cause: &EventId| {
        if engine.room_id.as_str() != "room_1" || engine.day != 2 {
            return Ok(());
        }
        let first = open_room(engine, &order(), cause)?;
        let n = log_len(engine);
        let again = open_room(engine, &order(), cause)?;
        assert_eq!(again, first, "open_room is idempotent by founding id");
        assert_eq!(log_len(engine), n, "the second call writes nothing");
        if let Some(kill) = &stop_all {
            kill.pull().unwrap();
        }
        Ok(())
    })
}

fn hook() -> FoundingHook {
    hook_with(None)
}

fn log_len(engine: &Engine) -> usize {
    engine
        .store
        .lock()
        .session_events(&engine.session_id())
        .unwrap()
        .len()
}

fn start(h: &Harness, gate: &BudgetGate, cfg: &OuterConfig) -> Vec<Engine> {
    start_hooked(h, gate, cfg, hook())
}

fn start_hooked(
    h: &Harness,
    gate: &BudgetGate,
    cfg: &OuterConfig,
    hook: FoundingHook,
) -> Vec<Engine> {
    let kill = h.kill_switch();
    // room_1 keeps two after its founders leave, so its refills have
    // parents (R13).
    let rooms: [(&str, u32, &[&str]); 2] = [
        ("room_1", 1, &["moderator", "cfo", "skeptic", "futurist"]),
        ("room_2", 2, &["moderator", "optimist", "contrarian"]),
    ];
    rooms
        .iter()
        .map(|(id, index, seeds)| {
            let mut own = cfg.clone();
            own.knobs.world.population = u32::try_from(seeds.len()).unwrap();
            let mut e = Engine::start_with_gate(
                gate.clone(),
                &own,
                router(h, cfg, id),
                Arc::new(room_e2e::NoSearch),
                kill.clone(),
                RoomSetup {
                    room_id: RoomId::new(*id),
                    rng_seed: room_rng_seed(BASE_SEED, *index),
                    seeds: library(seeds),
                    nudge: None,
                },
            )
            .unwrap();
            if *id == "room_1" {
                e.set_founding_hook(hook.clone());
            }
            e
        })
        .collect()
}

fn factory(h: &Harness, gate: &BudgetGate, cfg: &OuterConfig) -> RoomFactory {
    RoomFactory {
        gate: gate.clone(),
        cfg: cfg.clone(),
        router: router(h, cfg, "room_3"),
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

fn living(h: &Harness, room: &str) -> Vec<String> {
    let mut l: Vec<String> = h
        .store
        .living_personas(&RoomId::new(room))
        .unwrap()
        .into_iter()
        .map(|p| p.persona_id.to_string())
        .collect();
    l.sort();
    l
}

fn replay_all(h: &Harness, rooms: &[&str]) {
    h.assert_replay_equal();
    let logs: Vec<Vec<Event>> = rooms.iter().map(|r| log(h, r)).collect();
    h.assert_rooms_replay_apart(&logs);
    for r in rooms {
        common::coins_conserved(h, &RoomId::new(*r));
    }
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

/// `(kind, payload)` of `room`'s events before its first `day.started`,
/// with fresh memory ids blanked (the copies' ids depend on when the room
/// started; everything else must not).
fn start_rows(h: &Harness, room: &str) -> Vec<(String, Value)> {
    fn blank(v: &mut Value) {
        match v {
            Value::Object(m) => {
                if m.contains_key("memory_id") {
                    m.insert("memory_id".into(), Value::Null);
                }
                m.values_mut().for_each(blank);
            }
            Value::Array(a) => a.iter_mut().for_each(blank),
            _ => {}
        }
    }
    log(h, room)
        .iter()
        .take_while(|e| e.body.name() != "day.started")
        .map(|e| {
            let mut p = payload(e);
            blank(&mut p);
            (e.body.name().to_owned(), p)
        })
        .collect()
}

#[tokio::test]
async fn founded_room_runs_in_process() {
    let h = Harness::new("founded_runtime");
    let c = cfg(3, true);
    let g = gate(&h, &c);
    let ends = run_rooms(
        start(&h, &g, &c),
        Some(4),
        common::hour(&h),
        Some(factory(&h, &g, &c)),
    )
    .await;
    // Spawn order: the starting engines first, then the founded room.
    let order: Vec<&str> = ends.iter().map(|e| e.room_id.as_str()).collect();
    assert_eq!(order, ["room_1", "room_2", "room_3"]);
    completed(&ends);
    assert_eq!(ends[2].stop(), Stop::Completed);
    drop((ends, g));

    let (r1, r3) = (log(&h, "room_1"), log(&h, "room_3"));
    // The home side, at room_1's day 2 start, in one batch.
    let spent: Vec<Value> = of_kind(&r1, "wealth.spent")
        .into_iter()
        .map(payload)
        .filter(|p| p["on"] == "founding")
        .collect();
    assert_eq!(spent.len(), 2, "{spent:?}");
    assert_eq!(
        spent
            .iter()
            .map(|p| p["amount"].as_u64().unwrap())
            .sum::<u64>(),
        30
    );
    let departed = of_kind(&r1, "persona.departed");
    assert_eq!(departed.len(), 2);
    for d in &departed {
        assert_eq!(d.day, Some(2));
        let p = payload(d);
        assert_eq!(p["reason"], "founded");
        assert_eq!(p["to"], "room_3");
    }
    let founded = of_kind(&r1, "room.founded");
    assert_eq!(founded.len(), 1);
    let f = payload(founded[0]);
    assert_eq!(f["room"], "room_3");
    assert_eq!(f["founding_id"], FOUNDING_ID);
    assert_eq!(f["founders"], json!(["cfo", "skeptic"]));
    assert_eq!(f["paid"], json!({"cfo": 18, "skeptic": 12}));
    let home_seed = h
        .store
        .room_row(&RoomId::new("room_1"))
        .unwrap()
        .unwrap()
        .rng_seed;
    let rng = room_engine::rng::draw_seed(home_seed, &["found", FOUNDING_ID]);
    assert_eq!(f["rng_seed"], rng);
    // Every departure is refilled (R13).
    for d in &departed {
        let born = of_kind(&r1, "persona.born")
            .into_iter()
            .filter(|b| b.caused_by.as_ref() == Some(&d.id))
            .count();
        assert_eq!(born, 1);
    }

    // The new room: its own log, its own start.
    let started = of_kind(&r3, "room.started");
    assert_eq!(started.len(), 1);
    let s = payload(started[0]);
    assert_eq!(s["founding"]["from_room"], "room_1");
    assert_eq!(s["founding"]["founding_id"], FOUNDING_ID);
    assert_eq!(s["founding"]["name"], "The Quiet Ledger");
    assert_eq!(s["rng_seed"], rng);
    assert_eq!(
        s["seating"],
        json!([{"persona_id": "cfo", "version": 1}, {"persona_id": "skeptic", "version": 1}])
    );
    let population = s["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["rule"] == "population")
        .unwrap();
    assert_eq!(population["value"], 3, "R18: 2 founders + 1");
    let rule: u32 =
        room_engine::rules::get(&h.store, &RoomId::new("room_3"), "population").unwrap();
    assert_eq!(rule, 3);
    let arrived = of_kind(&r3, "persona.arrived");
    assert_eq!(arrived.len(), 2);
    for (a, d) in arrived.iter().zip(&departed) {
        let (pa, pd) = (payload(a), payload(d));
        assert_eq!(pa["move_id"], pd["move_id"]);
        assert_eq!(pa["coins"], pd["coins"]);
        assert_eq!(pa["reason"], "founded");
        assert_eq!(pa["from_room"], "room_1");
        assert_eq!(a.day, Some(1));
    }
    let l3 = living(&h, "room_3");
    assert!(
        l3.contains(&"cfo".to_owned()) && l3.contains(&"skeptic".to_owned()),
        "{l3:?}"
    );
    let all = h.store.events(None).unwrap();
    let seq_of = |room: &str, kind: &str, day: u32| {
        all.iter()
            .find(|e| {
                e.session_id.as_ref().map(SessionId::as_str) == Some(room)
                    && e.body.name() == kind
                    && e.day == Some(day)
            })
            .map(|e| e.seq)
            .unwrap_or_else(|| panic!("{room} {kind} day {day}"))
    };
    // room_3 ran its own days 1..=4 (the same `max_days`) in this run,
    // started as soon as room_2 had its turn after the founding, its days
    // taking turns with the others' (whole days, round robin).
    let r3_start = all
        .iter()
        .find(|e| {
            e.body.name() == "room.started"
                && e.session_id.as_ref().map(SessionId::as_str) == Some("room_3")
        })
        .unwrap()
        .seq;
    assert!(r3_start > seq_of("room_2", "day.ended", 2));
    assert!(r3_start < seq_of("room_1", "day.started", 3));
    let r3d1 = seq_of("room_3", "day.started", 1);
    assert!(r3d1 > seq_of("room_2", "day.ended", 3));
    assert!(r3d1 < seq_of("room_1", "day.started", 4), "interleaved");
    assert!(seq_of("room_3", "day.started", 2) > seq_of("room_2", "day.ended", 4));
    assert!(seq_of("room_3", "day.ended", 4) > r3d1);
    // R15 / Task 6 follow-up: room_3's first share counts it as living.
    let share = of_kind(&r3, "budget.share")
        .into_iter()
        .map(payload)
        .find(|p| p["day"] == 1)
        .unwrap();
    assert_eq!(share["living_rooms"], 3);
    replay_all(&h, &["room_1", "room_2", "room_3"]);
    h.assert_db_artifact();
}

#[tokio::test]
async fn founded_room_started_on_restart() {
    // The reference: the same founding, started in the running process.
    let reference = Harness::new("founded_runtime_reference");
    let c = cfg(3, true);
    let g = gate(&reference, &c);
    let ends = run_rooms(
        start(&reference, &g, &c),
        Some(2),
        common::hour(&reference),
        Some(factory(&reference, &g, &c)),
    )
    .await;
    completed(&ends);
    drop((ends, g));

    // The process stops right after `room.founded`: no factory.
    let h = Harness::new("founded_runtime_restart");
    let g = gate(&h, &c);
    let ends = run_rooms(start(&h, &g, &c), Some(2), common::hour(&h), None).await;
    assert_eq!(ends.len(), 2);
    completed(&ends);
    drop(ends);
    assert_eq!(of_kind(&log(&h, "room_1"), "room.founded").len(), 1);
    assert!(log(&h, "room_3").is_empty(), "founded, not started");
    // v3 final fix wave (M5): what `room start` / `room resume` print when a
    // founding settled in a run with no factory.
    assert_eq!(
        room_engine::founding::waiting_lines(&h.store).unwrap(),
        ["room room_3 founded by cfo, skeptic from room_1; it starts at the next `room run`"]
    );

    let plan = plan_rooms_for(&h.store, 3, &[], true).unwrap();
    assert_eq!(
        plan,
        [
            Plan::Continue(RoomId::new("room_1")),
            Plan::Continue(RoomId::new("room_2")),
            Plan::Found {
                room: RoomId::new("room_3")
            },
        ]
    );
    // Fix round 1: a named run counts the founded room's slot too.
    let named = plan_rooms_for(&h.store, 3, &[RoomId::new("room_4")], true);
    assert!(
        matches!(
            named,
            Err(EngineError::TooManyRooms {
                cap: 3,
                held: 3,
                new: 1
            })
        ),
        "{named:?}"
    );
    assert_eq!(
        plan_rooms_for(&h.store, 3, &[RoomId::new("room_3")], true).unwrap(),
        [Plan::Found {
            room: RoomId::new("room_3")
        }]
    );
    let f = factory(&h, &g, &c);
    let engine = f.found(&RoomId::new("room_3")).unwrap();
    assert_eq!(engine.day, 1);
    assert_eq!(start_rows(&h, "room_3"), start_rows(&reference, "room_3"));
    // Exactly once: a second start is refused, and the plan continues it.
    let again = f.found(&RoomId::new("room_3"));
    assert!(
        matches!(again, Err(EngineError::RoomExists(ref r)) if r.as_str() == "room_3"),
        "{:?}",
        again.err()
    );
    assert_eq!(
        plan_rooms_for(&h.store, 3, &[], true).unwrap()[2],
        Plan::Continue(RoomId::new("room_3"))
    );
    let ends = run_rooms(vec![engine], Some(1), common::hour(&h), None).await;
    completed(&ends);
    drop((ends, g));
    let r3 = log(&h, "room_3");
    assert_eq!(of_kind(&r3, "room.started").len(), 1);
    assert_eq!(of_kind(&r3, "persona.arrived").len(), 2);
    assert_eq!(of_kind(&r3, "day.started").len(), 1);
    replay_all(&h, &["room_1", "room_2", "room_3"]);
}

#[tokio::test]
async fn cap_refuses_founding() {
    let h = Harness::new("founded_runtime_cap");
    let c = cfg(2, true);
    let g = gate(&h, &c);
    let ends = run_rooms(
        start(&h, &g, &c),
        Some(2),
        common::hour(&h),
        Some(factory(&h, &g, &c)),
    )
    .await;
    assert_eq!(ends.len(), 2);
    completed(&ends);
    drop((ends, g));
    let r1 = log(&h, "room_1");
    let lapsed = of_kind(&r1, "founding.lapsed");
    assert_eq!(lapsed.len(), 1);
    let p = payload(lapsed[0]);
    assert_eq!(p["founding_id"], FOUNDING_ID);
    assert_eq!(p["reason"], "the world already holds 2 living rooms");
    assert_eq!(lapsed[0].day, Some(2));
    assert!(of_kind(&r1, "room.founded").is_empty());
    assert!(of_kind(&r1, "persona.departed").is_empty());
    assert!(
        of_kind(&r1, "wealth.spent")
            .iter()
            .all(|e| !matches!(&e.body, EventKind::WealthSpent(s) if s.on == SpendOn::Founding))
    );
    assert_eq!(
        living(&h, "room_1"),
        ["cfo", "futurist", "moderator", "skeptic"]
    );
    assert!(log(&h, "room_3").is_empty());
    replay_all(&h, &["room_1", "room_2"]);
}

#[tokio::test]
async fn factory_failure_halts() {
    let h = Harness::new("founded_runtime_factory_fails");
    let c = cfg(3, true);
    let g = gate(&h, &c);
    // A factory whose room.toml has no paths.seeds cannot build a room.
    let broken = factory(&h, &g, &cfg(3, false));
    let ends = run_rooms(start(&h, &g, &c), Some(3), common::hour(&h), Some(broken)).await;
    let rooms: Vec<&str> = ends.iter().map(|e| e.room_id.as_str()).collect();
    assert_eq!(rooms, ["room_1", "room_2", "room_3"]);
    assert_eq!(ends[2].stop(), Stop::Failed);
    assert!(ends[2].engine.is_none());
    assert_eq!(ends[0].stop(), Stop::Halted);
    assert_eq!(ends[1].stop(), Stop::Halted);
    drop((ends, g));
    let r3 = log(&h, "room_3");
    let paused: Vec<String> = of_kind(&r3, "room.paused")
        .into_iter()
        .map(|e| payload(e)["reason"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(paused.len(), 1, "{paused:?}");
    assert!(paused[0].starts_with("failed: "), "{}", paused[0]);
    assert!(paused[0].contains("paths.seeds"), "{}", paused[0]);
    for room in ["room_1", "room_2"] {
        let halted = of_kind(&log(&h, room), "room.paused")
            .into_iter()
            .map(|e| payload(e)["reason"].as_str().unwrap().to_owned())
            .filter(|r| r.starts_with("halted: room room_3"))
            .count();
        assert_eq!(halted, 1, "{room} halted once");
        // Neither ran its day 3.
        assert!(
            of_kind(&log(&h, room), "day.ended")
                .iter()
                .all(|e| e.day != Some(3))
        );
    }
    // The founded room stays founded; the next run starts it.
    assert_eq!(
        plan_rooms_for(&h.store, 3, &[], true).unwrap()[2],
        Plan::Found {
            room: RoomId::new("room_3")
        }
    );
    h.assert_replay_equal();
    // v3 final fix wave (M3): the pause sits alone in room_3's log, before
    // any `rooms` row: that log still replays apart from the others.
    assert_eq!(
        log(&h, "room_3")
            .iter()
            .map(|e| e.body.name())
            .collect::<Vec<_>>(),
        ["room.paused"]
    );
    let logs: Vec<Vec<Event>> = ["room_1", "room_2", "room_3"]
        .iter()
        .map(|r| log(&h, r))
        .collect();
    h.assert_rooms_replay_apart(&logs);
    // And the later `Found` start (a working factory) starts it once.
    let g = gate(&h, &c);
    let engine = factory(&h, &g, &c).found(&RoomId::new("room_3")).unwrap();
    assert_eq!(engine.day, 1);
    let ends = run_rooms(vec![engine], Some(1), common::hour(&h), None).await;
    completed(&ends);
    drop((ends, g));
    let r3 = log(&h, "room_3");
    assert_eq!(of_kind(&r3, "room.started").len(), 1);
    assert_eq!(of_kind(&r3, "persona.arrived").len(), 2);
    assert_eq!(of_kind(&r3, "day.ended").len(), 1);
    assert_eq!(
        plan_rooms_for(&h.store, 3, &[], true).unwrap()[2],
        Plan::Continue(RoomId::new("room_3"))
    );
    replay_all(&h, &["room_1", "room_2", "room_3"]);
}

fn resume(h: &Harness, gate: &BudgetGate, cfg: &OuterConfig, rooms: &[&str]) -> Vec<Engine> {
    rooms
        .iter()
        .map(|id| {
            Engine::resume_with_gate(
                gate.clone(),
                cfg,
                router(h, cfg, id),
                Arc::new(room_e2e::NoSearch),
                h.kill_switch(),
                RoomId::new(*id),
                Resumer::Restart,
            )
            .unwrap()
        })
        .collect()
}

// Fix round 1 (Review Focus 2): the new room's start is one transaction.
// A store failure at its first arrival (after `room.started`, the rules and
// the economy are in the batch) writes nothing of it; the restart plans
// `Found` and starts it whole, exactly once, beside the other rooms.
#[tokio::test]
async fn failed_start_writes_nothing_and_restart_finishes_it() {
    let h = Harness::new("founded_runtime_atomic");
    let c = cfg(3, true);
    let g = gate(&h, &c);
    let ends = run_rooms(start(&h, &g, &c), Some(2), common::hour(&h), None).await;
    completed(&ends);
    drop(ends);
    let room3 = RoomId::new("room_3");
    // Inject a store failure on the factory's connection only.
    g.store()
        .lock()
        .conn()
        .execute_batch(
            "CREATE TEMP TRIGGER fail_arrival BEFORE INSERT ON events \
             WHEN NEW.kind = 'persona.arrived' \
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();
    let f = factory(&h, &g, &c);
    let err = f.found(&room3).err().expect("the injected failure");
    assert!(err.to_string().contains("injected failure"), "{err}");
    assert!(
        log(&h, "room_3").is_empty(),
        "nothing of the start was written"
    );
    assert!(h.store.room_row(&room3).unwrap().is_none());
    g.store()
        .lock()
        .conn()
        .execute_batch("DROP TRIGGER temp.fail_arrival;")
        .unwrap();

    // The restart: the plan still says Found; the room starts whole.
    let plan = plan_rooms_for(&h.store, 3, &[], true).unwrap();
    assert_eq!(
        plan[2],
        Plan::Found {
            room: room3.clone()
        }
    );
    let mut engines = resume(&h, &g, &c, &["room_1", "room_2"]);
    engines.push(f.found(&room3).unwrap());
    let ends = run_rooms(engines, Some(1), common::hour(&h), Some(f)).await;
    assert_eq!(ends.len(), 3);
    completed(&ends);
    drop((ends, g));
    let r3 = log(&h, "room_3");
    assert_eq!(of_kind(&r3, "room.started").len(), 1);
    let arrived: Vec<String> = of_kind(&r3, "persona.arrived")
        .into_iter()
        .map(|e| payload(e)["persona_id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(arrived, ["cfo", "skeptic"], "each founder arrived once");
    let population: u32 = room_engine::rules::get(&h.store, &room3, "population").unwrap();
    assert_eq!(population, 3);
    assert!(
        room_engine::rules::get::<Value>(&h.store, &room3, "economy").is_ok(),
        "the economy was seeded"
    );
    for room in ["room_1", "room_2", "room_3"] {
        assert!(
            of_kind(&log(&h, room), "day.ended")
                .iter()
                .any(|e| e.day == Some(if room == "room_3" { 1 } else { 3 })),
            "{room} ran"
        );
    }
    replay_all(&h, &["room_1", "room_2", "room_3"]);
}

// Fix round 1: stop-all pulled right after a founding holds the founded room
// down: the factory is not called, `found_with_gate` refuses, and the next
// permitted run plans `Found`.
#[tokio::test]
async fn stop_all_holds_founded_room() {
    let h = Harness::new("founded_runtime_killed");
    let c = cfg(3, true);
    let g = gate(&h, &c);
    let kill = h.kill_switch();
    let engines = start_hooked(&h, &g, &c, hook_with(Some(kill.clone())));
    let ends = run_rooms(
        engines,
        Some(3),
        common::hour(&h),
        Some(factory(&h, &g, &c)),
    )
    .await;
    let rooms: Vec<&str> = ends.iter().map(|e| e.room_id.as_str()).collect();
    assert_eq!(rooms, ["room_1", "room_2"], "no founded room was built");
    assert!(ends.iter().all(|e| e.stop() == Stop::Killed));
    drop(ends);
    assert_eq!(of_kind(&log(&h, "room_1"), "room.founded").len(), 1);
    assert!(log(&h, "room_3").is_empty());
    let room3 = RoomId::new("room_3");
    let refused = factory(&h, &g, &c).found(&room3);
    assert!(
        matches!(refused, Err(EngineError::Killed)),
        "{:?}",
        refused.err()
    );
    assert!(log(&h, "room_3").is_empty());
    // Released: the next run plans it as Found and starts it.
    std::fs::remove_file(kill.path()).unwrap();
    assert_eq!(
        plan_rooms_for(&h.store, 3, &[], true).unwrap()[2],
        Plan::Found {
            room: room3.clone()
        }
    );
    let e = factory(&h, &g, &c).found(&room3).unwrap();
    assert_eq!(e.day, 1);
    drop((e, g));
    assert_eq!(of_kind(&log(&h, "room_3"), "persona.arrived").len(), 2);
    h.assert_replay_equal();
}
