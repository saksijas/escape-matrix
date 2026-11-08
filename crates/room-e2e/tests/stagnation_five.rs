//! Stagnation after 5 days, not 3 (Mustafa 2026-11-07).
//!
//! A newborn could be judged on its third day alive; one bonded child was
//! retired at 3 days old. New rooms are seeded with `stagnation.days` 5,
//! and a live room whose `stagnation` rule says `days: 3` gets one system
//! `rule.applied` to 5 at its next start or resume.
//!
//! Ways it can fail, each covered below:
//! - A room on `days: 3` is not switched, is switched twice, or the switch
//!   is not a recorded system `rule.applied` with its version, `via` and
//!   reason (`stagnation_switches_to_five_days_once`).
//! - The switch drops a field the room voted, e.g. `memory_novelty_lt`
//!   0.5 (`voted_stagnation_keeps_other_fields`).
//! - A room that votes `days` back to 3 after the switch is switched again
//!   (`voted_back_to_three_is_kept`).
//! - The `stagnation_days` scalar does not follow the window.
//! - A new room nominates a persona with fewer than five vitality days
//!   (`persona_not_nominated_before_day_five`).
//! - Live projections differ from their replay.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use room_core::event::{Actor, By, ByKind, Event, Provenance, read_jsonl};
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{EventKind, RuleApplied};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use serde_json::Value;

/// The v1 fixture room (made by v1 code, `stagnation` still v0's 3 days).
const V1_ROOM: &str = "room-v1";
const REASON: &str = "5 days instead of 3, Mustafa 2026-11-07";
/// The v1 room after the v2 switch (V-R12) and this one.
const FIVE: &str = r#"{"days":5,"memory_novelty_lt":1.0,"rewrite_delta_lt":0.05}"#;

fn v1_copy(dir: &Path) -> PathBuf {
    let from = room_e2e::fixture_path("v1_day_one");
    let path = dir.join("v1.db");
    std::fs::copy(from.join("room.db"), &path).unwrap();
    path
}

fn v1_events() -> Vec<Event> {
    let from = room_e2e::fixture_path("v1_day_one");
    read_jsonl(&std::fs::read(from.join("events.jsonl")).unwrap()).unwrap()
}

fn resume_v1(h: &Harness) -> Engine {
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(room_e2e::V1_FIXTURE_KNOBS));
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("upgrade_v1")), kill.clone(), None);
    Engine::resume(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(V1_ROOM),
    )
    .unwrap()
}

fn rule(h: &Harness, name: &str) -> (u32, String) {
    let (v, value) = h
        .store
        .current_rule(&RoomId::new(V1_ROOM), name)
        .unwrap()
        .unwrap();
    (v, value.to_string())
}

/// Every `rule.applied` of `stagnation` after the first `after` events:
/// `(from, to, value, actor, via, reason)`.
type Applied = (Option<u32>, u32, String, String, String, String);

fn applied(h: &Harness, after: usize, name: &str) -> Vec<Applied> {
    h.store
        .session_events(&SessionId::new(V1_ROOM))
        .unwrap()
        .into_iter()
        .skip(after)
        .filter_map(|e| match &e.body {
            EventKind::RuleApplied(r) if r.rule == name => Some((
                r.from_version,
                r.to_version,
                r.value.to_string(),
                format!("{:?}/{}", e.actor.kind, e.actor.id).to_lowercase(),
                r.provenance.by.via.clone(),
                r.provenance.reason.clone(),
            )),
            _ => None,
        })
        .collect()
}

fn by_test() -> Provenance {
    Provenance {
        by: By {
            kind: ByKind::System,
            id: "test".into(),
            via: "test".into(),
        },
        reason: "test".into(),
        evidence: vec![],
    }
}

/// Writes `stagnation = value` as the next version, as a vote would.
fn vote(h: &mut Harness, value: &str) {
    let (from, _) = rule(h, "stagnation");
    let body = EventKind::RuleApplied(RuleApplied {
        rule: "stagnation".into(),
        from_version: Some(from),
        to_version: from + 1,
        value: serde_json::from_str(value).unwrap(),
        provenance: by_test(),
    });
    let new = h
        .store
        .new_event(Actor::system("test"), body)
        .session(SessionId::new(V1_ROOM));
    h.store.append(new).unwrap();
}

