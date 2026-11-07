//! Run-harness checkpoint *moderator turn-taking and votes* (plan Task 6;
//! design §5.2, §5.7, §5.11).
//!
//! Ways it can fail, each covered below:
//! - Rules are not seeded as `rule.applied` v1 from the knobs at start, or
//!   the prompt's rules table is not the current rules.
//! - The chair order is wrong: the moderator is not last, the challenge
//!   turn is on the wrong round, after the moderator, or not aimed at the
//!   last speaker; the order is not reproducible from the seed.
//! - A `propose_rule` does not open a vote, or the persona never learns the
//!   vote id; the others are never shown the open vote.
//! - A vote never closes, closes before everyone has had a turn, counts a
//!   missing ballot as anything but an abstention, or passes without
//!   `yes > living / 2`; a passed patch is not a new rule version with the
//!   proposer's provenance.
//! - A patch outside its rule's schema, or a rule off the list, opens a vote
//!   instead of `rule.rejected` with a plain reason; a ballot for a vote
//!   that is not open is counted.
//! - A long persona-controlled string is echoed whole into the next prompt.
//! - A run is not bounded by `max_days` (the wildcard fixture never runs
//!   out), a budget pause calls the router again, or a room with fewer than
//!   two living personas keeps running.
//! - Under `FakeClock` a day waits `min_day_seconds` of real time.
//! - Fix round 1: a vote closes at day end instead of spanning the day
//!   boundary (D10); a chair patch names a persona that is not living or a
//!   huge id (D11); the rules table prints an uncapped value; a pulled
//!   kill switch does not end the day as `Killed`.
//! - Live projections differ from their replay.

use std::sync::Arc;
use std::time::Instant;

use room_core::config::OuterConfig;
use room_core::event::{ByKind, Event};
use room_core::id::{PersonaId, RoomId};
use room_core::kinds::{EventKind, ToolOutcome};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, EngineError, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::rules;
use room_engine::turn::take_turn;
use room_llm::MockTransport;
use serde_json::{Value, json};

const ROOM: &str = "room-turn-taking";

fn start(h: &Harness, cfg: &OuterConfig, mock: Arc<MockTransport>) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, mock, kill.clone(), None);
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

fn events(h: &Harness) -> Vec<Event> {
    h.store
        .session_events(&room_core::id::SessionId::new(ROOM))
        .unwrap()
}

/// `(persona, round, slot, challenge)` of every spoken turn.
fn spoken(events: &[Event]) -> Vec<(String, u32, u32, bool)> {
    let mut challenge = std::collections::BTreeMap::new();
    let mut out = vec![];
    for e in events {
        match &e.body {
            EventKind::TurnRequested(t) => {
                challenge.insert(e.turn_id.clone(), t.challenge);
            }
            EventKind::TurnSpoken(t) => out.push((
                t.persona_id.to_string(),
                e.round.unwrap(),
                t.slot,
                challenge[&e.turn_id],
            )),
            _ => {}
        }
    }
    out
}

