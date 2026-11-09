//! v3.1 Task 3 (Mustafa 2026-11-08): the coin trail in the prompt.
//!
//! Next to `Coins (everyone sees everyone's): …`, the persona whose turn it
//! is reads what moved its own coins since its previous turn, grouped by
//! cause with signed amounts and its balance before and after, and one
//! line for the treasury over the same window.
//!
//! Scenario (three personas, wealth on, three beats, one free beat; rng
//! seed 7; `coin_trail.mock.json`): in beat 1 the innovator writes
//! note_0001 and the moderator cites it; everyone speaks in beats 2 and 3
//! and pays 2 for each. Between day 1 and day 2 the test mints eight
//! citations of eight notes to the innovator.
//!
//! Ways it can fail, each covered below: the trail missing or showing
//! someone else's coins; a citation without its note and citer; a fee
//! not shown; the treasury's fees not grouped; "no change" missing; more
//! than six groups shown; the before/after numbers wrong; replay
//! differences.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, Event};
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{Account, EventKind, MintWhy, WealthMinted};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;

mod common;

const ROOM: &str = "room-trail";

fn cfg() -> OuterConfig {
    room_e2e::with_traits(room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 3\nspeak_beats = 1\n\
         [persona]\nmutation_rate = 0.0\nstagnation_days = 30\n[society]\nwealth = true\nincome = 2\n",
    ))
}

fn room() -> RoomId {
    RoomId::new(ROOM)
}

fn start(h: &Harness, cfg: &OuterConfig) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, Arc::new(h.mock("coin_trail")), kill.clone(), None);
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

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

/// The user message of `who`'s turn call on `day` in beat `round`.
fn prompt(ev: &[Event], who: &str, day: u32, round: u32) -> String {
    ev.iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r)
                if e.actor.id == who
                    && e.day == Some(day)
                    && e.round == Some(round)
                    && r.purpose == room_core::kinds::ModelPurpose::Chat =>
            {
                Some(r.body.to_string())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no turn request of {who} on day {day} beat {round}"))
}

#[tokio::test]
async fn coin_trail_in_the_prompt() {
    let h = Harness::new("coin_trail");
    let cfg = cfg();
    let mut engine = start(&h, &cfg);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    // Eight citations of eight notes for the innovator before day 2.
    for i in 1..=8 {
        let body = EventKind::WealthMinted(WealthMinted {
            to: Account::Persona(PersonaId::new("innovator")),
            amount: 1,
            why: MintWhy::Citation,
            note_id: Some(format!("note_x{i}")),
            cited_by: Some(PersonaId::new("moderator")),
        });
        let new = engine.event(Actor::system("test"), body);
        engine.store.lock().append(new).unwrap();
    }
    // A wealth tax of 1% that takes 0 from everyone (balances under 50).
    let body = EventKind::WealthTaxed(room_core::kinds::WealthTaxed {
        vote_id: None,
        from: room_core::kinds::TaxBase::Wealth,
        rate: room_core::json::Finite::new(0.01).unwrap(),
        to: room_core::kinds::TaxTo::Treasury,
        taken: [(PersonaId::new("innovator"), 0)].into(),
        shares: Default::default(),
        treasury: 0,
    });
    let new = engine.event(Actor::system("test"), body);
    engine.store.lock().append(new).unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);

    // The first turn ever: everything since it arrived.
    let p = prompt(&ev, "innovator", 1, 1);
    assert!(
        p.contains("Your coins since you arrived: +10 start coins, +2 income. 0 → 12."),
        "{p}"
    );
    // Beat 2: the moderator's citation of note_0001.
    let p = prompt(&ev, "innovator", 1, 2);
    assert!(
        p.contains(
            "Your coins since your last turn: +1 citation of note_0001 by Moderator. 12 → 13."
        ),
        "{p}"
    );
    assert!(
        p.contains("Treasury since your last turn: no change (0)."),
        "{p}"
    );
    // Video Desk: nothing moved its coins between beats 1 and 2.
    let p = prompt(&ev, "video-desk", 1, 2);
    assert!(
        p.contains("Your coins since your last turn: no change (12)."),
        "{p}"
    );
    // Beat 3: its own extra beat; the treasury's fees, grouped.
    let p = prompt(&ev, "innovator", 1, 3);
    assert!(
        p.contains("Your coins since your last turn: -2 extra beat. 13 → 11."),
        "{p}"
    );
    assert!(
        p.contains("Treasury since your last turn: +6 fees (3 extra beats). 0 → 6."),
        "{p}"
    );
    // A move of 0 coins (a tax that took nothing) is not a cause.
    for e in ev
        .iter()
        .filter(|e| matches!(e.body, EventKind::ModelRequest(_)))
    {
        let body = serde_json::to_string(&e.body).unwrap();
        assert!(!body.contains(" +0 ") && !body.contains(": +0"), "{body}");
    }
    // Day 2: ten causes, six shown.
    let p = prompt(&ev, "innovator", 2, 1);
    assert!(
        p.contains("Your coins since your last turn: -2 extra beat, "),
        "{p}"
    );
    assert!(p.contains(", and 4 more. "), "{p}");
    assert!(!p.contains("note_x6"), "{p}");
    h.assert_replay_equal();
    common::coins_conserved(&h, &room());
    h.assert_artifact(&room());
}

