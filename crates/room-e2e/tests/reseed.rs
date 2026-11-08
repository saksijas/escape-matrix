//! v3.1 Task 1: room.toml is the default, a room's vote is the override
//! (Mustafa 2026-11-08).
//!
//! At a room's resume, a rule the room never voted on (its current version
//! was written by the config seed) follows a room.toml knob that changed:
//! one `rule.applied` by `system/config` via `reseed`. A rule the room
//! voted on keeps the room's value.
//!
//! Ways it can fail, each covered below:
//! - A changed knob on an untouched rule is not reseeded, is reseeded
//!   twice, or the reseed is not a recorded `rule.applied` with versions,
//!   `by`, reason and evidence (`changed_knob_reseeds_once`).
//! - A rule the room voted on is overwritten by room.toml
//!   (`voted_rule_is_kept`).
//! - Unchanged knobs record something (`unchanged_knobs_record_nothing`).
//! - A second resume with the same knobs records again (idempotence, in
//!   `changed_knob_reseeds_once`).
//! - A reseeded rule is reseeded again when room.toml changes once more
//!   (`reseeded_rule_follows_the_next_change`).
//! - Live projections differ from their replay (every test).

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, By, ByKind, Event, Provenance};
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{EventKind, RuleApplied};
use room_e2e::{Harness, NoSearch};
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;

const ROOM: &str = "room-reseed";

fn cfg(knobs: &str) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config(knobs))
}

/// Day-1 knobs: population 3, so `population_max` defaults to 5.
const OLD: &str = "[world]\npopulation = 3\nrounds_per_day = 1\n";
/// The live room.toml after Mustafa raised the cap.
const NEW: &str = "[world]\npopulation = 3\nrounds_per_day = 1\npopulation_max = 10\n";

fn start(h: &Harness, knobs: &str) {
    let cfg = cfg(knobs);
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("ten_round_day")), kill.clone(), None);
    drop(
        Engine::start(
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
        .unwrap(),
    );
}

fn resume(h: &Harness, knobs: &str) {
    let cfg = cfg(knobs);
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("ten_round_day")), kill.clone(), None);
    drop(
        Engine::resume(
            h.open_store(),
            &cfg,
            router,
            Arc::new(NoSearch),
            kill,
            RoomId::new(ROOM),
        )
        .unwrap(),
    );
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn rule_applied(evs: &[Event]) -> Vec<RuleApplied> {
    evs.iter()
        .filter_map(|e| match &e.body {
            EventKind::RuleApplied(r) => Some(r.clone()),
            _ => None,
        })
        .collect()
}

fn rule(h: &Harness, name: &str) -> (u32, String) {
    let (v, value) = h
        .store
        .current_rule(&RoomId::new(ROOM), name)
        .unwrap()
        .unwrap();
    (v, value.to_string())
}

#[tokio::test]
async fn changed_knob_reseeds_once() {
    let h = Harness::new("reseed_changed_knob");
    start(&h, OLD);
    assert_eq!(rule(&h, "population_max"), (1, "5".to_owned()));
    let n = events(&h).len();
    resume(&h, NEW);
    let after = events(&h);
    let new = rule_applied(&after[n..]);
    assert_eq!(new.len(), 1, "{new:?}");
    let r = &new[0];
    assert_eq!(r.rule, "population_max");
    assert_eq!((r.from_version, r.to_version), (Some(1), 2));
    assert_eq!(r.value, serde_json::json!(10));
    assert_eq!(
        r.provenance.by,
        By {
            kind: ByKind::System,
            id: "config".into(),
            via: "reseed".into(),
        }
    );
    assert_eq!(
        r.provenance.reason,
        "room.toml changed: 5 → 10 (the room never voted on this rule)"
    );
    assert_eq!(r.provenance.evidence, vec!["room.toml".to_owned()]);
    assert_eq!(rule(&h, "population_max"), (2, "10".to_owned()));
    // A second resume with the same knobs records no rule.
    let m = after.len();
    resume(&h, NEW);
    assert!(rule_applied(&events(&h)[m..]).is_empty());
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn voted_rule_is_kept() {
    let mut h = Harness::new("reseed_voted_rule");
    start(&h, OLD);
    // The room voted population_max to 6.
    let body = EventKind::RuleApplied(RuleApplied {
        rule: "population_max".into(),
        from_version: Some(1),
        to_version: 2,
        value: serde_json::json!(6),
        provenance: Provenance {
            by: By {
                kind: ByKind::Persona,
                id: "p_test".into(),
                via: "vote".into(),
            },
            reason: "the room voted".into(),
            evidence: vec![],
        },
    });
    let new = h
        .store
        .new_event(Actor::system("test"), body)
        .session(SessionId::new(ROOM));
    h.store.append(new).unwrap();
    let n = events(&h).len();
    resume(&h, NEW);
    assert!(rule_applied(&events(&h)[n..]).is_empty());
    assert_eq!(rule(&h, "population_max"), (2, "6".to_owned()));
    h.assert_replay_equal();
}

#[tokio::test]
async fn unchanged_knobs_record_nothing() {
    let h = Harness::new("reseed_unchanged");
    start(&h, OLD);
    let n = events(&h).len();
    resume(&h, OLD);
    assert!(rule_applied(&events(&h)[n..]).is_empty());
    assert_eq!(rule(&h, "population_max"), (1, "5".to_owned()));
    h.assert_replay_equal();
}

#[tokio::test]
async fn reseeded_rule_follows_the_next_change() {
    let h = Harness::new("reseed_follows");
    start(&h, OLD);
    resume(&h, NEW);
    assert_eq!(rule(&h, "population_max"), (2, "10".to_owned()));
    // room.toml goes back: the rule follows, it was never voted on.
    resume(&h, OLD);
    assert_eq!(rule(&h, "population_max"), (3, "5".to_owned()));
    let all = rule_applied(&events(&h));
    let last = all.last().unwrap();
    assert_eq!(
        last.provenance.reason,
        "room.toml changed: 10 → 5 (the room never voted on this rule)"
    );
    h.assert_replay_equal();
}
