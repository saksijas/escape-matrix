//! v3 Task 5 (wealth design; plan R7): survival. A resident whose balance
//! ends three days running at 0 or less leaves the room with nothing
//! (`persona.retired {reason: "broke: left the room with nothing"}`, actor
//! `system/wealth`), at most one a day and only while more than three
//! residents live. A retired persona's coins go equally to its living
//! children, the rest to the treasury. The daily report gets a `## Wealth`
//! section in wealth rooms only.
//!
//! Scenarios (rng seed 7; fixtures `wealth_survival_<name>.mock.json`):
//! - `broke_three_days_retires`: five personas, innovator pays away all it
//!   has each day: retired by the tick of day 3, not day 2; a refill birth
//!   is caused by it; the day 3 report has the `## Wealth` section.
//! - `floor_of_three`: three personas, two broke four days: nobody leaves.
//! - `one_broke_retirement_a_day`: two broke five-seat personas: one
//!   leaves on day 3, the other on day 4.
//! - `inheritance_to_children_or_treasury`: a stagnation-retired parent
//!   with 9 coins and two living children: 4, 4, treasury 1; one without
//!   children: 9 to the treasury.
//! - `no_wealth_section_without_society`: no `[society]`, no section.
//! - `crash_between_retirement_and_inheritance`: resumed once.
//!
//! Ways it can fail: a retirement on day 2, below the floor, twice a day or
//! out of order; an inheritance twice or missing after a crash; coins lost
//! (`coins_conserved`); a section in a room without wealth; replay differs.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{Account, BirthKind, EventKind};
use room_e2e::{Harness, NoSearch};
use room_engine::birth;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::report;
use serde_json::Value;

mod common;

const ROOM: &str = "room-survival";
const BROKE: &str = "broke: left the room with nothing";

fn cfg(pop: u32, society: bool) -> OuterConfig {
    let society = if society {
        "\n[society]\nwealth = true\nincome = 2\n"
    } else {
        ""
    };
    room_e2e::with_seeds(room_e2e::mock_config(&format!(
        "[world]\npopulation = {pop}\nrounds_per_day = 1\n\
         [persona]\nmutation_rate = 0.0\nstagnation_days = 9\n{society}"
    )))
}

fn start(h: &Harness, cfg: &OuterConfig, fixture: &str) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, Arc::new(h.mock(fixture)), kill.clone(), None);
    Engine::start(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

fn resume(h: &Harness, cfg: &OuterConfig, fixture: &str) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, Arc::new(h.mock(fixture)), kill.clone(), None);
    Engine::resume(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(ROOM),
    )
    .unwrap()
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn room() -> RoomId {
    RoomId::new(ROOM)
}

fn payload(e: &Event) -> Value {
    serde_json::to_value(&e.body).unwrap()["payload"].clone()
}

/// `(persona, day, reason, actor)` of every retirement.
fn retired(ev: &[Event]) -> Vec<(String, u32, String, String)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaRetired(r) => Some((
                r.persona_id.to_string(),
                r.day,
                r.reason.clone(),
                format!("{:?}/{}", e.actor.kind, e.actor.id).to_lowercase(),
            )),
            _ => None,
        })
        .collect()
}

fn balance(h: &Harness, who: &str) -> i64 {
    h.store
        .balance(&room(), &Account::Persona(PersonaId::new(who)))
        .unwrap()
}

fn finish(h: &Harness) {
    h.assert_replay_equal();
    h.assert_rooms_replay_apart(&[events(h)]);
    common::coins_conserved(h, &room());
}

fn report_of(h: &Harness, day: u32) -> String {
    report::render(&h.store, &room(), day).unwrap()
}

