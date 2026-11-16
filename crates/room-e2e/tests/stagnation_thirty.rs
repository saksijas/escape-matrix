//! Stagnation after 30 days, not 5 (Mustafa 2026-11-16).
//!
//! The operator sets `[persona] stagnation_days = 30` in room.toml. New
//! rooms seed 30 from it. A live room whose `stagnation` rule says
//! `days: 5` (seeded, or the 2026-11-07 switch) gets one system
//! `rule.applied` to 30 at its next start or resume. With the knob at any
//! other value nothing happens, so every existing golden stays as it is.
//!
//! Ways it can fail, each covered below:
//! - A room on `days: 5` is not switched, is switched twice, or the switch
//!   is not a recorded system `rule.applied` with its version, `via` and
//!   reason (`stagnation_switches_to_thirty_days_once`).
//! - The switch fires without the knob at 30 (`no_switch_without_the_knob`).
//! - The switch drops a field the room voted, e.g. `memory_novelty_lt`
//!   0.5 (`voted_novelty_is_kept`).
//! - A room that voted another number of days is overridden
//!   (`voted_other_days_are_kept`).
//! - A room that votes back to 5 after the switch is switched again
//!   (`voted_back_to_five_is_kept`).
//! - The `stagnation_days` scalar does not follow the window.
//! - A new room is not seeded with 30.
//! - Live projections differ from their replay.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use room_core::event::{Actor, By, ByKind, Event, Provenance, read_jsonl};
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{EventKind, RuleApplied};
use room_e2e::{Harness, NoSearch};
use room_engine::engine::Engine;
use serde_json::Value;

const V1_ROOM: &str = "room-v1";
const REASON: &str = "30 days instead of 5, Mustafa 2026-11-16";
const VIA: &str = "stagnation_30_days";
const THIRTY: &str = r#"{"days":30,"memory_novelty_lt":1.0,"rewrite_delta_lt":0.05}"#;
const KNOB_30: &str = "[persona]\nstagnation_days = 30\n";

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

/// Resumes the v1 fixture room with the fixture knobs plus `extra`.
fn resume_v1(h: &Harness, extra: &str) -> Engine {
    let knobs = format!("{}{extra}", room_e2e::V1_FIXTURE_KNOBS);
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(&knobs));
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

/// `(from, to, value, actor, via, reason)` of a `rule.applied`.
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

fn ours(h: &Harness, after: usize) -> Vec<Applied> {
    applied(h, after, "stagnation")
        .into_iter()
        .filter(|a| a.4 == VIA)
        .collect()
}

/// Writes `stagnation = value` as the next version, as a vote would.
fn vote(h: &mut Harness, value: &str) {
    let (from, _) = rule(h, "stagnation");
    let body = EventKind::RuleApplied(RuleApplied {
        rule: "stagnation".into(),
        from_version: Some(from),
        to_version: from + 1,
        value: serde_json::from_str(value).unwrap(),
        provenance: Provenance {
            by: By {
                kind: ByKind::Persona,
                id: "skeptic".into(),
                via: "vote".into(),
            },
            reason: "test".into(),
            evidence: vec![],
        },
    });
    let new = h
        .store
        .new_event(Actor::system("test"), body)
        .session(SessionId::new(V1_ROOM));
    h.store.append(new).unwrap();
}

