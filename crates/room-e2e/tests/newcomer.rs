//! v3.1 Task 2 (Mustafa 2026-11-08): a room votes to bring in a newcomer.
//!
//! `propose_act {"act": "invite_newcomer", "terms": {}}` is put to the
//! room's vote like any act. When it passes, at the room's next day start
//! one immigrant arrives through the immigrant birth path, caused by the
//! vote's `act.passed`, if the room is below its `population_max` and (with
//! wealth on) the treasury holds the newcomer's start, which it pays.
//! Otherwise `newcomer.lapsed {vote_id, reason}` and nothing else.
//!
//! Scenarios (four personas, rng seed 7, fixture `newcomer.mock.json`:
//! innovator proposes on day 2, all four vote yes in beat 2, `vote_0001`):
//! - `invite_passes_newcomer_arrives`: the treasury holds 10; on day 3 one
//!   immigrant is born caused by the `act.passed`, the treasury pays it
//!   exactly 10 and it never gets a seed mint (also not on day 4).
//! - `room_full_lapses`: `population_max = 4`: lapse "room full".
//! - `treasury_short_lapses`: an empty treasury: lapse "treasury short".
//! - `wealth_off_arrives_free`: the vote passed under wealth, the room
//!   resumes with wealth off: the newcomer arrives, nothing is paid.
//!
//! Ways it can fail, each covered: no arrival, two arrivals, an arrival on
//! the day of the vote, coins minted for the newcomer, coins lost
//! (`coins_conserved`), a lapse that still births, a missing lapse, replay
//! differences.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, Event};
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{Account, EventKind, MintWhy, PaySide};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use serde_json::{Value, json};

mod common;

const ROOM: &str = "room-newcomer";
const FIXTURE: &str = "newcomer";

fn cfg(extra: &str, wealth: bool) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::with_traits(room_e2e::mock_config(&format!(
        "[world]\npopulation = 4\nrounds_per_day = 2\n{extra}\
         [persona]\nmutation_rate = 0.0\nstagnation_days = 30\n[society]\nwealth = {wealth}\n"
    ))))
}

fn start(h: &Harness, cfg: &OuterConfig) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, Arc::new(h.mock(FIXTURE)), kill.clone(), None);
    Engine::start(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: room(),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

fn resume(h: &Harness, cfg: &OuterConfig) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, Arc::new(h.mock(FIXTURE)), kill.clone(), None);
    Engine::resume(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        room(),
    )
    .unwrap()
}

fn room() -> RoomId {
    RoomId::new(ROOM)
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn payload(e: &Event) -> Value {
    serde_json::to_value(&e.body).unwrap()["payload"].clone()
}

fn of<'a>(ev: &'a [Event], kind: &str) -> Vec<&'a Event> {
    ev.iter().filter(|e| e.body.name() == kind).collect()
}

fn treasury(h: &Harness) -> i64 {
    h.store.balance(&room(), &Account::Treasury).unwrap()
}

fn test_event(engine: &Engine, body: EventKind) {
    let new = engine.event(Actor::system("test"), body);
    engine.store.lock().append(new).unwrap();
}

/// After day 1: no more income, so the balances below hold.
fn no_income(engine: &Engine) {
    let (from, mut value) = engine
        .store
        .lock()
        .current_rule(&engine.room_id, "economy")
        .unwrap()
        .unwrap();
    value["income"] = json!(0);
    test_event(
        engine,
        EventKind::RuleApplied(room_core::kinds::RuleApplied {
            rule: "economy".into(),
            from_version: Some(from),
            to_version: from + 1,
            value,
            provenance: room_core::event::Provenance {
                by: room_core::event::By {
                    kind: room_core::event::ByKind::System,
                    id: "test".into(),
                    via: "test".into(),
                },
                reason: "test".into(),
                evidence: vec![],
            },
        }),
    );
}

/// `amount` coins from innovator into the treasury.
fn fill_treasury(engine: &Engine, amount: u32) {
    test_event(
        engine,
        EventKind::WealthPaid(room_core::kinds::WealthPaid {
            transfer_id: format!("test_{amount}"),
            from: Account::Persona(PersonaId::new("innovator")),
            to: Account::Treasury,
            amount,
            memo: "test".into(),
            side: PaySide::Both,
        }),
    );
}

/// The immigrants born on `day`, with their `caused_by`.
fn immigrants(ev: &[Event], day: u32) -> Vec<(PersonaId, Option<String>)> {
    ev.iter()
        .filter(|e| e.day == Some(day))
        .filter_map(|e| match &e.body {
            EventKind::PersonaBorn(b) => Some((
                b.persona_id.clone(),
                e.caused_by.as_ref().map(ToString::to_string),
            )),
            _ => None,
        })
        .collect()
}

fn passed_id(ev: &[Event]) -> String {
    let p = of(ev, "act.passed");
    assert_eq!(p.len(), 1, "one invite passes");
    assert_eq!(p[0].day, Some(2));
    p[0].id.to_string()
}

