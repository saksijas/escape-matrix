//! v3 Task 3 (wealth design; plan R7): a chosen birth costs coins. In a
//! room with `[society] wealth = true` a `want_child_with` may carry the
//! wisher's `coins` offer (default `birth / 2`). The first wisher pays
//! `min(offer, birth)`, the second the rest; the child starts with
//! `child_start` coins from the treasury. A shortfall lapses the wish and
//! spends nothing.
//!
//! Scenario `chosen_birth_paid` (four personas, bond rule made permissive,
//! rng seed 7, four days; the fixture is `wealth_birth.mock.json`):
//! - day 1: innovator and moderator offer 12 and 8: both pay (12 and 8),
//!   the child gets 10 from the treasury, the treasury keeps 10 net;
//! - day 2: video-desk and translator offer 15 and 3: the first would
//!   pay 15, 5 stays owed, 3 is offered: lapsed, nothing spent;
//! - day 3: innovator (4 coins) offers 10: lapsed, it could not pay;
//! - a refill (born by `birth::one` after day 3) is seeded 10 at the next
//!   day start; the chosen child is never seeded.
//!
//! Ways it can fail: a payment recorded for a lapsed wish, a child that is
//! seeded as well as paid, a payment before the checks, coins lost
//! (`coins_conserved`), replay differences.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{Account, EventKind, MintWhy, SpendOn};
use room_e2e::{Harness, NoSearch};
use room_engine::birth;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use serde_json::{Value, json};

mod common;

const ROOM: &str = "room-wbirth";

fn cfg() -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 1\n\
         [persona]\nmutation_rate = 0.0\nbond_min = -1.0\nparent_cooldown_days = 0\n\
         bond_days = 1\n[society]\nwealth = true\n",
    ))
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn room() -> RoomId {
    RoomId::new(ROOM)
}

fn balance(h: &Harness, who: &str) -> i64 {
    h.store
        .balance(&room(), &Account::Persona(PersonaId::new(who)))
        .unwrap()
}

fn payload(e: &Event) -> Value {
    serde_json::to_value(&e.body).unwrap()["payload"].clone()
}