/// The user prompt of the `n`th model request.
fn user_prompt(events: &[Event], n: usize) -> String {
    events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                r.body["messages"][1]["content"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .nth(n)
        .unwrap()
}

fn system_prompt(events: &[Event], n: usize) -> String {
    events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                r.body["messages"][0]["content"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .nth(n)
        .unwrap()
}

#[tokio::test]
async fn turn_taking_votes() {
    let h = Harness::new("turn_taking_votes");
    let cfg = room_e2e::mock_config("[world]\npopulation = 3\nrounds_per_day = 2\n");
    let mock = Arc::new(h.mock("turn_taking_votes"));
    let mut engine = start(&h, &cfg, mock);
    let drawn = engine.cast[2].id.to_string();

    // Rules seeded at start: one rule.applied v1 per knob seed.
    let seeded: Vec<(String, Value)> = events(&h)
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::RuleApplied(r) => {
                assert_eq!(r.to_version, 1);
                assert_eq!(r.from_version, None);
                assert_eq!(r.provenance.by.kind, ByKind::System);
                assert_eq!(r.provenance.by.id, "config");
                assert_eq!(r.provenance.by.via, "seed");
                Some((r.rule.clone(), r.value.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(seeded, cfg.knobs.sandbox_rule_seeds());
    let rounds: u32 = rules::get(&engine.store.lock(), &engine.room_id, "rounds_per_day").unwrap();
    assert_eq!(rounds, 2);

    let started = Instant::now();
    let outcome = engine.run(Some(1)).await.unwrap();
    assert_eq!(outcome, DayOutcome::Completed);
    assert!(
        started.elapsed().as_secs() < 30,
        "FakeClock must skip min_day_seconds"
    );
    assert_eq!(engine.day, 2, "the next day is 2");
    let ev = events(&h);

    let (inn, m) = ("innovator".to_owned(), "moderator".to_owned());
    assert_eq!(
        spoken(&ev),
        [
            // v2.1 Task 7 (A12, A13): every seat once a beat, in seat
            // order; no challenge, no Moderator last.
            (inn.clone(), 1, 0, false),
            (m.clone(), 1, 1, false),
            (drawn.clone(), 1, 2, false),
            (inn.clone(), 2, 0, false),
            (m.clone(), 2, 1, false),
            (drawn.clone(), 2, 2, false),
        ]
    );

    // Vote lifecycle, in order.
    let vote_kinds: Vec<&str> = ev
        .iter()
        .map(|e| e.body.name())
        .filter(|n| n.starts_with("vote.") || n.starts_with("rule."))
        .collect();
    assert_eq!(
        &vote_kinds[rules::RULES.len()..],
        [
            "rule.proposed",
            "vote.called",
            "vote.cast",
            "vote.cast",
            "vote.closed",
            "rule.voted",
            "rule.applied"
        ]
    );
    for e in &ev {
        match &e.body {
            EventKind::VoteCalled(v) => {
                assert_eq!(v.vote_id.as_str(), "vote_0001");
                assert_eq!(v.rule.as_deref(), Some("rounds_per_day"));
                assert_eq!(v.proposer.as_str(), "innovator");
                assert!(!v.non_binding);
            }
            EventKind::VoteClosed(v) => {
                assert_eq!((v.yes, v.no, v.abstain, v.passed), (2, 0, 1, true));
                // v2.1 Task 7 (A15): closed after the first whole beat
                // after the call's: the end of beat 2.
                assert_eq!((e.round, e.day), (Some(2), Some(1)));
            }
            EventKind::RuleApplied(r) if r.to_version == 2 => {
                assert_eq!(r.rule, "rounds_per_day");
                assert_eq!(r.from_version, Some(1));
                assert_eq!(r.value, json!(3));
                assert_eq!(r.provenance.by.kind, ByKind::Persona);
                assert_eq!(r.provenance.by.id, "innovator");
                assert_eq!(r.provenance.by.via, "vote");
                assert_eq!(r.provenance.evidence, ["vote_0001"]);
            }
            _ => {}
        }
    }
    let rounds: u32 = rules::get(&engine.store.lock(), &engine.room_id, "rounds_per_day").unwrap();
    assert_eq!(rounds, 3);
    let current: (u32, Value) = h
        .store
        .current_rule(&engine.room_id, "rounds_per_day")
        .unwrap()
        .unwrap();
    assert_eq!(current, (2, json!(3)));

    // The proposer learned the vote id; the others saw the open vote.
    let result = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == "propose_rule" => Some(r.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(result.outcome, ToolOutcome::Ok);
    assert_eq!(result.result["vote_id"], "vote_0001");
    // v2.1 Task 7 (A13): the vote reaches the room in the next beat, not
    // within the beat it was called in.
    assert!(!user_prompt(&ev, 1).contains("Open votes ("));
    let beat2 = user_prompt(&ev, 4);
    assert!(beat2.contains("Open votes ("), "{beat2}");
    assert!(beat2.contains("vote_0001"), "{beat2}");
    // Day 1 prompts show v1; it closes after beat 2, so day 2 shows v2.
    assert!(system_prompt(&ev, 0).contains("- rounds_per_day (v1): 2"));
    assert!(system_prompt(&ev, 5).contains("- rounds_per_day (v1): 2"));

    // day.started / day.ended bracket the day.
    let days: Vec<&str> = ev
        .iter()
        .map(|e| e.body.name())
        .filter(|n| n.starts_with("day."))
        .collect();
    assert_eq!(days, ["day.started", "day.ended"]);

    drop(engine);
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}

#[tokio::test]
async fn patch_outside_schema_rejected() {
    let h = Harness::new("patch_outside_schema");
    let cfg = room_e2e::mock_config("[world]\npopulation = 3\nrounds_per_day = 2\n");
    let mut engine = start(&h, &cfg, Arc::new(h.mock("turn_taking_votes")));
    let innovator = PersonaId::new("innovator");
    engine.day = 5;
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &innovator); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 0).await.unwrap();
    let ev = events(&h);

    let rejected: Vec<(String, String)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::RuleRejected(r) => Some((r.rule.clone(), r.reason.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(rejected.len(), 5, "{rejected:?}");
    assert_eq!(rejected[0].0, "trust_decay");
    assert!(rejected[0].1.contains("`trust_decay`"), "{}", rejected[0].1);
    assert_eq!(rejected[1].0, "rounds_per_day");
    assert_eq!(rejected[2].0, "chair");
    assert!(rejected[3].1.contains("patch"), "{}", rejected[3].1);
    assert!(rejected[4].0.len() > 600, "the record keeps the whole name");
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::VoteCalled(_) | EventKind::VoteCast(_))),
        "a rejected patch opened a vote or a bad ballot counted"
    );
    let outcomes: Vec<(String, ToolOutcome)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) => Some((r.tool.clone(), r.outcome)),
            _ => None,
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            ("propose_rule", ToolOutcome::Failed),
            ("propose_rule", ToolOutcome::Failed),
            ("propose_rule", ToolOutcome::Failed),
            ("propose_rule", ToolOutcome::Failed),
            ("vote", ToolOutcome::Failed),
            ("propose_rule", ToolOutcome::Failed),
        ]
        .map(|(t, o)| (t.to_owned(), o))
    );

    // Next turn: the reasons reach the persona, each capped.
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &innovator); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 1).await.unwrap();
    let ev = events(&h);
    let user = user_prompt(&ev, 1);
    assert!(user.contains("`trust_decay`"), "{user}");
    assert!(user.contains("vote_9999"), "{user}");
    assert!(
        !user.contains(&"abcdefghij".repeat(60)),
        "a long rule name was echoed whole"
    );
    for line in user.lines() {
        assert!(line.chars().count() <= 600, "uncapped line: {}", line.len());
    }
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn run_is_bounded_by_max_days() {
    let h = Harness::new("run_bounded");
    let cfg = room_e2e::mock_config("[world]\npopulation = 2\nrounds_per_day = 1\n");
    let mut engine = start(&h, &cfg, Arc::new(h.mock("persona_speech")));
    let outcome = engine.run(Some(2)).await.unwrap();
    assert_eq!(outcome, DayOutcome::Completed);
    assert_eq!(engine.day, 3);
    let ev = events(&h);
    let ended: Vec<u32> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::DayEnded(d) => Some(d.day),
            _ => None,
        })
        .collect();
    assert_eq!(ended, [1, 2]);
    // Day 1 round 1: innovator then moderator (no challenge on round 1).
    assert_eq!(spoken(&ev).len(), 4);
    // v0 Task 7 fix round 1: the fixture's reflect entry is valid, so each
    // persona writes 3 memories a day and no reflection fails.
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::ReflectionFailed(_)))
    );
    let memories = ev
        .iter()
        .filter(|e| matches!(e.body, EventKind::MemoryWritten(_)))
        .count();
    assert_eq!(memories, 2 * 2 * 3);
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn budget_pause_latches() {
    let h = Harness::new("budget_pause_latches");
    // Room for a few calls, then the wall.
    let cfg = room_e2e::mock_config_capped(
        "[world]\npopulation = 2\ncost_pressure_usd_per_day = 0.008\n",
        0.008,
    );
    let mock = Arc::new(h.mock("persona_speech"));
    let mut engine = start(&h, &cfg, mock.clone());
    let outcome = engine.run(None).await.unwrap();
    assert_eq!(outcome, DayOutcome::Paused);
    let calls = mock.calls();
    assert!(calls >= 1, "the wall should allow a few calls first");
    let before = events(&h).len();
    let clamped = |ev: &[Event]| {
        ev.iter()
            .filter(|e| matches!(e.body, EventKind::BudgetClamped(_)))
            .count()
    };
    assert_eq!(clamped(&events(&h)), 1);

    // Paused stays paused: no router call, no new event.
    assert_eq!(engine.run(None).await.unwrap(), DayOutcome::Paused);
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &PersonaId::new("innovator")); // v3 Task 8
    let err = take_turn(&mut engine, &tt_seat, 0).await.unwrap_err();
    assert!(matches!(err, EngineError::Paused { .. }), "{err:?}");
    assert_eq!(mock.calls(), calls);
    assert_eq!(events(&h).len(), before);
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn fewer_than_two_living_collapses() {
    let h = Harness::new("collapse");
    let cfg = room_e2e::mock_config("[world]\npopulation = 1\n[social]\ninnovator_fixed = false\n");
    let mock = Arc::new(h.mock("persona_speech"));
    let mut engine = start(&h, &cfg, mock.clone());
    assert_eq!(engine.run(Some(3)).await.unwrap(), DayOutcome::Collapsed);
    assert_eq!(mock.calls(), 0);
    let ev = events(&h);
    let collapsed: Vec<u32> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::RoomCollapsed(c) => Some(c.living),
            _ => None,
        })
        .collect();
    assert_eq!(collapsed, [1]);
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::DayStarted(_)))
    );
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn vote_spans_day_boundary() {
    let h = Harness::new("vote_spans_day");
    let cfg = room_e2e::mock_config("[world]\npopulation = 3\nrounds_per_day = 2\n");
    let mut engine = start(&h, &cfg, Arc::new(h.mock("turn_taking_votes")));
    // Fixture days 3–4: the moderator proposes in the last slot of day 3.
    engine.day = 3;
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    let called = ev
        .iter()
        .find(|e| matches!(e.body, EventKind::VoteCalled(_)))
        .unwrap();
    assert_eq!((called.day, called.round), (Some(3), Some(2)));
    let casts: Vec<(Option<u32>, String)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::VoteCast(c) => Some((e.day, c.voter.to_string())),
            _ => None,
        })
        .collect();
    assert_eq!(casts.len(), 2, "{casts:?}");
    assert!(casts.iter().all(|(d, _)| *d == Some(4)));
    let closed: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::VoteClosed(v) => Some((e.day, e.round, (v.yes, v.no, v.abstain, v.passed))),
            _ => None,
        })
        .collect();
    // Open across day 3's end; closed in day 4 after the moderator's turn.
    assert_eq!(closed, [(Some(4), Some(1), (2, 0, 1, true))]);
    let rate: f64 = rules::get(&engine.store.lock(), &engine.room_id, "mutation_rate").unwrap();
    assert_eq!(rate, 0.1);
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn chair_patch_is_refused() {
    let h = Harness::new("chair_patch_living");
    let cfg = room_e2e::mock_config("[world]\npopulation = 3\nrounds_per_day = 2\n");
    let mut engine = start(&h, &cfg, Arc::new(h.mock("turn_taking_votes")));
    engine.day = 6;
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &PersonaId::new("innovator")); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 0).await.unwrap();
    let ev = events(&h);
    let rejected: Vec<String> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::RuleRejected(r) => Some(r.reason.clone()),
            _ => None,
        })
        .collect();
    // v2.1 Task 7 (A12): the chair is retired; no patch to it is a rule.
    assert_eq!(rejected.len(), 2, "{rejected:?}");
    for r in &rejected {
        assert!(r.contains("`chair` is not a rule"), "{r}");
    }
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::VoteCalled(_)))
    );
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn rules_table_lines_are_capped() {
    use room_core::event::{Actor, By, Provenance};
    use room_core::kinds::RuleApplied;
    let h = Harness::new("rules_table_capped");
    let cfg = room_e2e::mock_config("[world]\npopulation = 3\n");
    let mut engine = start(&h, &cfg, Arc::new(h.mock("turn_taking_votes")));
    // A value no vote can produce, written straight to the log.
    let huge = "x".repeat(5000);
    let body = EventKind::RuleApplied(RuleApplied {
        rule: "birth".into(), // v2.1 Task 7: was `chair`
        from_version: Some(1),
        to_version: 2,
        value: json!({"child": huge, "clone": 0.0, "immigrant": 0.0}),
        provenance: Provenance {
            by: By {
                kind: ByKind::System,
                id: "test".into(),
                via: "test".into(),
            },
            reason: "test".into(),
            evidence: vec![],
        },
    });
    engine
        .append(engine.event(Actor::system("test"), body))
        .unwrap();
    let table = rules::prompt_table(&engine.store.lock(), &engine.room_id).unwrap();
    assert!(table.contains("- birth (v2): "), "{table}");
    for line in table.lines() {
        assert!(
            line.chars().count() <= room_engine::prompt::ECHO_CAP + 1,
            "uncapped rules line: {} chars",
            line.chars().count()
        );
    }
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn kill_switch_ends_the_day_as_killed() {
    let h = Harness::new("day_killed");
    let cfg = room_e2e::mock_config("[world]\npopulation = 2\n");
    let mock = Arc::new(h.mock("persona_speech"));
    let mut engine = start(&h, &cfg, mock.clone());
    engine.kill.pull().unwrap();
    assert_eq!(engine.run(Some(3)).await.unwrap(), DayOutcome::Killed);
    assert_eq!(mock.calls(), 0);
    // Killed stays killed: no second kill.pulled, no day.
    assert_eq!(engine.run(None).await.unwrap(), DayOutcome::Killed);
    let ev = events(&h);
    let pulled = ev
        .iter()
        .filter(|e| matches!(e.body, EventKind::KillPulled(_)))
        .count();
    assert_eq!(pulled, 1);
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::DayStarted(_)))
    );
    drop(engine);
    h.assert_replay_equal();
}