/// Days 1 and 2 (the vote passes on day 2), with `treasury` coins in it.
async fn vote_passes(h: &Harness, cfg: &OuterConfig, treasury_coins: u32) -> Engine {
    let mut engine = start(h, cfg);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    no_income(&engine);
    if treasury_coins > 0 {
        fill_treasury(&engine, treasury_coins);
    }
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(h);
    passed_id(&ev);
    assert!(
        immigrants(&ev, 2).is_empty(),
        "nobody arrives on the vote's day"
    );
    engine
}

fn finish(h: &Harness) {
    h.assert_replay_equal();
    h.assert_rooms_replay_apart(&[events(h)]);
    common::coins_conserved(h, &room());
}

#[tokio::test]
async fn invite_passes_newcomer_arrives() {
    let h = Harness::new("newcomer_arrives");
    let cfg = cfg("", true);
    let mut engine = vote_passes(&h, &cfg, 10).await;
    assert_eq!(treasury(&h), 10);
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let passed = passed_id(&ev);
    let born = immigrants(&ev, 3);
    assert_eq!(born.len(), 1, "{born:?}");
    let (newcomer, cause) = &born[0];
    assert_eq!(cause.as_deref(), Some(passed.as_str()));
    assert!(immigrants(&ev, 4).is_empty());
    // Paid by the treasury, exactly `start`, never minted.
    let paid: Vec<Value> = of(&ev, "wealth.paid")
        .into_iter()
        .map(payload)
        .filter(|p| p["to"]["persona"] == newcomer.as_str())
        .collect();
    assert_eq!(paid.len(), 1, "{paid:?}");
    assert_eq!(paid[0]["from"], "treasury");
    assert_eq!(paid[0]["amount"], 10);
    let minted = ev.iter().any(|e| {
        matches!(&e.body, EventKind::WealthMinted(m)
            if m.to == Account::Persona(newcomer.clone()) && m.why == MintWhy::Seed)
    });
    assert!(!minted, "the newcomer got a seed mint");
    assert_eq!(
        h.store
            .balance(&room(), &Account::Persona(newcomer.clone()))
            .unwrap(),
        10
    );
    assert_eq!(treasury(&h), 0);
    assert!(of(&ev, "newcomer.lapsed").is_empty());
    // v3.1 review fix (item 2): its tools on its arrival day, give_floor
    // included, before the day's first beat.
    let floor_day = ev.iter().find_map(|e| match &e.body {
        EventKind::PersonaToolsGranted(g)
            if g.persona_id == *newcomer && g.tools.iter().any(|t| t == "give_floor") =>
        {
            Some(e.day)
        }
        _ => None,
    });
    assert_eq!(floor_day, Some(Some(3)), "give_floor on the arrival day");
    // v3.1 review fix (item 1): its first trail starts at its arrival,
    // not at the room's first coin.
    let first = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r)
                if e.actor.id == newcomer.as_str() && e.turn_id.is_some() =>
            {
                r.body["messages"][1]["content"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .unwrap();
    assert!(
        first.contains("Treasury since you arrived: -10 paid to Wren (vote vote_0001). 10 → 0."),
        "{first}"
    );
    // The day-3 report says it.
    let report = room_engine::report::render(&h.store, &room(), 3).unwrap();
    assert!(report.contains("invited by the room's vote"), "{report}");
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn room_full_lapses() {
    let h = Harness::new("newcomer_room_full");
    let cfg = cfg("population_max = 4\n", true);
    let mut engine = vote_passes(&h, &cfg, 10).await;
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    assert!(immigrants(&ev, 3).is_empty());
    let l = of(&ev, "newcomer.lapsed");
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].day, Some(3));
    let p = payload(l[0]);
    assert_eq!(p["vote_id"], "vote_0001");
    assert!(
        p["reason"].as_str().unwrap().starts_with("room full"),
        "{p}"
    );
    assert_eq!(treasury(&h), 10, "nothing paid");
    finish(&h);
}

#[tokio::test]
async fn treasury_short_lapses() {
    let h = Harness::new("newcomer_treasury_short");
    let cfg = cfg("", true);
    let mut engine = vote_passes(&h, &cfg, 0).await;
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    assert!(immigrants(&ev, 3).is_empty());
    let l = of(&ev, "newcomer.lapsed");
    assert_eq!(l.len(), 1, "one lapse, not one a day");
    let p = payload(l[0]);
    assert!(
        p["reason"].as_str().unwrap().starts_with("treasury short"),
        "{p}"
    );
    finish(&h);
}

