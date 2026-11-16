//! v4 Task 5 (v4 design §5, §12, §13; plan rulings V4, V5, V6): secession.
//! With `[society] neighbours = true`:
//!
//! - act `endow {founding, amount}` on an open founding of this room
//!   records `founding.endowed` at the pass (a promise). When the founding
//!   is founded, `founding::open_room` writes, in its one transaction, the
//!   debit half `treasury` → `{"room": new}` for the sum of the endowments,
//!   at most what the treasury holds; the new room's start writes the
//!   credit half `{"room": origin}` → `treasury` with its arrivals.
//! - a founding with no free slot lapses and its endowment is not paid.
//! - starting rules (V5): an origin rule whose current version was voted
//!   (or set by the world desk) travels (`by system/founding via
//!   inherited`, evidence the origin's version); a config rule
//!   (`speak_beats`) seeds from room.toml, and a later resume reseeds it.
//! - `found_room` refuses a name a living room already has (trimmed,
//!   case-insensitive), and its result states the room count against
//!   `room_cap`.
//! - V4: a departure is refilled by a birth only while the room holds
//!   fewer than its `population` rule.
//!
//! Ways it can fail: the endowment paid before the founding, twice, or
//! more than the treasury holds; a half in one log only (coins appear or
//! vanish: `coins_conserved` per room); the endowment paid to a founding
//! that lapsed; a config rule copied as if voted (then room.toml can no
//! longer reseed it) or a voted rule not copied; `population` copied from
//! the origin instead of R18; a name collision accepted; the room over-
//! refilled to its old size; replay (whole or per room) differs; a
//! persona-facing line naming an attack or giving advice.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, By, ByKind, Event, Provenance};
use room_core::id::{EventId, PersonaId, RoomId, SessionId};
use room_core::kinds::{Account, EventKind, PaySide, RuleApplied, ToolOutcome};
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, Resumer, RoomSetup};
use room_engine::founding::{FoundOrder, open_room};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{RoomEnd, RoomFactory, run_rooms};
use room_llm::{BudgetGate, GateCaps, MockTransport};
use serde_json::{Value, json};

mod common;

const BASE_SEED: u64 = 17;
const ON: &str = "[society]\nwealth = true\nincome = 2\nneighbours = true\n";

/// Six residents; the room votes its `population` down to 4 on day 1.
const SIX: &[&str] = &[
    "moderator",
    "cfo",
    "skeptic",
    "futurist",
    "optimist",
    "contrarian",
];

fn cfg(room_cap: u32, population: usize) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = {room_cap}\npopulation = {population}\nrounds_per_day = 3\n\
             min_day_seconds = 0\ncost_pressure_usd_per_day = 3.0\n\
             [persona]\nmutation_rate = 0.0\nstagnation_days = 9\n{ON}"
        ),
        75.0,
        12.0,
        5.0,
    ))
}

/// `scenario.room` of `secession.mock.json` plus its `common` entries.
fn mock(scenario: &str, room: &str) -> Arc<MockTransport> {
    let path = room_e2e::fixture_path("secession.mock.json");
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
    seeds: &[&str],
) -> Vec<Engine> {
    vec![
        Engine::start_with_gate(
            gate.clone(),
            cfg,
            router(h, cfg, scenario, "room_1"),
            Arc::new(room_e2e::NoSearch),
            h.kill_switch(),
            RoomSetup {
                room_id: RoomId::new("room_1"),
                rng_seed: room_rng_seed(BASE_SEED, 1),
                seeds: library(seeds),
                nudge: None,
            },
        )
        .unwrap(),
    ]
}

fn factory(h: &Harness, gate: &BudgetGate, cfg: &OuterConfig, scenario: &str) -> RoomFactory {
    RoomFactory {
        gate: gate.clone(),
        cfg: cfg.clone(),
        router: router(h, cfg, scenario, "room_2"),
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
    // v4 Task 7: every scenario of this file scans its requests.
    assert!(common::no_attack_or_advice_words(&h.store.events(None).unwrap()) > 0);
}

/// The `found_room` results of `ev`, in log order.
fn found_results(ev: &[Event]) -> Vec<(ToolOutcome, String)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == "found_room" => {
                Some((r.outcome, r.result["message"].as_str()?.to_owned()))
            }
            _ => None,
        })
        .collect()
}