// v3.1 review fix (item 2): a turn that never completed (a stop between
// its request and its words) does not start the next window.
#[tokio::test]
async fn unfinished_turn_does_not_start_the_window() {
    let all = room_core::event::read_jsonl(
        &std::fs::read(room_e2e::artifact_file("coin_trail.e2e.jsonl")).unwrap(),
    )
    .unwrap();
    // Cut right after the innovator's day-1 beat-2 request.
    let cut = all
        .iter()
        .position(|e| {
            matches!(&e.body, EventKind::TurnRequested(t) if t.persona_id.as_str() == "innovator")
                && e.day == Some(1)
                && e.round == Some(2)
        })
        .unwrap();
    let h = Harness::crashed("coin_trail_crash", &all[..=cut]);
    let cfg = cfg();
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("coin_trail")), kill.clone(), None);
    let mut engine = Engine::resume(
        h.open_store(),
        &room_e2e::with_seeds(cfg.clone()),
        router,
        Arc::new(NoSearch),
        kill,
        room(),
    )
    .unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    // The innovator is asked again in beat 2; its window starts at its
    // beat-1 turn, so the moderator's citation is shown.
    let asked: Vec<String> = ev[cut + 1..]
        .iter()
        .filter(|e| e.actor.id == "innovator" && e.day == Some(1) && e.round == Some(2))
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) if r.purpose == room_core::kinds::ModelPurpose::Chat => {
                Some(r.body.to_string())
            }
            _ => None,
        })
        .collect();
    assert!(!asked.is_empty());
    assert!(
        asked[0].contains(
            "Your coins since your last turn: +1 citation of note_0001 by Moderator. 12 → 13."
        ),
        "{}",
        asked[0]
    );
    h.assert_replay_equal();
}

// v3.1 review fix (item 3): a persona no longer living is named, not shown
// as an id.
#[tokio::test]
async fn retired_persona_named_in_trail() {
    let h = Harness::new("coin_trail_retired");
    let cfg = cfg();
    let mut engine = start(&h, &cfg);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    for body in [
        EventKind::PersonaRetired(room_core::kinds::PersonaRetired {
            persona_id: PersonaId::new("video-desk"),
            reason: "test".into(),
            day: 1,
        }),
        EventKind::WealthInherited(room_core::kinds::WealthInherited {
            from: PersonaId::new("video-desk"),
            amount: 4,
            children: [(PersonaId::new("innovator"), 4)].into(),
            treasury: 0,
        }),
    ] {
        let new = engine.event(Actor::system("test"), body);
        engine.store.lock().append(new).unwrap();
    }
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let p = prompt(&events(&h), "innovator", 2, 1);
    assert!(p.contains("+4 inheritance from Video Desk"), "{p}");
    h.assert_replay_equal();
}
