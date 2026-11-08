//! v1 Task 3 (design v1 §5.1, D24, D34): several rooms in one process.
//! `room run` plans up to `world.room_cap` rooms (`room_1`, `room_2`, …),
//! builds one engine per room over one store, one budget gate (from the
//! outer config), one router and one kill switch, and runs each as its own
//! tokio task.
//!
//! Ways it can fail, each covered below:
//! - The rooms run one after the other instead of side by side (their
//!   events do not interleave), or the interleaving is not deterministic.
//! - Two rooms seat the same cast (the per-room draw ignores the index),
//!   or a room lacks the fixed Moderator or Innovator.
//! - One room's rows leak into another's projections, so a room's
//!   `events.jsonl` (or its export) no longer replays to its own rows.
//! - Global `seq` order breaks under interleaved appends.
//! - A collapsed room stops the others, or is not recorded `room.ended`.
//! - Stop-all stops only one room, or a room calls the model after it.
//! - The exit verdict over mixed endings picks a code a restart could
//!   "fix" (it must not restart around a kill, a park or an all-collapse).
//! - Engines built for one store enforce different shared caps (Task 2
//!   finding m7): every engine must hold the same gate.
//! - The plan starts more than `room_cap` rooms, restarts an ended room,
//!   or does not continue an existing one.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::read_jsonl;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::EventKind;
use room_e2e::Harness;
use room_engine::day::{DayOutcome, Wait};
use room_engine::engine::{Engine, Resumer, RoomSetup};
use room_engine::personas::{INNOVATOR_ID, MODERATOR_ID, load_seeds, room_rng_seed};
use room_engine::rooms::{Plan, RoomEnd, Stop, plan_rooms, run_rooms, verdict};
use room_llm::{BudgetGate, GateCaps, MockTransport, Router};
use room_tools::KillSwitch;

const HOUR: i64 = 3_600_000;
const BASE_SEED: u64 = 7;

/// Five personas, one round a day, no day floor; `room_cap` is the
/// default (3, ruling R7).
fn cfg(extra_world: &str) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config(&format!(
        "[world]\nrounds_per_day = 1\nmin_day_seconds = 0\n{extra_world}\
         [persona]\nmutation_rate = 0.0\n"
    )))
}

/// What one process shares across its rooms.
struct Shared {
    gate: BudgetGate,
    router: Arc<Router>,
    kill: Arc<KillSwitch>,
}

fn shared(h: &Harness, cfg: &OuterConfig) -> Shared {
    let kill = h.kill_switch();
    let mock: Arc<MockTransport> = Arc::new(h.mock("persona_speech"));
    Shared {
        gate: BudgetGate::new(h.shared_store(), GateCaps::of(cfg)),
        router: Arc::new(room_e2e::mock_router(cfg, mock, kill.clone(), None)),
        kill,
    }
}

/// Starts or continues every planned room, as `room run` does.
fn open(s: &Shared, cfg: &OuterConfig, plan: &[Plan]) -> Vec<Engine> {
    plan.iter()
        .filter_map(|p| match p {
            Plan::Start { room, index } => Some(
                Engine::start_with_gate(
                    s.gate.clone(),
                    cfg,
                    s.router.clone(),
                    Arc::new(room_e2e::NoSearch),
                    s.kill.clone(),
                    RoomSetup {
                        room_id: room.clone(),
                        rng_seed: room_rng_seed(BASE_SEED, *index),
                        seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
                        nudge: None,
                    },
                )
                .unwrap(),
            ),
            Plan::Continue(room) => Some(
                Engine::resume_with_gate(
                    s.gate.clone(),
                    cfg,
                    s.router.clone(),
                    Arc::new(room_e2e::NoSearch),
                    s.kill.clone(),
                    room.clone(),
                    Resumer::Restart,
                )
                .unwrap(),
            ),
            Plan::Ended { .. } | Plan::Found { .. } => None, // v3 Task 9: no founding here
        })
        .collect()
}

/// A wait that advances the fake clock an hour (no real sleep).
fn hour(h: &Harness) -> impl Fn(&RoomId, Wait) -> std::future::Ready<()> + Clone + 'static {
    let clock = h.clock.clone();
    move |_, _| {
        clock.advance_millis(HOUR);
        std::future::ready(())
    }
}