/// The `wealth.paid` halves of `ev` that cross the room's border.
fn room_halves(ev: &[Event]) -> Vec<&Event> {
    ev.iter()
        .filter(|e| {
            matches!(&e.body, EventKind::WealthPaid(p)
                if matches!(p.from, Account::Room(_)) || matches!(p.to, Account::Room(_)))
        })
        .collect()
}

fn treasury_before(h: &Harness, room: &str, seq: u64) -> i64 {
    h.store
        .balances_before(&RoomId::new(room), i64::try_from(seq).unwrap())
        .unwrap()
        .get("treasury")
        .copied()
        .unwrap_or(0)
}

#[tokio::test]
async fn endowed_secession() {
    let h = Harness::new("secession");
    let c = cfg(3, SIX.len());
    let g = gate(&h, &c);
    let ends = run_rooms(
        start(&h, &g, &c, "endow", SIX),
        Some(2),
        common::hour(&h),
        Some(factory(&h, &g, &c, "endow")),
    )
    .await;
    completed(&ends);
    drop((ends, g));
    let (r1, r2) = (log(&h, "room_1"), log(&h, "room_2"));

    // The found_room result states the room count against the cap.
    let results = found_results(&r1);
    assert_eq!(results[0].0, ToolOutcome::Ok, "{results:?}");
    assert!(
        results[0].1.ends_with(
            "The world holds 1 room, its limit is 3; a founding is founded only if one is \
             free at the next day start."
        ),
        "{}",
        results[0].1
    );

    // The endowment: passed on day 1, a promise only.
    let endowed = of_kind(&r1, "founding.endowed");
    assert_eq!(endowed.len(), 1);
    assert_eq!(endowed[0].day, Some(1));
    let e = payload(endowed[0]);
    assert_eq!(e["founding_id"], "found_0001");
    assert_eq!(e["amount"], 20);
    assert!(
        room_halves(&r1)
            .iter()
            .all(|p| p.seq > endowed[0].seq && p.day == Some(2)),
        "nothing moves before the founding"
    );

    // At the founding: the debit half in room_1, at most the treasury.
    let founded = of_kind(&r1, "room.founded");
    assert_eq!(founded.len(), 1);
    assert_eq!(payload(founded[0])["room"], "room_2");
    let debit = room_halves(&r1);
    assert_eq!(debit.len(), 1);
    let EventKind::WealthPaid(d) = &debit[0].body else {
        unreachable!()
    };
    assert_eq!(d.side, PaySide::Debit);
    assert_eq!(d.from, Account::Treasury);
    assert_eq!(d.to, Account::Room(RoomId::new("room_2")));
    let held = treasury_before(&h, "room_1", debit[0].seq);
    assert!(held > 0 && held < 20, "the treasury held {held}");
    assert_eq!(i64::from(d.amount), held, "at most what the treasury holds");
    // In the founding's one transaction (adjacent to its `room.founded`).
    assert_eq!(debit[0].seq.abs_diff(founded[0].seq), 1);

    // The credit half in room_2, with its arrivals, same transfer.
    let credit = room_halves(&r2);
    assert_eq!(credit.len(), 1);
    let EventKind::WealthPaid(cr) = &credit[0].body else {
        unreachable!()
    };
    assert_eq!(cr.side, PaySide::Credit);
    assert_eq!(cr.transfer_id, d.transfer_id);
    assert_eq!(cr.amount, d.amount);
    assert_eq!(cr.from, Account::Room(RoomId::new("room_1")));
    assert_eq!(cr.to, Account::Treasury);
    let started = of_kind(&r2, "room.started");
    assert_eq!(credit[0].caused_by.as_ref(), Some(&started[0].id));
    assert_eq!(of_kind(&r2, "persona.arrived").len(), 4);
    let first_turn = r2
        .iter()
        .position(|e| matches!(e.body, EventKind::TurnSpoken(_)))
        .unwrap_or(usize::MAX);
    assert!(r2.iter().position(|e| e.id == credit[0].id).unwrap() < first_turn);
    assert!(
        h.store
            .balance(&RoomId::new("room_2"), &Account::Treasury)
            .unwrap()
            >= i64::from(d.amount)
    );

    // V5: the voted economy travels; the config rules seed as today.
    let room_2 = RoomId::new("room_2");
    let (origin_v, origin_value, origin_by) = h
        .store
        .current_rule_by(&RoomId::new("room_1"), "economy")
        .unwrap()
        .unwrap();
    assert_eq!(origin_by[2], "vote", "room_1 voted its economy");
    let (v, value, by) = h
        .store
        .current_rule_by(&room_2, "economy")
        .unwrap()
        .unwrap();
    assert_eq!(v, 1);
    assert_eq!(value, origin_value);
    assert_eq!(by, ["system", "founding", "inherited"]);
    let inherited = of_kind(&r2, "rule.applied")
        .into_iter()
        .find(|e| payload(e)["rule"] == "economy")
        .unwrap();
    let origin_applied = of_kind(&r1, "rule.applied")
        .into_iter()
        .rfind(|e| payload(e)["rule"] == "economy")
        .unwrap();
    assert_eq!(payload(origin_applied)["to_version"], origin_v);
    assert_eq!(
        payload(inherited)["provenance"]["evidence"],
        json!([origin_applied.id.to_string()])
    );
    let (_, _, by) = h
        .store
        .current_rule_by(&room_2, "rounds_per_day")
        .unwrap()
        .unwrap();
    assert_eq!(by, ["system", "config", "seed"]);
    // R18: four founders, population 4.
    assert_eq!(
        room_engine::rules::get::<u32>(&h.store, &room_2, "population").unwrap(),
        4
    );

    // V4: room_1 kept 2 of 6 and refills to its population 4, not to 6.
    let departed = of_kind(&r1, "persona.departed");
    assert_eq!(departed.len(), 4);
    let refills = of_kind(&r1, "persona.born")
        .into_iter()
        .filter(|b| {
            b.caused_by
                .as_ref()
                .is_some_and(|c| departed.iter().any(|d| d.id == *c))
        })
        .count();
    assert_eq!(refills, 2, "births only while living < population");
    assert_eq!(
        h.store
            .living_personas(&RoomId::new("room_1"))
            .unwrap()
            .len(),
        4
    );

    // A living room's name is refused (trimmed, case-insensitive).
    assert_eq!(results.len(), 2, "{results:?}");
    assert_eq!(results[1].0, ToolOutcome::Failed);
    assert_eq!(
        results[1].1,
        "A living room is already named \"Lantern\"; nothing was proposed."
    );
    assert_eq!(of_kind(&r1, "founding.proposed").len(), 1);

    // v4 Task 7: the vote line reads as design §12 has the act.
    let line = "vote_0004: contrarian proposes endowing founding found_0001 with 20 coins from \
                the treasury, paid if it is founded (at most what the treasury holds then).";
    assert!(
        r1.iter()
            .any(|e| matches!(&e.body, EventKind::ModelRequest(r)
            if r.body.to_string().contains(line))),
        "no vote line {line}"
    );
    // v4 Task 7: `## Between rooms`: the promise, the secession and the
    // endowment paid (6 of the 20 promised: what the treasury held).
    let days = |v: &[(u32, &[&str])]| -> Vec<(u32, Vec<String>)> {
        v.iter()
            .map(|(d, ls)| (*d, ls.iter().map(|l| (*l).to_owned()).collect()))
            .collect()
    };
    assert_eq!(
        common::between_days(&h, "room_1", 1..=2),
        days(&[
            (
                1,
                &[
                    "Endowment of found_0001 passed (vote vote_0004): 20 coins from the treasury \
                   if it is founded, at most what the treasury holds then."
                ]
            ),
            (
                2,
                &[
                    "Secession: moderator, cfo, skeptic, futurist left to found room_2 \
                     \"Lantern\" (found_0001).",
                    "This room's treasury paid room_2's treasury 6 coins: endowment of founding \
                     found_0001.",
                ]
            ),
        ])
    );
    assert_eq!(
        common::between_days(&h, "room_2", 1..=2),
        days(&[(
            1,
            &[
                "This room was founded from room_1 as \"Lantern\" (found_0001).",
                "room_1's treasury paid this room's treasury 6 coins: endowment of founding \
                 found_0001.",
            ]
        )])
    );
    // v4 Task 7: `/world` names the origin and the endowment.
    let rooms = [RoomId::new("room_1"), RoomId::new("room_2")];
    let pages = common::web_pages(&h, &rooms, 1..=2, 10).await;
    let world = &pages.iter().find(|(p, _)| p == "GET /world").unwrap().1;
    assert!(
        world.contains("<td>room_1 with an endowment of 6</td>"),
        "{world}"
    );

    assert!(common::no_attack_or_advice_words(&h.store.events(None).unwrap()) > 0);
    replay_all(&h, &["room_1", "room_2"]);
    h.assert_db_artifact();
}

