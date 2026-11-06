//! Run-harness checkpoint *ten-round session shape* (plan Task 7; design
//! §5.2, §5.3).
//!
//! Ways it can fail, each covered below:
//! - The day does not run all ten rounds, or `day.ended` is not stamped
//!   with the last round.
//! - Challenge turns land on the wrong rounds, more or fewer than five, or
//!   are not aimed at the previous speaker.
//! - A living persona ends the day with fewer than 3 or more than 5
//!   reflection memories.
//! - A turn injects more than `k = 8` retrieved memories, records access
//!   rows outside `turn.requested` → `model.request`, or its
//!   `injected_memory_ids` disagree with its access rows.
//! - Live projections differ from their replay.

use std::collections::BTreeMap;
use std::sync::Arc;

use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::EventKind;
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::retrieval::K;

const ROOM: &str = "room-ten-round-day";

#[tokio::test]
async fn ten_round_day() {
    let h = Harness::new("ten_round_day");
    // Rich seed memories, so every turn has something to retrieve.
    let cfg = room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 10\n[social]\nseed_memories = \"rich\"\n",
    );
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("ten_round_day")), kill.clone(), None);
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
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
    .unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev: Vec<Event> = h.store.session_events(&SessionId::new(ROOM)).unwrap();

    let ended = ev
        .iter()
        .find(|e| matches!(e.body, EventKind::DayEnded(_)))
        .unwrap();
    assert_eq!(ended.round, Some(10));

    // Challenge turns: rounds 2, 4, 6, 8, 10, each aimed at the speaker
    // just before it.
    let mut last_speaker: Option<String> = None;
    let mut challenges = vec![];
    for e in &ev {
        match &e.body {
            EventKind::TurnRequested(t) if t.challenge => {
                let target = t.reason.strip_prefix("chair: challenge ").unwrap();
                assert_eq!(Some(target), last_speaker.as_deref());
                assert_ne!(t.persona_id.as_str(), target);
                challenges.push(e.round.unwrap());
            }
            EventKind::TurnSpoken(t) => last_speaker = Some(t.persona_id.to_string()),
            _ => {}
        }
    }
    assert_eq!(challenges, [2, 4, 6, 8, 10]);

    // Every living persona: 3–5 reflection-phase memories (day 1).
    let living = h.store.living_personas(&RoomId::new(ROOM)).unwrap();
    assert_eq!(living.len(), 4);
    for p in &living {
        let n = ev
            .iter()
            .filter(|e| {
                matches!(&e.body, EventKind::MemoryWritten(m)
                    if m.persona_id == p.persona_id && m.day == 1)
            })
            .count();
        assert!((3..=5).contains(&n), "{}: {n}", p.persona_id);
    }

    // Access rows: per turn at most k retrieved memories plus one
    // relationship memory per other persona, all between turn.requested
    // and the turn's model.request, matching injected_memory_ids.
    let mut per_turn: BTreeMap<String, Vec<(u64, String)>> = BTreeMap::new();
    for e in &ev {
        if let EventKind::MemoryAccessed(a) = &e.body {
            per_turn
                .entry(e.turn_id.as_ref().unwrap().to_string())
                .or_default()
                .push((e.seq, a.memory_id.to_string()));
        }
    }
    let mut turns = 0;
    for e in &ev {
        let EventKind::TurnSpoken(t) = &e.body else {
            continue;
        };
        turns += 1;
        let turn = e.turn_id.as_ref().unwrap();
        let rows = per_turn.remove(turn.as_str()).unwrap_or_default();
        assert!(!rows.is_empty(), "rich seeds give every turn a memory");
        assert!(
            rows.len() < K + living.len(),
            "k retrieved + one blurb per other"
        );
        let ids: Vec<String> = rows.iter().map(|(_, m)| m.clone()).collect();
        let injected: Vec<String> = t
            .injected_memory_ids
            .iter()
            .map(|m| m.to_string())
            .collect();
        assert_eq!(ids, injected);
        let requested = ev
            .iter()
            .find(|x| {
                x.turn_id.as_ref() == Some(turn) && matches!(x.body, EventKind::TurnRequested(_))
            })
            .unwrap()
            .seq;
        let request = ev
            .iter()
            .find(|x| {
                x.turn_id.as_ref() == Some(turn) && matches!(x.body, EventKind::ModelRequest(_))
            })
            .unwrap();
        for (seq, _) in &rows {
            assert!(requested < *seq && *seq < request.seq);
        }
        let EventKind::ModelRequest(r) = &request.body else {
            unreachable!()
        };
        let user = r.body["messages"][1]["content"].as_str().unwrap();
        let remembered = user
            .split("What you remember:\n")
            .nth(1)
            .map(|rest| rest.lines().take_while(|l| l.starts_with("- [")).count())
            .unwrap_or(0);
        assert!((1..=K).contains(&remembered), "{remembered}");
    }
    assert!(
        per_turn.is_empty(),
        "every access row belongs to a spoken turn"
    );
    // 10 rounds × 4 seats + 5 challenge turns.
    assert_eq!(turns, 45);

    drop(engine);
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