fn ids(n: u32) -> Vec<RoomId> {
    (1..=n).map(|i| RoomId::new(format!("room_{i}"))).collect()
}

fn cast(h: &Harness, room: &RoomId) -> Vec<String> {
    let row = h.store.room_row(room).unwrap().expect("room row");
    row.seating.iter().map(|p| p.as_str().to_owned()).collect()
}

fn kinds(h: &Harness, room: &RoomId) -> Vec<&'static str> {
    h.store
        .session_events(&SessionId::new(room.as_str()))
        .unwrap()
        .iter()
        .map(|e| e.body.name())
        .collect()
}

fn outcomes(ends: &[RoomEnd]) -> Vec<(String, DayOutcome)> {
    ends.iter()
        .map(|e| {
            let o = e.outcome.as_ref().unwrap_or_else(|err| panic!("{err}"));
            (e.room_id.as_str().to_owned(), *o)
        })
        .collect()
}

#[tokio::test]
async fn three_rooms_run_independently() {
    let h = Harness::new("three_rooms");
    let cfg = cfg("");
    assert_eq!(cfg.knobs.world.room_cap, 3, "R7: the default is 3 rooms");
    let s = shared(&h, &cfg);
    let plan = plan_rooms(&h.store, cfg.knobs.world.room_cap, &[]).unwrap();
    assert_eq!(
        plan,
        ids(3)
            .into_iter()
            .zip(1..)
            .map(|(room, index)| Plan::Start { room, index })
            .collect::<Vec<_>>()
    );
    let engines = open(&s, &cfg, &plan);
    // m7: every engine holds the one gate (one store, one set of shared
    // caps), built from the outer config.
    for e in &engines {
        assert!(e.gate.store().same(s.gate.store()));
        assert_eq!(e.gate.caps(), s.gate.caps());
    }
    let ends = run_rooms(engines, Some(3), hour(&h), None).await;
    assert_eq!(
        outcomes(&ends),
        ids(3)
            .iter()
            .map(|r| (r.as_str().to_owned(), DayOutcome::Completed))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        verdict(ends.iter().map(RoomEnd::stop)),
        Some(Stop::Completed)
    );
    drop(ends);
    drop(s);

    let casts: Vec<Vec<String>> = ids(3).iter().map(|r| cast(&h, r)).collect();
    for c in &casts {
        assert_eq!(c.len(), 5, "{c:?}");
        assert!(c.iter().any(|p| p == MODERATOR_ID), "{c:?}");
        assert!(c.iter().any(|p| p == INNOVATOR_ID), "{c:?}");
    }
    assert_ne!(casts[0], casts[1]);
    assert_ne!(casts[1], casts[2]);
    assert_ne!(casts[0], casts[2]);
    for room in ids(3) {
        let k = kinds(&h, &room);
        assert_eq!(k.iter().filter(|k| **k == "day.ended").count(), 3, "{room}");
        assert!(!k.contains(&"room.ended"), "{room}");
    }

    // Each room's export replays, alone, to exactly that room's rows.
    let out = h.dir.path().join("exports");
    let mut per_room = vec![];
    for room in ids(3) {
        let dir = out.join(room.as_str());
        room_engine::export::write_bundle(&h.store, &room, &dir).unwrap();
        let bytes = std::fs::read(dir.join("events.jsonl")).unwrap();
        let events = read_jsonl(&bytes).unwrap();
        assert!(
            events
                .iter()
                .all(|e| e.session_id.as_ref().map(|s| s.as_str()) == Some(room.as_str()))
        );
        per_room.push(events);
    }
    h.assert_rooms_replay_apart(&per_room);
    h.assert_replay_equal();
    h.assert_db_artifact();
}