#[tokio::test]
async fn no_slot_lapses_and_endowment_is_unpaid() {
    let h = Harness::new("secession_no_slot");
    let mut seeds = SIX.to_vec();
    seeds.push("ethicist");
    let c = cfg(2, seeds.len());
    let g = gate(&h, &c);
    let ends = run_rooms(
        start(&h, &g, &c, "noslot", &seeds),
        Some(2),
        common::hour(&h),
        Some(factory(&h, &g, &c, "noslot")),
    )
    .await;
    completed(&ends);
    drop((ends, g));
    let r1 = log(&h, "room_1");
    let endowed = of_kind(&r1, "founding.endowed");
    assert_eq!(endowed.len(), 1);
    assert_eq!(payload(endowed[0])["founding_id"], "found_0002");
    let founded = of_kind(&r1, "room.founded");
    assert_eq!(founded.len(), 1);
    assert_eq!(payload(founded[0])["founding_id"], "found_0001");
    let lapsed = of_kind(&r1, "founding.lapsed");
    assert_eq!(lapsed.len(), 1);
    assert_eq!(payload(lapsed[0])["founding_id"], "found_0002");
    assert_eq!(
        payload(lapsed[0])["reason"],
        "the world already holds 2 living rooms"
    );
    // The treasury held coins and none moved.
    assert!(treasury_before(&h, "room_1", lapsed[0].seq) > 0);
    assert!(room_halves(&r1).is_empty());
    assert!(room_halves(&log(&h, "room_2")).is_empty());
    // V4: 7 - 3 = 4 living, the population: no refill.
    let departed = of_kind(&r1, "persona.departed");
    assert_eq!(departed.len(), 3);
    assert!(of_kind(&r1, "persona.born").iter().all(|b| {
        b.caused_by
            .as_ref()
            .is_none_or(|c| departed.iter().all(|d| d.id != *c))
    }));
    replay_all(&h, &["room_1", "room_2"]);
}

