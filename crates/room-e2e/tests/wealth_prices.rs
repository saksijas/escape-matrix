//! v3 Task 3 (wealth design; plan R8): prices buy voice. A room with
//! `[society] wealth = true` charges the `economy` rule's prices to the
//! treasury: an extra beat beyond the free `speak_beats` (`beat`), each
//! note after the first in a beat (`note`), a `web_search` (`web_search`)
//! and a letter to Mustafa (`email`, the `contact_user` tool).
//!
//! Scenarios (three personas, rng seed 7; one fixture per scenario because
//! a fixture's keys cannot tell two scenarios' day 1 apart; the two beat
//! scenarios share `wealth_prices_beat.mock.json`):
//! - `extra_beat_bought`: speak_beats = 1, three beats. Video-desk pays
//!   its 12 coins away in beat 1, so it has neither a free beat nor a
//!   coin: not called again, and `floor.spent` says so. The innovator has
//!   12 and no free beat in beats 2 and 3: called, it pays 2 right after
//!   `turn.spoken`. The moderator, rich after the gift, passes in beats 2
//!   and 3: a pass costs nothing.
//! - `extra_note_bought`: four notes in one beat cost 1 each from the
//!   second (the fourth is clamped: at most three a beat); a persona
//!   with no coins left can write one note only.
//! - `search_and_letter_priced`: `web_search` costs 3 on an ok result;
//!   with 2 coins it is a plain failure before any search call or budget
//!   reservation. `contact_user` costs 5 once its action is queued and is
//!   refused before the gateway with 4.
//! - `prices_follow_the_rule`: with `beat` set to 0 a bought beat records
//!   nothing and a penniless persona is still called.
//!
//! Ways it can fail, each covered below: a charge recorded for a pass, a
//! free beat or a refused act; a persona with coins and no free beat never
//! called; a penniless one called; a price that ignores the rule; a note
//! past three; a search or letter that runs, reserves budget or queues an
//! action before the balance is checked; coins lost (`coins_conserved`);
//! replay differences, and a room without `[society]` changing at all (the
//! older goldens).

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{Account, EventKind, SpendOn, ToolOutcome};
use room_core::search::WebSearch;
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::search::FakeSearch;
use serde_json::{Value, json};

mod common;

const ROOM: &str = "room-prices";
const SEED: u64 = 7;

fn cfg(beats: u32, speak: u32) -> OuterConfig {
    let speak = if speak > 0 {
        format!("speak_beats = {speak}\n")
    } else {
        String::new()
    };
    room_e2e::with_traits(room_e2e::mock_config(&format!(
        "[world]\npopulation = 3\nrounds_per_day = {beats}\n{speak}\
         [persona]\nmutation_rate = 0.0\n[society]\nwealth = true\nincome = 2\n"
    )))
}

fn start(h: &Harness, cfg: &OuterConfig, fixture: &str, search: Arc<dyn WebSearch>) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, Arc::new(h.mock(fixture)), kill.clone(), None);
    Engine::start(
        h.open_store(),
        cfg,
        router,
        search,
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: SEED,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

fn room() -> RoomId {
    RoomId::new(ROOM)
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn balance(h: &Harness, who: &str) -> i64 {
    h.store
        .balance(&room(), &Account::Persona(PersonaId::new(who)))
        .unwrap()
}

fn treasury(h: &Harness) -> i64 {
    h.store.balance(&room(), &Account::Treasury).unwrap()
}

fn payload(e: &Event) -> Value {
    serde_json::to_value(&e.body).unwrap()["payload"].clone()
}

fn count(ev: &[Event], kind: &str) -> usize {
    ev.iter().filter(|e| e.body.name() == kind).count()
}

/// `(by, on, amount)` of every `wealth.spent`.
fn spent(ev: &[Event]) -> Vec<(String, SpendOn, u32)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::WealthSpent(s) => Some((s.by.to_string(), s.on, s.amount)),
            _ => None,
        })
        .collect()
}

/// `(beat, persona)` of every `turn.requested`.
fn called(ev: &[Event]) -> Vec<(u32, String)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::TurnRequested(t) => Some((e.round.unwrap(), t.persona_id.to_string())),
            _ => None,
        })
        .collect()
}

fn results(ev: &[Event], tool: &str) -> Vec<(ToolOutcome, Value)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == tool => Some((r.outcome, r.result.clone())),
            _ => None,
        })
        .collect()
}