#[tokio::test]
async fn room_events_interleave_in_seq_order() {
    let h = Harness::new("rooms_interleave");
    let cfg = cfg("population = 3\n");
    let s = shared(&h, &cfg);
    let plan = plan_rooms(&h.store, cfg.knobs.world.room_cap, &[]).unwrap();
    let ends = run_rooms(open(&s, &cfg, &plan), Some(2), hour(&h), None).await;
    assert_eq!(
        verdict(ends.iter().map(RoomEnd::stop)),
        Some(Stop::Completed)
    );
    drop((ends, s));

    let all = h.store.events(None).unwrap();
    assert!(
        all.windows(2).all(|w| w[0].seq < w[1].seq),
        "global seq order"
    );
    // Side by side: every room's first day starts before any room's last
    // day ends.
    let at = |room: &RoomId, kind: &str, last: bool| {
        let mut it = all.iter().filter(|e| {
            e.session_id.as_ref().map(|s| s.as_str()) == Some(room.as_str())
                && e.body.name() == kind
        });
        let e = if last { it.next_back() } else { it.next() };
        e.expect(kind).seq
    };
    let first_starts: Vec<u64> = ids(3).iter().map(|r| at(r, "day.started", false)).collect();
    let last_ends: Vec<u64> = ids(3).iter().map(|r| at(r, "day.ended", true)).collect();
    let latest_start = *first_starts.iter().max().unwrap();
    let earliest_end = *last_ends.iter().min().unwrap();
    assert!(
        latest_start < earliest_end,
        "rooms ran one after the other: first day.started {first_starts:?}, last day.ended {last_ends:?}"
    );
    // Day 2 of room_1 starts after day 1 of room_3 ended: the rooms take
    // turns day by day, deterministically.
    let day_of = |room: &RoomId, kind: &str, day: u32| {
        all.iter()
            .find(|e| {
                e.session_id.as_ref().map(|s| s.as_str()) == Some(room.as_str())
                    && e.body.name() == kind
                    && e.day == Some(day)
            })
            .expect(kind)
            .seq
    };
    let r = ids(3);
    assert!(day_of(&r[2], "day.ended", 1) < day_of(&r[0], "day.started", 2));
    for room in &r {
        let ev = h
            .store
            .session_events(&SessionId::new(room.as_str()))
            .unwrap();
        assert!(ev.windows(2).all(|w| w[0].seq < w[1].seq));
    }
    let per_room: Vec<_> = r
        .iter()
        .map(|room| {
            h.store
                .session_events(&SessionId::new(room.as_str()))
                .unwrap()
        })
        .collect();
    h.assert_rooms_replay_apart(&per_room);
    h.assert_replay_equal();
    h.assert_db_artifact();
}

#[tokio::test]
async fn one_collapse_leaves_the_others_running() {
    let h = Harness::new("one_collapse");
    let outer = cfg("population = 3\n");
    let s = shared(&h, &outer);
    // room_1's own knobs seat one living persona: it collapses before day
    // 1. The gate (shared caps) is the outer config's.
    let lonely = cfg("population = 1\n[social]\ninnovator_fixed = false\n");
    let plan = plan_rooms(&h.store, outer.knobs.world.room_cap, &[]).unwrap();
    let mut engines = open(&s, &lonely, &plan[..1]);
    engines.extend(open(&s, &outer, &plan[1..]));
    let ends = run_rooms(engines, Some(2), hour(&h), None).await;
    assert_eq!(
        outcomes(&ends),
        [
            ("room_1".to_owned(), DayOutcome::Collapsed),
            ("room_2".to_owned(), DayOutcome::Completed),
            ("room_3".to_owned(), DayOutcome::Completed),
        ]
    );
    assert_eq!(
        ends.iter().map(RoomEnd::stop).collect::<Vec<_>>(),
        [Stop::Collapsed, Stop::Completed, Stop::Completed]
    );
    // Some rooms reached --days, one collapsed: 0 (a run limit).
    assert_eq!(
        verdict(ends.iter().map(RoomEnd::stop)),
        Some(Stop::Completed)
    );
    drop((ends, s));

    let r = ids(3);
    let k1 = kinds(&h, &r[0]);
    assert!(k1.ends_with(&["room.collapsed", "room.ended"]), "{k1:?}");
    let ended = h
        .store
        .session_events(&SessionId::new("room_1"))
        .unwrap()
        .into_iter()
        .find(|e| e.body.name() == "room.ended")
        .unwrap();
    let EventKind::RoomEnded(body) = &ended.body else {
        unreachable!()
    };
    assert_eq!(body.days, 0);
    for room in &r[1..] {
        let ev = h
            .store
            .session_events(&SessionId::new(room.as_str()))
            .unwrap();
        let days = ev.iter().filter(|e| e.body.name() == "day.ended").count();
        assert_eq!(days, 2, "{room}");
        assert!(
            ev.last().unwrap().seq > ended.seq,
            "{room} stopped with room_1"
        );
    }

    // A restart plans the ended room as ended, and continues the others.
    let plan = plan_rooms(&h.store, 3, &[]).unwrap();
    assert_eq!(
        plan,
        [
            Plan::Ended { room: r[0].clone() },
            Plan::Continue(r[1].clone()),
            Plan::Continue(r[2].clone()),
        ]
    );
    h.assert_replay_equal();
    h.assert_db_artifact();
}