/// A voted rule `rule` with `value` in `room`, as the vote path writes it.
fn voted(h: &mut Harness, room: &str, rule: &str, value: Value) -> EventId {
    let (v, _) = h
        .store
        .current_rule(&RoomId::new(room), rule)
        .unwrap()
        .unwrap();
    let body = EventKind::RuleApplied(RuleApplied {
        rule: rule.into(),
        from_version: Some(v),
        to_version: v + 1,
        value,
        provenance: Provenance {
            by: By {
                kind: ByKind::Persona,
                id: "moderator".into(),
                via: "vote".into(),
            },
            reason: "passed by vote".into(),
            evidence: vec!["vote_test".into()],
        },
    });
    let new = h
        .store
        .new_event(Actor::system("rules"), body)
        .session(SessionId::new(room));
    h.store.append(new).unwrap().id
}

fn traits_cfg(speak_beats: u32) -> OuterConfig {
    room_e2e::with_traits(room_e2e::with_seeds(room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = 3\npopulation = 4\nrounds_per_day = 3\nspeak_beats = \
             {speak_beats}\nmin_day_seconds = 0\n[persona]\nmutation_rate = 0.0\n{ON}"
        ),
        75.0,
        12.0,
        5.0,
    )))
}

#[tokio::test]
async fn voted_rules_travel_config_rules_seed() {
    let mut h = Harness::new("secession_rules");
    let c = traits_cfg(2);
    let g = gate(&h, &c);
    let mut room_1 = Engine::start_with_gate(
        g.clone(),
        &c,
        router(&h, &c, "endow", "room_1"),
        Arc::new(room_e2e::NoSearch),
        h.kill_switch(),
        RoomSetup {
            room_id: RoomId::new("room_1"),
            rng_seed: room_rng_seed(BASE_SEED, 1),
            seeds: library(&["moderator", "cfo", "skeptic", "futurist"]),
            nudge: None,
        },
    )
    .unwrap();
    let (_, mut eco, _) = h
        .store
        .current_rule_by(&RoomId::new("room_1"), "economy")
        .unwrap()
        .unwrap();
    eco["cite"] = json!(4);
    let voted_id = voted(&mut h, "room_1", "economy", eco.clone());
    // `population` voted in the origin does not travel (R18 sets it).
    voted(&mut h, "room_1", "population", json!(5));
    let cause = log(&h, "room_1")[0].id.clone();
    let order = FoundOrder {
        founding_id: "found_test".to_owned(),
        name: "Lantern".to_owned(),
        pitch: "A room that keeps a light on.".to_owned(),
        founders: vec![PersonaId::new("cfo"), PersonaId::new("skeptic")],
        charges: std::collections::BTreeMap::new(),
    };
    let room = open_room(&mut room_1, &order, &cause).unwrap();
    assert_eq!(room, Some(RoomId::new("room_2")));
    drop(room_1);
    let room_2 = RoomId::new("room_2");
    drop(
        Engine::found_with_gate(
            g.clone(),
            &c,
            router(&h, &c, "endow", "room_2"),
            Arc::new(room_e2e::NoSearch),
            h.kill_switch(),
            room_2.clone(),
        )
        .unwrap(),
    );
    let (v, value, by) = h
        .store
        .current_rule_by(&room_2, "economy")
        .unwrap()
        .unwrap();
    assert_eq!(
        (v, &value, by),
        (
            1,
            &eco,
            [
                "system".to_owned(),
                "founding".to_owned(),
                "inherited".to_owned()
            ]
        )
    );
    let r2 = log(&h, "room_2");
    let inherited = of_kind(&r2, "rule.applied")
        .into_iter()
        .find(|e| payload(e)["rule"] == "economy")
        .unwrap();
    assert_eq!(
        payload(inherited)["provenance"]["evidence"],
        json!([voted_id.to_string()])
    );
    // R18 for population; the config's speak_beats.
    assert_eq!(
        h.store
            .current_rule_by(&room_2, "population")
            .unwrap()
            .unwrap(),
        (
            1,
            json!(3),
            ["system".to_owned(), "config".to_owned(), "seed".to_owned()]
        )
    );
    assert_eq!(
        h.store
            .current_rule_by(&room_2, "speak_beats")
            .unwrap()
            .unwrap(),
        (
            1,
            json!(2),
            ["system".to_owned(), "config".to_owned(), "seed".to_owned()]
        )
    );
    // No endowment: nothing crosses.
    assert!(room_halves(&r2).is_empty());

    // A later resume with room.toml's speak_beats changed reseeds it; the
    // inherited economy stays.
    let live = traits_cfg(3);
    drop(
        Engine::resume_with_gate(
            g.clone(),
            &live,
            router(&h, &live, "endow", "room_2"),
            Arc::new(room_e2e::NoSearch),
            h.kill_switch(),
            room_2.clone(),
            Resumer::Restart,
        )
        .unwrap(),
    );
    assert_eq!(
        h.store
            .current_rule_by(&room_2, "speak_beats")
            .unwrap()
            .unwrap(),
        (
            2,
            json!(3),
            [
                "system".to_owned(),
                "config".to_owned(),
                "reseed".to_owned()
            ]
        )
    );
    let (v, value, _) = h
        .store
        .current_rule_by(&room_2, "economy")
        .unwrap()
        .unwrap();
    assert_eq!((v, value), (1, eco));
    drop(g);
    h.assert_replay_equal();
    // v4 Task 7: no model is called here; the scan finds nothing to fail.
    common::no_attack_or_advice_words(&h.store.events(None).unwrap());
}