// Final review I2 (ruling D40): the rolling day summary. With
// CONTEXT_TURNS = 6 recent turns, a speaker late in a ten-round day would
// otherwise never see what was said in the first rounds.
//
// Ways it can fail, each covered below:
// - The summary is never built (the prompt has no "Today so far").
// - It repeats turns already shown as recent turns, or shows another
//   day's turns, or is out of order.
// - A multi-line turn fakes extra summary lines.
// - The live projections and their replay differ.
#[tokio::test]
async fn a_late_turn_sees_the_first_round_in_the_day_summary() {
    let h = Harness::new("day_summary");
    let cfg = room_e2e::mock_config("[world]\npopulation = 3\nrounds_per_day = 10\n");
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("day_summary")), kill.clone(), None);
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM_SUMMARY),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    let ev: Vec<Event> = h
        .store
        .session_events(&SessionId::new(ROOM_SUMMARY))
        .unwrap();
    // Turn prompts (user message) in order, with their day and round.
    let prompts: Vec<(u32, u32, String)> = ev
        .iter()
        .filter(|e| e.turn_id.is_some())
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => Some((
                e.day.unwrap(),
                e.round.unwrap(),
                r.body["messages"]
                    .as_array()
                    .and_then(|m| m.iter().rev().find(|x| x["role"] == "user"))
                    .and_then(|m| m["content"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
            )),
            _ => None,
        })
        .collect();
    let first_speaker = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::TurnSpoken(t) => Some(t.persona_id.to_string()),
            _ => None,
        })
        .unwrap();
    let line =
        format!("- round 1, {first_speaker}: The first word of the day: lanterns. A second line.");
    // The first turns of day 1 have nothing earlier than their recent turns.
    assert!(!prompts[0].2.contains("Today so far"), "{}", prompts[0].2);
    // The last turn of day 1 sees round 1 in the summary, once, on one line.
    let last_day1 = prompts.iter().rev().find(|p| p.0 == 1).unwrap();
    assert_eq!(last_day1.1, 10);
    let user = &last_day1.2;
    let summary = user
        .split("\nToday so far:\n")
        .nth(1)
        .and_then(|s| s.split("\n\nRecent turns:").next())
        .unwrap_or_else(|| panic!("no day summary in {user}"));
    assert!(summary.starts_with(&line), "{summary}");
    assert_eq!(summary.matches("lanterns").count(), 1, "{summary}");
    assert!(
        summary.lines().all(|l| l.starts_with("- round ")),
        "{summary}"
    );
    let rounds: Vec<u32> = summary
        .lines()
        .map(|l| {
            l.trim_start_matches("- round ")
                .split(',')
                .next()
                .unwrap()
                .parse()
                .unwrap()
        })
        .collect();
    assert!(rounds.windows(2).all(|w| w[0] <= w[1]), "{rounds:?}");
    // Recent turns are not repeated: summary + recent = every turn so far.
    let day1_turns = ev
        .iter()
        .filter(|e| e.day == Some(1) && matches!(e.body, EventKind::TurnSpoken(_)))
        .count();
    let recent = user.split("\nRecent turns:\n").nth(1).unwrap();
    let recent_n = recent.lines().take_while(|l| l.starts_with("- ")).count();
    assert_eq!(summary.lines().count() + recent_n, day1_turns - 1);
    // Day 2's first turn sees no day-1 line.
    let first_day2 = prompts.iter().find(|p| p.0 == 2).unwrap();
    assert!(!first_day2.2.contains("Today so far"), "{}", first_day2.2);
    drop(engine);
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM_SUMMARY));
}

const ROOM_SUMMARY: &str = "room-day-summary";