#[tokio::test]
async fn stop_all_stops_every_room() {
    let h = Harness::new("stop_all_rooms");
    // Every room opens an intervention window after day 1; the first wait
    // pulls stop-all (as `room stop-all` from another shell would).
    let cfg = cfg("population = 3\npause_every_days = 1\npause_timeout_hours = 2\n");
    let s = shared(&h, &cfg);
    let plan = plan_rooms(&h.store, cfg.knobs.world.room_cap, &[]).unwrap();
    let kill = s.kill.clone();
    let wait = move |_: &RoomId, _: Wait| {
        kill.pull().unwrap();
        std::future::ready(())
    };
    let ends = run_rooms(open(&s, &cfg, &plan), None, wait, None).await;
    assert_eq!(
        outcomes(&ends),
        ids(3)
            .iter()
            .map(|r| (r.as_str().to_owned(), DayOutcome::Killed))
            .collect::<Vec<_>>()
    );
    assert_eq!(verdict(ends.iter().map(RoomEnd::stop)), Some(Stop::Killed));
    drop((ends, s));
    for room in ids(3) {
        let ev = h
            .store
            .session_events(&SessionId::new(room.as_str()))
            .unwrap();
        let at = ev
            .iter()
            .position(|e| e.body.name() == "kill.pulled")
            .unwrap_or_else(|| panic!("{room} never saw stop-all"));
        assert_eq!(at, ev.len() - 1, "{room} went on after stop-all");
        assert_eq!(
            ev.iter().filter(|e| e.body.name() == "kill.pulled").count(),
            1
        );
    }
    h.assert_replay_equal();
    h.assert_db_artifact();
}

/// The plan: room ids, the cap, continuing, ended rooms, named rooms.
#[tokio::test]
async fn plan_starts_missing_rooms_up_to_the_cap() {
    let h = Harness::new("plan_rooms");
    // An empty DB, cap 2: room_1 and room_2.
    assert_eq!(
        plan_rooms(&h.store, 2, &[]).unwrap(),
        [
            Plan::Start {
                room: RoomId::new("room_1"),
                index: 1
            },
            Plan::Start {
                room: RoomId::new("room_2"),
                index: 2
            },
        ]
    );
    // Named rooms: exactly those.
    assert_eq!(
        plan_rooms(&h.store, 2, &[RoomId::new("north")]).unwrap(),
        [Plan::Start {
            room: RoomId::new("north"),
            index: 1
        }]
    );
    // More names than the cap: refused before anything is written.
    let err = plan_rooms(&h.store, 1, &[RoomId::new("north"), RoomId::new("south")]).unwrap_err();
    assert!(err.to_string().contains("world.room_cap"), "{err}");
    assert!(h.store.events(None).unwrap().is_empty());

    // One room exists (`north`): it continues, and the free slots get the
    // next free `room_<n>` (its index is its slot).
    let cfg = cfg("population = 3\n");
    let s = shared(&h, &cfg);
    let named = [RoomId::new("north")];
    let plan = plan_rooms(&h.store, 1, &named).unwrap();
    drop(open(&s, &cfg, &plan));
    assert_eq!(
        plan_rooms(&h.store, 3, &[]).unwrap(),
        [
            Plan::Continue(RoomId::new("north")),
            Plan::Start {
                room: RoomId::new("room_2"),
                index: 2
            },
            Plan::Start {
                room: RoomId::new("room_3"),
                index: 3
            },
        ]
    );
    // A cap lowered below the rooms held: every existing room continues,
    // none starts.
    assert_eq!(
        plan_rooms(&h.store, 1, &[]).unwrap(),
        [Plan::Continue(RoomId::new("north"))]
    );
}