// ------------------------------------------------------- v4 review fix

// v4 review fix
/// A rule version in `room` made `by (kind, id, via)`, as the system or
/// the vote path writes it; `cause` is its `caused_by`.
fn applied(
    h: &mut Harness,
    room: &str,
    rule: &str,
    value: Value,
    by: (ByKind, &str, &str),
    evidence: Vec<String>,
    cause: Option<EventId>,
) -> EventId {
    let (v, _) = h
        .store
        .current_rule(&RoomId::new(room), rule)
        .unwrap()
        .unwrap();
    let body = EventKind::RuleApplied(RuleApplied {
        rule: rule.into(),
        from_version: Some(v),
        to_version: v + 1,
        value,
        provenance: Provenance {
            by: By {
                kind: by.0,
                id: by.1.into(),
                via: by.2.into(),
            },
            reason: "test".into(),
            evidence,
        },
    });
    let mut new = h
        .store
        .new_event(Actor::system("rules"), body)
        .session(SessionId::new(room));
    if let Some(c) = cause {
        new = new.caused_by(c);
    }
    h.store.append(new).unwrap().id
}

// v4 review fix
/// `[world]` and `[persona]` for the focused founding scenarios below.
fn window_cfg(stagnation_days: u32) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = 4\npopulation = 6\nrounds_per_day = 3\nmin_day_seconds = 0\n\
             [persona]\nmutation_rate = 0.0\nstagnation_days = {stagnation_days}\n{ON}"
        ),
        75.0,
        12.0,
        5.0,
    ))
}