#[tokio::test]
async fn wealth_off_arrives_free() {
    let h = Harness::new("newcomer_wealth_off");
    let engine = vote_passes(&h, &cfg("", true), 0).await;
    drop(engine);
    let mut engine = resume(&h, &cfg("", false));
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let born = immigrants(&ev, 3);
    assert_eq!(born.len(), 1, "{born:?}");
    assert_eq!(born[0].1.as_deref(), Some(passed_id(&ev).as_str()));
    assert!(
        of(&ev, "wealth.paid").iter().all(|e| e.day != Some(3)),
        "nothing is paid without wealth"
    );
    assert!(of(&ev, "newcomer.lapsed").is_empty());
    h.assert_replay_equal();
}

// v3.1 review fix (item 1): `pay_owed` pays only in the crash window (a
// newcomer born today with no ledger row), never on a later day.

/// The economy's `start`, set to `start` as a vote would.
fn set_start(engine: &Engine, start: u32) {
    let (from, mut value) = engine
        .store
        .lock()
        .current_rule(&engine.room_id, "economy")
        .unwrap()
        .unwrap();
    value["start"] = json!(start);
    test_event(
        engine,
        EventKind::RuleApplied(room_core::kinds::RuleApplied {
            rule: "economy".into(),
            from_version: Some(from),
            to_version: from + 1,
            value,
            provenance: room_core::event::Provenance {
                by: room_core::event::By {
                    kind: room_core::event::ByKind::System,
                    id: "test".into(),
                    via: "test".into(),
                },
                reason: "test".into(),
                evidence: vec![],
            },
        }),
    );
}

/// Treasury payments to `who` on `day`.
fn treasury_paid_on(ev: &[Event], who: &PersonaId, day: u32) -> Vec<Value> {
    ev.iter()
        .filter(|e| e.day == Some(day))
        .filter_map(|e| match &e.body {
            EventKind::WealthPaid(p)
                if p.from == Account::Treasury && p.to == Account::Persona(who.clone()) =>
            {
                Some(payload(e))
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn start_voted_back_up_pays_nothing_later() {
    let h = Harness::new("newcomer_start_zero");
    let cfg = cfg("", true);
    let mut engine = vote_passes(&h, &cfg, 10).await;
    // The room voted `start` to 0 before the newcomer came: it comes unpaid.
    set_start(&engine, 0);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    let born = immigrants(&ev, 3);
    assert_eq!(born.len(), 1, "{born:?}");
    let newcomer = born[0].0.clone();
    assert!(treasury_paid_on(&ev, &newcomer, 3).is_empty());
    // Back to 10: a later day start owes the newcomer nothing from the
    // treasury (the seed step treats it as any resident without a row).
    set_start(&engine, 10);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    assert!(
        treasury_paid_on(&ev, &newcomer, 4).is_empty(),
        "{:?}",
        treasury_paid_on(&ev, &newcomer, 4)
    );
    assert_eq!(treasury(&h), 10, "the treasury paid nobody");
    finish(&h);
}

#[tokio::test]
async fn wealth_back_on_pays_no_second_start() {
    let h = Harness::new("newcomer_wealth_back_on");
    let engine = vote_passes(&h, &cfg("", true), 10).await;
    drop(engine);
    // Day 3 without wealth: the newcomer comes free.
    let mut engine = resume(&h, &cfg("", false));
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let newcomer = immigrants(&ev, 3)[0].0.clone();
    // Day 4 with wealth again: the seed step gives it `start` like anyone
    // without a ledger row; the treasury pays no second start.
    let mut engine = resume(&h, &cfg("", true));
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    assert!(
        treasury_paid_on(&ev, &newcomer, 4).is_empty(),
        "{:?}",
        treasury_paid_on(&ev, &newcomer, 4)
    );
    assert_eq!(
        h.store
            .balance(&room(), &Account::Persona(newcomer))
            .unwrap(),
        10,
        "exactly one start"
    );
    finish(&h);
}

#[tokio::test]
async fn stop_between_birth_and_payment_pays_once() {
    // The `newcomer_arrives` log cut just before the treasury's payment.
    let all = room_core::event::read_jsonl(
        &std::fs::read(room_e2e::artifact_file("newcomer_arrives.e2e.jsonl")).unwrap(),
    )
    .unwrap();
    let cut = all
        .iter()
        .position(|e| matches!(&e.body, EventKind::WealthPaid(p) if p.memo == room_engine::newcomer::MEMO))
        .unwrap();
    let h = Harness::crashed("newcomer_crash", &all[..cut]);
    let newcomer = immigrants(&all[..cut], 3)[0].0.clone();
    let mut engine = resume(&h, &cfg("", true));
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let paid = treasury_paid_on(&ev, &newcomer, 3);
    assert_eq!(paid.len(), 1, "{paid:?}");
    assert_eq!(paid[0]["amount"], 10);
    let minted = ev.iter().any(|e| {
        matches!(&e.body, EventKind::WealthMinted(m)
            if m.to == Account::Persona(newcomer.clone()) && m.why == MintWhy::Seed)
    });
    assert!(!minted, "the newcomer got a seed mint");
    assert_eq!(immigrants(&ev, 3).len(), 1, "no second newcomer");
    finish(&h);
}