/// The exit verdict over mixed endings (see `rooms::verdict`): stop-all
/// wins, then a failure (restartable), then "every room collapsed", then
/// a park; a run that hit only its --days limit (or collapses next to it)
/// is complete.
#[test]
fn verdict_over_mixed_endings() {
    use Stop::*;
    for (stops, want) in [
        (vec![], None),
        (vec![Completed], Some(Completed)),
        (vec![Collapsed], Some(Collapsed)),
        (vec![Collapsed, Collapsed], Some(Collapsed)),
        (vec![Collapsed, Completed], Some(Completed)),
        (vec![Collapsed, Parked], Some(Parked)),
        (vec![Parked, Completed], Some(Parked)),
        (vec![Parked, Parked], Some(Parked)),
        (vec![Failed, Parked, Collapsed], Some(Failed)),
        (vec![Killed, Failed, Parked], Some(Killed)),
        (vec![Collapsed, Killed], Some(Killed)),
    ] {
        assert_eq!(verdict(stops.clone()), want, "{stops:?}");
    }
}

// v1 Task 3 fix round 1 (R12: fail fast). Ways it can fail: the failed
// room's log says nothing; the other rooms run on (in production, with no
// --days, forever, so the process never exits for its restart); they stop
// with a kill instead of a clean wall; the verdict is not a failure; a
// restart does not continue every room.
#[tokio::test]
async fn one_failed_room_halts_the_others() {
    let h = Harness::new("one_room_fails");
    let cfg = cfg("population = 3\n");
    let s = shared(&h, &cfg);
    let plan = plan_rooms(&h.store, cfg.knobs.world.room_cap, &[]).unwrap();
    let mut engines = open(&s, &cfg, &plan);
    // room_1's provider refuses every day-2 call (HTTP 401: no retry).
    let broken: Arc<MockTransport> = Arc::new(h.mock("one_room_fails"));
    engines[0].router = Arc::new(room_e2e::mock_router(&cfg, broken, s.kill.clone(), None));
    let ends = run_rooms(engines, None, hour(&h), None).await;
    assert_eq!(
        ends.iter().map(RoomEnd::stop).collect::<Vec<_>>(),
        [Stop::Failed, Stop::Halted, Stop::Halted]
    );
    let err = ends[0].outcome.as_ref().unwrap_err().to_string();
    assert!(err.contains("401"), "{err}");
    assert_eq!(verdict(ends.iter().map(RoomEnd::stop)), Some(Stop::Failed));
    drop(ends);

    let r = ids(3);
    let paused = |room: &RoomId| -> String {
        let ev = h
            .store
            .session_events(&SessionId::new(room.as_str()))
            .unwrap();
        let last = ev.last().unwrap();
        let EventKind::RoomPaused(p) = &last.body else {
            panic!("{room} ends with {}", last.body.name())
        };
        assert_eq!(last.actor.kind, room_core::event::ActorKind::System);
        p.reason.clone()
    };
    let failed = paused(&r[0]);
    assert!(
        failed.starts_with("failed: ") && failed.contains("401"),
        "{failed}"
    );
    for room in &r[1..] {
        let halted = paused(room);
        assert!(halted.starts_with("halted: room room_1"), "{halted}");
        let k = kinds(&h, room);
        assert!(!k.contains(&"kill.pulled"), "a halt is not a kill");
        assert_eq!(k.iter().filter(|k| **k == "day.ended").count(), 1, "{room}");
    }
    assert!(!h.kill_switch().is_pulled());

    // The restart (a healthy provider): every room continues.
    let plan = plan_rooms(&h.store, 3, &[]).unwrap();
    assert_eq!(
        plan,
        r.iter().cloned().map(Plan::Continue).collect::<Vec<_>>()
    );
    let ends = run_rooms(open(&s, &cfg, &plan), Some(1), hour(&h), None).await;
    assert_eq!(
        verdict(ends.iter().map(RoomEnd::stop)),
        Some(Stop::Completed)
    );
    drop((ends, s));
    for room in &r {
        let k = kinds(&h, room);
        assert_eq!(k.iter().filter(|k| **k == "day.ended").count(), 2, "{room}");
    }
    h.assert_replay_equal();
    h.assert_db_artifact();
}