// v4 review fix
/// room_1 with six residents, started with `c`.
fn origin(h: &Harness, g: &BudgetGate, c: &OuterConfig) -> Engine {
    Engine::start_with_gate(
        g.clone(),
        c,
        router(h, c, "endow", "room_1"),
        Arc::new(room_e2e::NoSearch),
        h.kill_switch(),
        RoomSetup {
            room_id: RoomId::new("room_1"),
            rng_seed: room_rng_seed(BASE_SEED, 1),
            seeds: library(SIX),
            nudge: None,
        },
    )
    .unwrap()
}

// v4 review fix
/// `founders` of room_1 found `name` on room_1's `day`; the new room is
/// started with `c`. Returns it (`None`: the founding lapsed).
fn found(
    h: &Harness,
    g: &BudgetGate,
    room_1: &mut Engine,
    c: &OuterConfig,
    (id, name, founders, day): (&str, &str, [&str; 2], u32),
) -> Option<RoomId> {
    room_1.day = day;
    let cause = log(h, "room_1")[0].id.clone();
    let order = FoundOrder {
        founding_id: id.to_owned(),
        name: name.to_owned(),
        pitch: "A room that keeps a light on.".to_owned(),
        founders: founders.iter().map(|p| PersonaId::new(*p)).collect(),
        charges: std::collections::BTreeMap::new(),
    };
    let room = open_room(room_1, &order, &cause).unwrap()?;
    drop(
        Engine::found_with_gate(
            g.clone(),
            c,
            router(h, c, "endow", room.as_str()),
            Arc::new(room_e2e::NoSearch),
            h.kill_switch(),
            room.clone(),
        )
        .unwrap(),
    );
    Some(room)
}

fn economy_of(h: &Harness, room: &RoomId) -> room_engine::wealth::Economy {
    room_engine::rules::get(&h.store, room, "economy").unwrap()
}

/// Review fix 1: `income_ends` is a day of the room's own count, so an
/// inherited economy has it rebased to the new room's days: a day already
/// past at the founding becomes day 1 (no income), a later one keeps the
/// same number of days to go. Review fix 4: the inherited economy is
/// caused by the new room's `room.started`, like every other day-1 rule.
///
/// Ways it can fail: the origin's day copied verbatim (income minted for
/// days the origin no longer pays); off by one at the founding day; the
/// rebase not stated in the reason; `caused_by` null.
#[tokio::test]
async fn inherited_income_ends_is_rebased() {
    let mut h = Harness::new("secession_income_ends");
    let c = window_cfg(9);
    let g = gate(&h, &c);
    let mut room_1 = origin(&h, &g, &c);
    let (_, mut eco, _) = h
        .store
        .current_rule_by(&RoomId::new("room_1"), "economy")
        .unwrap()
        .unwrap();
    eco["income_ends"] = json!(12);
    voted(&mut h, "room_1", "economy", eco.clone());
    // Founded on room_1's day 20: day 12 is past.
    let r2 = found(
        &h,
        &g,
        &mut room_1,
        &c,
        ("found_a", "Lantern", ["cfo", "skeptic"], 20),
    )
    .unwrap();
    let e2 = economy_of(&h, &r2);
    assert_eq!(e2.income_ends, Some(1));
    assert_eq!(e2.income_on(1), 0, "no income in the new room");
    let ev = log(&h, r2.as_str());
    let started = one_kind(&ev, "room.started");
    let inherited = of_kind(&ev, "rule.applied")
        .into_iter()
        .find(|e| payload(e)["rule"] == "economy")
        .unwrap();
    assert_eq!(inherited.caused_by.as_ref(), Some(&started.id));
    let reason = payload(inherited)["provenance"]["reason"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        reason.contains("income_ends day 12 of room_1 (its day 20 at the founding) is day 1 here"),
        "{reason}"
    );

    // Day 25 of room_1, founded on its day 20: five more days, so day 6.
    eco["income_ends"] = json!(25);
    voted(&mut h, "room_1", "economy", eco.clone());
    let r3 = found(
        &h,
        &g,
        &mut room_1,
        &c,
        ("found_b", "Harbour", ["moderator", "futurist"], 20),
    )
    .unwrap();
    let e3 = economy_of(&h, &r3);
    assert_eq!(e3.income_ends, Some(6));
    assert_eq!((e3.income_on(5), e3.income_on(6)), (2, 0));
    drop((room_1, g));
    h.assert_replay_equal();
}