#[tokio::test]
async fn broke_three_days_retires() {
    let h = Harness::new("wealth_survival_a");
    let cfg = cfg(5, true);
    let mut engine = start(&h, &cfg, "wealth_survival_a");
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    assert!(retired(&events(&h)).is_empty(), "not on day 2");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    let r = retired(&ev);
    assert_eq!(
        r,
        vec![(
            "innovator".to_owned(),
            3,
            BROKE.to_owned(),
            "system/wealth".to_owned()
        )]
    );
    // A refill birth is caused by the retirement.
    let retire = ev
        .iter()
        .find(|e| matches!(e.body, EventKind::PersonaRetired(_)))
        .unwrap();
    assert!(
        ev.iter()
            .any(|e| matches!(e.body, EventKind::PersonaBorn(_))
                && e.caused_by.as_ref() == Some(&retire.id)),
        "a refill birth replaces the broke retiree"
    );
    // Report of day 3.
    let text = report_of(&h, 3);
    let born = text.find("## Born").expect("born");
    let wealth = text.find("## Wealth").expect("wealth section after born");
    assert!(wealth > born);
    assert!(text.contains("Gini"), "{text}");
    assert!(text.contains("innovator"), "{text}");
    assert!(text.contains("broke"), "{text}");
    assert!(
        text.contains("innovator → moderator: 2 coins"),
        "the transfer: {text}"
    );
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    assert_eq!(retired(&events(&h)).len(), 1, "once");
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn floor_of_three() {
    let h = Harness::new("wealth_survival_floor");
    let cfg = cfg(3, true);
    let mut engine = start(&h, &cfg, "wealth_survival_two");
    assert_eq!(engine.run(Some(4)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    assert!(retired(&events(&h)).is_empty());
    assert_eq!(balance(&h, "innovator"), 0);
    assert_eq!(balance(&h, "moderator"), 0);
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn one_broke_retirement_a_day() {
    let h = Harness::new("wealth_survival_one_a_day");
    let cfg = cfg(5, true);
    let mut engine = start(&h, &cfg, "wealth_survival_two");
    assert_eq!(engine.run(Some(4)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let r: Vec<(String, u32)> = retired(&events(&h))
        .into_iter()
        .map(|(p, d, why, _)| {
            assert_eq!(why, BROKE);
            (p, d)
        })
        .collect();
    assert_eq!(
        r,
        vec![("innovator".to_owned(), 3), ("moderator".to_owned(), 4)]
    );
    finish(&h);
    h.assert_artifact(&room());
}

/// Runs the stagnation scenario for two days (innovator, paid down to 9
/// coins, is judged stagnant and retired on day 2) with `children` born
/// of it and moderator after day 1.
async fn inherit(name: &str, children: bool) -> Harness {
    let h = Harness::new(name);
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 1\n\
         [persona]\nstagnation_days = 2\nmutation_rate = 0.0\nmemory_retention_days = 1\n\
         bond_min = -1.0\nparent_cooldown_days = 0\nbond_days = 1\n[social]\nseed_memories = \"rich\"\n[society]\nwealth = true\nincome = 2\n",
    ));
    let mut engine = start(&h, &cfg, "wealth_survival_inherit");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    if children {
        let mut made = 0;
        for _ in 0..8 {
            if made == 2 {
                break;
            }
            let (_, kind) = birth::one(&mut engine, None).await.unwrap().unwrap();
            if kind == BirthKind::Child {
                made += 1;
            }
        }
        assert_eq!(made, 2, "two children of innovator and moderator");
    }
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    h
}

#[tokio::test]
async fn inheritance_to_children_or_treasury() {
    let h = inherit("wealth_survival_inherit_kids", true).await;
    let ev = events(&h);
    let r = retired(&ev);
    assert_eq!(r[0].0, "innovator");
    assert_eq!(r[0].2, "stagnation");
    let inh: Vec<Value> = ev
        .iter()
        .filter(|e| e.body.name() == "wealth.inherited")
        .map(payload)
        .collect();
    assert_eq!(inh.len(), 1, "{inh:?}");
    assert_eq!(inh[0]["from"], "innovator");
    assert_eq!(inh[0]["amount"], 9);
    assert_eq!(inh[0]["treasury"], 1);
    let kids = inh[0]["children"].as_object().unwrap();
    assert_eq!(kids.len(), 2);
    assert!(kids.values().all(|v| v == 4));
    assert_eq!(balance(&h, "innovator"), 0);
    assert_eq!(h.store.balance(&room(), &Account::Treasury).unwrap(), 1);
    finish(&h);
    h.assert_artifact(&room());

    let h = inherit("wealth_survival_inherit_none", false).await;
    let ev = events(&h);
    let inh: Vec<Value> = ev
        .iter()
        .filter(|e| e.body.name() == "wealth.inherited")
        .map(payload)
        .collect();
    assert_eq!(inh.len(), 1);
    assert_eq!(inh[0]["amount"], 9);
    assert_eq!(inh[0]["treasury"], 9);
    assert!(inh[0].get("children").is_none());
    assert_eq!(h.store.balance(&room(), &Account::Treasury).unwrap(), 9);
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn no_wealth_section_without_society() {
    let h = Harness::new("wealth_survival_off");
    let cfg = cfg(3, false);
    let mut engine = start(&h, &cfg, "wealth_survival_two");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    assert!(!report_of(&h, 1).contains("## Wealth"));
    h.assert_replay_equal();
}

#[tokio::test]
async fn crash_between_retirement_and_inheritance() {
    // Full run to learn where the retirement is, then cut right after it.
    let full = inherit("wealth_survival_cut_full", false).await;
    let all = full.store.events(None).unwrap();
    let cut = all
        .iter()
        .find(|e| matches!(e.body, EventKind::PersonaRetired(_)))
        .unwrap()
        .seq;
    let prefix: Vec<Event> = all.into_iter().filter(|e| e.seq <= cut).collect();
    let h = Harness::crashed("wealth_survival_cut", &prefix);
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 1\n\
         [persona]\nstagnation_days = 2\nmutation_rate = 0.0\nmemory_retention_days = 1\n\
         bond_min = -1.0\nparent_cooldown_days = 0\nbond_days = 1\n[social]\nseed_memories = \"rich\"\n[society]\nwealth = true\nincome = 2\n",
    ));
    let mut engine = resume(&h, &cfg, "wealth_survival_inherit");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    assert_eq!(
        ev.iter()
            .filter(|e| e.body.name() == "wealth.inherited")
            .count(),
        1
    );
    assert_eq!(h.store.balance(&room(), &Account::Treasury).unwrap(), 9);
    h.assert_replay_equal();
    common::coins_conserved(&h, &room());
}