#[tokio::test]
async fn stagnation_switches_to_thirty_days_once() {
    // A new room is seeded with 30 days from the knob, in both window rules.
    let cfg = room_e2e::mock_config(KNOB_30);
    let seeds = cfg.knobs.sandbox_rule_seeds();
    let seed = |r: &str| seeds.iter().find(|(n, _)| n == r).unwrap().1.clone();
    assert_eq!(seed("stagnation")["days"], 30);
    assert_eq!(seed("stagnation_days"), Value::from(30));

    let src = tempfile::tempdir().unwrap();
    let events = v1_events();
    let n = events.len();
    let h = Harness::migrated("stagnation_thirty", &v1_copy(src.path()), &events);
    drop(resume_v1(&h, KNOB_30));
    // v2's switch (3, V-R12), the 5-day switch, then this one.
    assert_eq!(rule(&h, "stagnation"), (4, THIRTY.to_owned()));
    assert_eq!(
        ours(&h, n),
        vec![(
            Some(3),
            4,
            THIRTY.to_owned(),
            "system/rules".to_owned(),
            VIA.to_owned(),
            REASON.to_owned()
        )]
    );
    // The scalar follows the window.
    assert_eq!(rule(&h, "stagnation_days").1, "30");
    // A later resume writes no rule.
    let before = h.store.session_events(&SessionId::new(V1_ROOM)).unwrap();
    drop(resume_v1(&h, KNOB_30));
    let after = h.store.session_events(&SessionId::new(V1_ROOM)).unwrap();
    assert!(
        !after[before.len()..]
            .iter()
            .any(|e| matches!(e.body, EventKind::RuleApplied(_))),
        "a second resume applies no rule"
    );
    assert_eq!(&after[..n], &events[..]);
    h.assert_artifact(&RoomId::new(V1_ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn no_switch_without_the_knob() {
    let src = tempfile::tempdir().unwrap();
    let events = v1_events();
    let n = events.len();
    let h = Harness::migrated("stagnation_thirty_off", &v1_copy(src.path()), &events);
    drop(resume_v1(&h, ""));
    drop(resume_v1(&h, "[persona]\nstagnation_days = 12\n"));
    assert!(ours(&h, n).is_empty());
    assert!(!rule(&h, "stagnation").1.contains("\"days\":30"));
    h.assert_replay_equal();
}

#[tokio::test]
async fn voted_novelty_is_kept() {
    let src = tempfile::tempdir().unwrap();
    let events = v1_events();
    let n = events.len();
    let mut h = Harness::migrated("stagnation_thirty_novelty", &v1_copy(src.path()), &events);
    drop(resume_v1(&h, ""));
    vote(
        &mut h,
        r#"{"days":5,"memory_novelty_lt":0.5,"rewrite_delta_lt":0.05}"#,
    );
    drop(resume_v1(&h, KNOB_30));
    let thirty = r#"{"days":30,"memory_novelty_lt":0.5,"rewrite_delta_lt":0.05}"#;
    assert_eq!(rule(&h, "stagnation").1, thirty);
    assert_eq!(ours(&h, n).len(), 1);
    assert_eq!(rule(&h, "stagnation_days").1, "30");
    h.assert_replay_equal();
}

#[tokio::test]
async fn voted_other_days_are_kept() {
    let src = tempfile::tempdir().unwrap();
    let events = v1_events();
    let n = events.len();
    let mut h = Harness::migrated("stagnation_thirty_seven", &v1_copy(src.path()), &events);
    drop(resume_v1(&h, ""));
    let seven = r#"{"days":7,"memory_novelty_lt":1.0,"rewrite_delta_lt":0.05}"#;
    vote(&mut h, seven);
    drop(resume_v1(&h, KNOB_30));
    assert_eq!(rule(&h, "stagnation").1, seven);
    assert!(ours(&h, n).is_empty());
    h.assert_replay_equal();
}

#[tokio::test]
async fn voted_back_to_five_is_kept() {
    let src = tempfile::tempdir().unwrap();
    let events = v1_events();
    let n = events.len();
    let mut h = Harness::migrated("stagnation_thirty_back", &v1_copy(src.path()), &events);
    drop(resume_v1(&h, KNOB_30));
    assert_eq!(rule(&h, "stagnation").1, THIRTY);
    let five = r#"{"days":5,"memory_novelty_lt":1.0,"rewrite_delta_lt":0.05}"#;
    vote(&mut h, five);
    drop(resume_v1(&h, KNOB_30));
    drop(resume_v1(&h, KNOB_30));
    assert_eq!(rule(&h, "stagnation").1, five);
    assert_eq!(ours(&h, n).len(), 1);
    h.assert_replay_equal();
}