fn finish(h: &Harness) {
    h.assert_replay_equal();
    h.assert_rooms_replay_apart(&[events(h)]);
    common::coins_conserved(h, &room());
}

#[tokio::test]
async fn extra_beat_bought() {
    let h = Harness::new("wealth_prices_beat");
    let cfg = cfg(3, 1);
    let mut engine = start(&h, &cfg, "wealth_prices_beat", Arc::new(NoSearch));
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    // Who was called: everyone in beat 1; then the innovator and the
    // moderator, who can pay or have a beat, but never video-desk.
    let c = called(&ev);
    assert!(c.contains(&(1, "video-desk".into())));
    assert!(
        !c.iter().any(|(b, p)| *b > 1 && p == "video-desk"),
        "video-desk has no beat and no coin: {c:?}"
    );
    for beat in [2, 3] {
        assert!(c.contains(&(beat, "innovator".into())), "{c:?}");
        assert!(c.contains(&(beat, "moderator".into())), "{c:?}");
    }
    // Two bought beats, both the innovator's; the passes cost nothing.
    assert_eq!(
        spent(&ev),
        vec![
            ("innovator".to_owned(), SpendOn::Beat, 2),
            ("innovator".to_owned(), SpendOn::Beat, 2),
        ]
    );
    // Each charge follows its persona's turn.spoken immediately.
    let mut seen = 0;
    for (i, e) in ev.iter().enumerate() {
        if let EventKind::WealthSpent(_) = &e.body {
            let before = &ev[i - 1];
            assert!(
                matches!(&before.body, EventKind::TurnSpoken(t) if t.persona_id.as_str() == "innovator" && !t.text.is_empty()),
                "{}",
                before.body.name()
            );
            seen += 1;
        }
    }
    assert_eq!(seen, 2);
    // Video-desk ran dry in beat 1 and is announced once.
    let floor: Vec<Value> = ev
        .iter()
        .filter(|e| e.body.name() == "floor.spent")
        .map(payload)
        .collect();
    let want = |p: &str| json!({"persona_id": p, "day": 1});
    assert!(floor.contains(&want("video-desk")), "{floor:?}");
    assert_eq!(
        floor.iter().filter(|f| **f == want("video-desk")).count(),
        1
    );
    // Moderator passed in a bought beat, and passing is free.
    assert_eq!(count(&ev, "turn.passed"), 2);
    assert_eq!(balance(&h, "innovator"), 8);
    assert_eq!(balance(&h, "moderator"), 24);
    assert_eq!(balance(&h, "video-desk"), 0);
    assert_eq!(treasury(&h), 4);
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn prices_follow_the_rule() {
    let h = Harness::new("wealth_prices_rule");
    let cfg = cfg(3, 1);
    let mut engine = start(&h, &cfg, "wealth_prices_beat", Arc::new(NoSearch));
    // The same economy with a beat price of 0 (as a passed patch leaves it).
    let (from, mut value) = engine
        .store
        .lock()
        .current_rule(&engine.room_id, "economy")
        .unwrap()
        .unwrap();
    value["beat"] = json!(0);
    let body = EventKind::RuleApplied(room_core::kinds::RuleApplied {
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
    });
    engine
        .append(engine.event(room_core::event::Actor::system("test"), body))
        .unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    // Free beats cost nothing, and a penniless persona is still called.
    assert!(spent(&ev).is_empty(), "{:?}", spent(&ev));
    assert!(called(&ev).contains(&(2, "video-desk".into())));
    assert_eq!(count(&ev, "floor.spent"), 0);
    assert_eq!(treasury(&h), 0);
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn extra_note_bought() {
    let h = Harness::new("wealth_prices_note");
    let cfg = cfg(1, 0);
    let mut engine = start(&h, &cfg, "wealth_prices_note", Arc::new(NoSearch));
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let r: Vec<ToolOutcome> = results(&ev, "note_commons")
        .into_iter()
        .map(|(o, _)| o)
        .collect();
    use ToolOutcome::{Clamped, Ok};
    // Innovator: three notes, the fourth clamped. Moderator (0 coins):
    // its first note, then the second clamped.
    assert_eq!(r, vec![Ok, Ok, Ok, Clamped, Ok, Clamped]);
    assert_eq!(count(&ev, "commons.noted"), 4);
    let s = spent(&ev);
    assert_eq!(
        s,
        vec![
            ("innovator".to_owned(), SpendOn::Note, 1),
            ("innovator".to_owned(), SpendOn::Note, 1),
        ]
    );
    // Each charge follows its note and names it.
    for (i, e) in ev.iter().enumerate() {
        if let EventKind::WealthSpent(sp) = &e.body {
            let EventKind::CommonsNoted(n) = &ev[i - 1].body else {
                panic!("a note charge follows {}", ev[i - 1].body.name());
            };
            assert_eq!(sp.ref_id.as_deref(), Some(n.note_id.as_str()));
        }
    }
    assert_eq!(balance(&h, "innovator"), 12 + 12 - 2);
    assert_eq!(balance(&h, "moderator"), 0);
    assert_eq!(treasury(&h), 2);
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn search_and_letter_priced() {
    let h = Harness::new("wealth_prices_search");
    let cfg = cfg(1, 0);
    let search: Arc<dyn WebSearch> = Arc::new(
        FakeSearch::from_fixture(&room_e2e::fixture_path("action_queue.search.json")).unwrap(),
    );
    let mut engine = start(&h, &cfg, "wealth_prices_search", search);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    // Searches: the innovator's is ok, the moderator's (2 coins) fails.
    let searches = results(&ev, "web_search");
    assert_eq!(searches.len(), 2);
    assert_eq!(searches[0].0, ToolOutcome::Ok);
    assert_eq!(searches[1].0, ToolOutcome::Failed);
    assert_eq!(
        searches[1].1["message"],
        "web_search costs 3 coins; you have 2"
    );
    // The refused search was never sent or reserved: only one priced result.
    let priced = ev
        .iter()
        .filter(|e| {
            matches!(&e.body, EventKind::ToolResult(r) if r.tool == "web_search")
                && e.cost.is_some()
        })
        .count();
    assert_eq!(priced, 1);
    // Letters: one queued, the second refused before the gateway.
    let letters = results(&ev, "contact_user");
    assert_eq!(letters.len(), 2);
    assert_eq!(letters[0].0, ToolOutcome::Queued);
    assert_eq!(letters[1].0, ToolOutcome::Failed);
    assert_eq!(
        letters[1].1["message"],
        "contact_user costs 5 coins; you have 4"
    );
    assert_eq!(count(&ev, "action.requested"), 1);
    assert_eq!(count(&ev, "gateway.denied") + count(&ev, "tool.denied"), 0);
    assert_eq!(
        spent(&ev),
        vec![
            ("innovator".to_owned(), SpendOn::WebSearch, 3),
            ("innovator".to_owned(), SpendOn::Email, 5),
        ]
    );
    // The letter's charge follows the queued action.
    let at = ev
        .iter()
        .position(|e| e.body.name() == "action.requested")
        .unwrap();
    assert!(matches!(&ev[at + 1].body, EventKind::WealthSpent(s) if s.on == SpendOn::Email));
    assert_eq!(balance(&h, "innovator"), 12 - 3 - 5);
    assert_eq!(balance(&h, "moderator"), 2);
    assert_eq!(treasury(&h), 8);
    finish(&h);
    h.assert_artifact(&room());
}

// v3 Task 3 fix round 1
/// A bought beat keeps its price: with 4 coins and no free beat the
/// innovator may spend only 2 on anything else, so its search is refused,
/// its words are charged and 2 coins are left.
#[tokio::test]
async fn bought_beat_reserves_its_price() {
    let h = Harness::new("wealth_prices_reserve");
    let cfg = cfg(2, 1);
    let search: Arc<dyn WebSearch> = Arc::new(
        FakeSearch::from_fixture(&room_e2e::fixture_path("action_queue.search.json")).unwrap(),
    );
    let mut engine = start(&h, &cfg, "wealth_prices_reserve", search);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let searches = results(&ev, "web_search");
    assert_eq!(searches.len(), 1);
    assert_eq!(searches[0].0, ToolOutcome::Failed);
    assert_eq!(
        searches[0].1["message"],
        "web_search costs 3 coins; you have 2"
    );
    let mine: Vec<(SpendOn, u32)> = spent(&ev)
        .into_iter()
        .filter(|(by, _, _)| by == "innovator")
        .map(|(_, on, n)| (on, n))
        .collect();
    assert_eq!(mine, vec![(SpendOn::Beat, 2)]);
    assert_eq!(balance(&h, "innovator"), 2);
    finish(&h);
    h.assert_artifact(&room());
}