#[tokio::test]
async fn chosen_birth_paid() {
    let h = Harness::new("wealth_birth");
    let cfg = cfg();
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("wealth_birth")), kill.clone(), None);
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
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
    .unwrap();
    assert_eq!(engine.run(Some(3)).await.unwrap(), DayOutcome::Completed);
    // A refill, born after day 3, is seeded at day 4's start.
    let (refill, _) = birth::one(&mut engine, None).await.unwrap().unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);

    // Day 1: both pay, the child is paid from the treasury.
    let spent: Vec<(String, SpendOn, u32, Option<u32>)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::WealthSpent(s) => Some((s.by.to_string(), s.on, s.amount, e.day)),
            _ => None,
        })
        .collect();
    assert_eq!(
        spent,
        vec![
            ("innovator".to_owned(), SpendOn::Birth, 12, Some(1)),
            ("moderator".to_owned(), SpendOn::Birth, 8, Some(1)),
        ]
    );
    let born: Vec<&Event> = ev
        .iter()
        .filter(|e| matches!(&e.body, EventKind::PersonaBorn(b) if b.origin == Some(room_core::kinds::BirthOrigin::Chosen)))
        .collect();
    assert_eq!(born.len(), 1);
    let EventKind::PersonaBorn(b) = &born[0].body else {
        unreachable!()
    };
    let child = b.persona_id.clone();
    let paid: Vec<Value> = ev
        .iter()
        .filter(|e| e.body.name() == "wealth.paid")
        .map(payload)
        .filter(|p| p["from"] == json!("treasury"))
        .collect();
    assert_eq!(paid.len(), 1, "{paid:?}");
    assert_eq!(paid[0]["amount"], 10);
    assert_eq!(paid[0]["to"], json!({"persona": child.as_str()}));
    // The payments come before the child, and the child is never seeded.
    let at = |name: &str| ev.iter().position(|e| e.body.name() == name).unwrap();
    assert!(at("wealth.spent") < ev.iter().position(|e| e.id == born[0].id).unwrap());
    let seeded_child = ev.iter().any(|e| matches!(&e.body, EventKind::WealthMinted(m) if m.why == MintWhy::Seed && m.to == Account::Persona(child.clone())));
    assert!(
        !seeded_child,
        "a chosen child starts with the treasury's 10"
    );

    // Days 2 and 3 lapse and spend nothing.
    let lapsed: Vec<(Option<u32>, String)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ChildWishLapsed(l) => Some((e.day, l.reason.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(lapsed.len(), 2, "{lapsed:?}");
    assert_eq!(lapsed[0].0, Some(2));
    assert!(
        lapsed[0].1.contains("offered 3 of the 5 still owed"),
        "{}",
        lapsed[0].1
    );
    assert_eq!(lapsed[1].0, Some(3));
    assert!(lapsed[1].1.contains("could not pay"), "{}", lapsed[1].1);
    assert_eq!(spent.len(), 2);

    // Balances: innovator 12-12, +2 +2; moderator 12-8, +2 +2; the child
    // got 10 and the two incomes of the days after its birth.
    assert_eq!(balance(&h, "innovator"), 6);
    assert_eq!(balance(&h, "moderator"), 10);
    assert_eq!(balance(&h, child.as_str()), 10 + 2 + 2 + 2);
    // The refill: a seed of 10 and the income, on day 4.
    let mints: Vec<(MintWhy, u32, Option<u32>)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::WealthMinted(m) if m.to == Account::Persona(refill.clone()) => {
                Some((m.why, m.amount, e.day))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        mints,
        vec![(MintWhy::Seed, 10, Some(4)), (MintWhy::Income, 2, Some(4))]
    );
    h.assert_replay_equal();
    h.assert_rooms_replay_apart(&[events(&h)]);
    common::coins_conserved(&h, &room());
    h.assert_artifact(&room());
}

// v3 Task 3 fix round 1
/// A tick that stopped after one or both parents were charged (a halt or
/// kill during the blend, or a crash between the two charges) charges
/// nobody twice when it resumes, and the child is born once.
async fn charged_once_after_cut(name: &str, keep_spent: usize) {
    let full = Harness::new(&format!("{name}_full"));
    let cfg = cfg();
    let kill = full.kill_switch();
    let router = room_e2e::mock_router(
        &cfg,
        Arc::new(full.mock("wealth_birth")),
        kill.clone(),
        None,
    );
    let mut engine = Engine::start(
        full.open_store(),
        &cfg,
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
    .unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let all = full.store.events(None).unwrap();
    let cut = all
        .iter()
        .filter(|e| matches!(&e.body, EventKind::WealthSpent(s) if s.on == SpendOn::Birth))
        .nth(keep_spent - 1)
        .expect("the parents' charges")
        .seq;
    let prefix: Vec<Event> = all.into_iter().filter(|e| e.seq <= cut).collect();

    let h = Harness::crashed(name, &prefix);
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("wealth_birth")), kill.clone(), None);
    let mut engine = Engine::resume(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        room(),
    )
    .unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let spent: Vec<(String, u32)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::WealthSpent(s) if s.on == SpendOn::Birth => {
                Some((s.by.to_string(), s.amount))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        spent,
        vec![("innovator".to_owned(), 12), ("moderator".to_owned(), 8)]
    );
    let born = ev
        .iter()
        .filter(|e| matches!(&e.body, EventKind::PersonaBorn(b) if b.origin == Some(room_core::kinds::BirthOrigin::Chosen)))
        .count();
    assert_eq!(born, 1);
    assert_eq!(balance(&h, "innovator"), 0);
    assert_eq!(balance(&h, "moderator"), 4);
    h.assert_replay_equal();
    common::coins_conserved(&h, &room());
}

#[tokio::test]
async fn resume_after_both_parents_paid_charges_once() {
    charged_once_after_cut("wealth_birth_resume_both", 2).await;
}

#[tokio::test]
async fn resume_between_the_two_charges_charges_once() {
    charged_once_after_cut("wealth_birth_resume_first", 1).await;
}