#[tokio::test]
async fn stagnation_switches_to_five_days_once() {
    // A new room is seeded with 5 days, in both window rules.
    let cfg = room_e2e::mock_config("");
    let seeds = cfg.knobs.sandbox_rule_seeds();
    let seed = |r: &str| seeds.iter().find(|(n, _)| n == r).unwrap().1.clone();
    assert_eq!(seed("stagnation")["days"], 5);
    assert_eq!(seed("stagnation_days"), Value::from(5));

    let src = tempfile::tempdir().unwrap();
    let events = v1_events();
    let n = events.len();
    let h = Harness::migrated("stagnation_five", &v1_copy(src.path()), &events);
    assert_eq!(rule(&h, "stagnation").0, 1);
    let mut engine = resume_v1(&h);
    // v2's switch (V-R12) makes it v2, then this one v3.
    assert_eq!(rule(&h, "stagnation"), (3, FIVE.to_owned()));
    let sw = applied(&h, n, "stagnation");
    assert_eq!(sw.len(), 2, "{sw:?}");
    assert_eq!(
        sw[1],
        (
            Some(2),
            3,
            FIVE.to_owned(),
            "system/rules".to_owned(),
            "stagnation_5_days".to_owned(),
            REASON.to_owned()
        )
    );
    // The scalar follows the window.
    assert_eq!(rule(&h, "stagnation_days").1, "5");
    // A day runs on it, and a later resume writes nothing more.
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let before = h.store.session_events(&SessionId::new(V1_ROOM)).unwrap();
    drop(resume_v1(&h));
    assert_eq!(applied(&h, n, "stagnation").len(), 2);
    let after = h.store.session_events(&SessionId::new(V1_ROOM)).unwrap();
    assert!(
        !after[before.len()..]
            .iter()
            .any(|e| matches!(e.body, EventKind::RuleApplied(_))),
        "a second resume applies no rule"
    );
    // The v1 log is an untouched prefix.
    assert_eq!(&after[..n], &events[..]);
    h.assert_artifact(&RoomId::new(V1_ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn voted_stagnation_keeps_other_fields() {
    let src = tempfile::tempdir().unwrap();
    let events = v1_events();
    let n = events.len();
    let mut h = Harness::migrated("stagnation_five_voted", &v1_copy(src.path()), &events);
    // The room voted novelty to 0.5 (so v2's switch leaves it alone).
    vote(
        &mut h,
        r#"{"days":3,"memory_novelty_lt":0.5,"rewrite_delta_lt":0.05}"#,
    );
    drop(resume_v1(&h));
    drop(resume_v1(&h));
    let five = r#"{"days":5,"memory_novelty_lt":0.5,"rewrite_delta_lt":0.05}"#;
    assert_eq!(rule(&h, "stagnation"), (3, five.to_owned()));
    let sw = applied(&h, n, "stagnation");
    assert_eq!(sw.len(), 2, "the vote, then the switch: {sw:?}");
    assert_eq!((sw[1].0, sw[1].1), (Some(2), 3));
    assert_eq!(sw[1].4, "stagnation_5_days");
    h.assert_replay_equal();
}

#[tokio::test]
async fn voted_back_to_three_is_kept() {
    let src = tempfile::tempdir().unwrap();
    let events = v1_events();
    let n = events.len();
    let mut h = Harness::migrated("stagnation_five_back", &v1_copy(src.path()), &events);
    drop(resume_v1(&h));
    assert_eq!(rule(&h, "stagnation"), (3, FIVE.to_owned()));
    let three = r#"{"days":3,"memory_novelty_lt":1.0,"rewrite_delta_lt":0.05}"#;
    vote(&mut h, three);
    drop(resume_v1(&h));
    drop(resume_v1(&h));
    assert_eq!(rule(&h, "stagnation"), (4, three.to_owned()));
    let sw = applied(&h, n, "stagnation");
    let ours: Vec<_> = sw.iter().filter(|s| s.4 == "stagnation_5_days").collect();
    assert_eq!(ours.len(), 1, "{sw:?}");
    h.assert_replay_equal();
}

#[tokio::test]
async fn persona_not_nominated_before_day_five() {
    const ROOM: &str = "room-five-days";
    let h = Harness::new("stagnation_five_days");
    // The default window; nobody ever rewrites (ten_round_day's mock).
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n",
    ));
    let kill = h.kill_switch();
    let mock = Arc::new(h.mock_without_judge("ten_round_day"));
    let router = room_e2e::mock_router(&cfg, mock, kill.clone(), None);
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
    let nominated = |h: &Harness| -> Vec<u32> {
        h.store
            .session_events(&SessionId::new(ROOM))
            .unwrap()
            .into_iter()
            .filter(|e| matches!(e.body, EventKind::StagnationNominated(_)))
            .map(|e| e.day.unwrap_or(0))
            .collect()
    };
    // A persona has no vitality on its birth day, so the five-day window
    // of a day-1 persona is days 2..=6: not nominated on days 1..=5 (under
    // 3 days it was nominated on day 4), and first on day 6.
    for _ in 0..5 {
        assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    }
    assert!(nominated(&h).is_empty(), "nominated before five days");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let days = nominated(&h);
    assert!(!days.is_empty(), "nobody rewrote in 5 days");
    assert!(days.iter().all(|d| *d == 6), "{days:?}");
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}