fn one_kind<'a>(ev: &'a [Event], kind: &str) -> &'a Event {
    let all = of_kind(ev, kind);
    assert_eq!(all.len(), 1, "{kind}");
    all[0]
}

/// Review fix 2: a world-desk price under the one-time stipend end
/// (`system/config via v3_2` on top of `system/world`) travels: the
/// current value (with its `income_ends`, rebased) is copied.
///
/// Ways it can fail: the `v3_2` version taken as config (default prices
/// in the new room); the version under it taken instead of the current
/// value (the stipend end lost); a plain `v3_2` over a seed travelling.
#[tokio::test]
async fn world_price_under_stipend_end_travels() {
    let mut h = Harness::new("secession_world_price");
    let c = window_cfg(9);
    let g = gate(&h, &c);
    let mut room_1 = origin(&h, &g, &c);
    let (_, mut eco, _) = h
        .store
        .current_rule_by(&RoomId::new("room_1"), "economy")
        .unwrap()
        .unwrap();
    eco["web_search"] = json!(7);
    let world = applied(
        &mut h,
        "room_1",
        "economy",
        eco.clone(),
        (ByKind::System, "world", "desk"),
        vec![],
        None,
    );
    eco["income_ends"] = json!(8);
    let stipend = applied(
        &mut h,
        "room_1",
        "economy",
        eco.clone(),
        (ByKind::System, "config", "v3_2"),
        vec![],
        None,
    );
    let r2 = found(
        &h,
        &g,
        &mut room_1,
        &c,
        ("found_a", "Lantern", ["cfo", "skeptic"], 5),
    )
    .unwrap();
    let (v, value, by) = h.store.current_rule_by(&r2, "economy").unwrap().unwrap();
    assert_eq!(v, 1);
    assert_eq!(by, ["system", "founding", "inherited"]);
    assert_eq!(value["web_search"], 7, "the world desk's price");
    assert_eq!(value["income_ends"], 4, "day 8 of room_1 on its day 5");
    let ev = log(&h, r2.as_str());
    let inherited = of_kind(&ev, "rule.applied")
        .into_iter()
        .find(|e| payload(e)["rule"] == "economy")
        .unwrap();
    assert_eq!(
        payload(inherited)["provenance"]["evidence"],
        json!([stipend.to_string(), world.to_string()])
    );

    // A stipend end over the config seed does not travel.
    let mut h2 = Harness::new("secession_seed_price");
    let g2 = gate(&h2, &c);
    let mut room_1b = origin(&h2, &g2, &c);
    let (_, mut eco, _) = h2
        .store
        .current_rule_by(&RoomId::new("room_1"), "economy")
        .unwrap()
        .unwrap();
    eco["income_ends"] = json!(8);
    applied(
        &mut h2,
        "room_1",
        "economy",
        eco,
        (ByKind::System, "config", "v3_2"),
        vec![],
        None,
    );
    let r2 = found(
        &h2,
        &g2,
        &mut room_1b,
        &c,
        ("found_a", "Lantern", ["cfo", "skeptic"], 5),
    )
    .unwrap();
    let (_, _, by) = h2.store.current_rule_by(&r2, "economy").unwrap().unwrap();
    assert_eq!(by, ["system", "rules", "v3_default"]);
    drop((room_1, room_1b, g, g2));
    h.assert_replay_equal();
}

/// Review fix 3: two foundings with the same name (trimmed, case-
/// insensitive) both proposed before either was founded: the later one
/// lapses at its founding, with the reason, and no one leaves.
///
/// Ways it can fail: both founded (two rooms with one name); the first
/// one refused; the lapse unexplained; founders departed on a lapse.
#[tokio::test]
async fn same_name_founding_lapses() {
    let h = Harness::new("secession_same_name");
    let c = window_cfg(9);
    let g = gate(&h, &c);
    let mut room_1 = origin(&h, &g, &c);
    let first = found(
        &h,
        &g,
        &mut room_1,
        &c,
        ("found_a", "Lantern", ["cfo", "skeptic"], 2),
    );
    assert_eq!(first, Some(RoomId::new("room_2")));
    let second = found(
        &h,
        &g,
        &mut room_1,
        &c,
        ("found_b", " lantern ", ["moderator", "futurist"], 2),
    );
    assert_eq!(second, None);
    let ev = log(&h, "room_1");
    let lapsed = one_kind(&ev, "founding.lapsed");
    assert_eq!(payload(lapsed)["founding_id"], "found_b");
    assert_eq!(
        payload(lapsed)["reason"],
        "a living room is already named \"Lantern\""
    );
    assert_eq!(of_kind(&ev, "room.founded").len(), 1);
    assert_eq!(of_kind(&ev, "persona.departed").len(), 2);
    drop((room_1, g));
    h.assert_replay_equal();
}

fn window(h: &Harness, room: &RoomId) -> (u64, u64, [String; 3], [String; 3]) {
    let (_, scalar, by_s) = h
        .store
        .current_rule_by(room, "stagnation_days")
        .unwrap()
        .unwrap();
    let (_, object, by_o) = h
        .store
        .current_rule_by(room, "stagnation")
        .unwrap()
        .unwrap();
    (
        scalar.as_u64().unwrap(),
        object["days"].as_u64().unwrap(),
        by_s,
        by_o,
    )
}

/// Review fix 5: the stagnation window is one number in a founded room.
/// The `stagnation_days` mirror of a system switch (`stagnation_30_days`)
/// is not a vote: both window rules seed from room.toml. A voted
/// `stagnation` (its days unchanged, so no mirror) travels with the
/// scalar beside it. The mirror of a vote travels.
///
/// Ways it can fail: the switch's mirror copied as if voted while the
/// object seeds (two numbers); a voted object copied while the scalar
/// seeds from a different room.toml; the mirror of a vote not copied.
#[tokio::test]
async fn founded_window_stays_one_number() {
    let mut h = Harness::new("secession_window");
    let c = window_cfg(5);
    let g = gate(&h, &c);
    let mut room_1 = origin(&h, &g, &c);
    // The system switch 5 → 30 and its mirror.
    let mut object = json!({"days": 30, "memory_novelty_lt": 1.0, "rewrite_delta_lt": 0.05});
    let switch = applied(
        &mut h,
        "room_1",
        "stagnation",
        object.clone(),
        (ByKind::System, "rules", "stagnation_30_days"),
        vec![],
        None,
    );
    applied(
        &mut h,
        "room_1",
        "stagnation_days",
        json!(30),
        (ByKind::System, "rules", "mirror"),
        vec![switch.to_string()],
        Some(switch),
    );
    let live = window_cfg(9);
    let r2 = found(
        &h,
        &g,
        &mut room_1,
        &live,
        ("found_a", "Lantern", ["cfo", "skeptic"], 3),
    )
    .unwrap();
    let (s, o, by_s, by_o) = window(&h, &r2);
    assert_eq!((s, o), (9, 9), "both from room.toml");
    assert_eq!(by_s[2], "seed");
    assert_eq!(by_o[2], "seed");

    // A vote on `stagnation` that keeps its days: no mirror in room_1, and
    // both travel.
    object["memory_novelty_lt"] = json!(0.5);
    let vote = voted(&mut h, "room_1", "stagnation", object.clone());
    let r3 = found(
        &h,
        &g,
        &mut room_1,
        &live,
        ("found_b", "Harbour", ["moderator", "futurist"], 3),
    )
    .unwrap();
    let (s, o, by_s, by_o) = window(&h, &r3);
    assert_eq!((s, o), (30, 30), "room_1's window");
    assert_eq!(by_s[2], "inherited");
    assert_eq!(by_o[2], "inherited");

    // A vote on `stagnation_days` and its mirror both travel.
    let days = voted(&mut h, "room_1", "stagnation_days", json!(12));
    object["days"] = json!(12);
    applied(
        &mut h,
        "room_1",
        "stagnation",
        object,
        (ByKind::System, "rules", "mirror"),
        vec![days.to_string()],
        Some(days),
    );
    let r4 = found(
        &h,
        &g,
        &mut room_1,
        &live,
        ("found_c", "Orchard", ["optimist", "contrarian"], 3),
    )
    .unwrap();
    let (s, o, by_s, by_o) = window(&h, &r4);
    assert_eq!((s, o), (12, 12));
    assert_eq!(
        (by_s[2].as_str(), by_o[2].as_str()),
        ("inherited", "inherited")
    );
    let _ = vote;
    drop((room_1, g));
    h.assert_replay_equal();
}
