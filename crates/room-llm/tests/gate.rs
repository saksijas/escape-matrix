//! v1 Task 2 (design v1 §5.1, D25, D34): the shared budget gate.
//!
//! Several rooms share one `room.db` and one weekly budget. Every call
//! reserves its estimate first (`budget.reserved`), in one step that sums
//! settled spend plus open reservations and compares the result with every
//! cap; the call itself runs outside the store lock; `budget.settled`
//! closes the reservation.
//!
//! Ways it can fail, each covered below:
//! - Two rooms reserve at the same instant and both pass, overshooting the
//!   week (the sum and the append are not one atomic step).
//! - An open reservation (a crash between `budget.reserved` and
//!   `budget.settled`) is forgotten after a restart, so the caps
//!   under-count; or settling it on resume drops it from the spend, or
//!   settles it twice.
//! - The per-room day cap counts another room's spend, or not this room's.
//! - A clamp that waiting can free is reported as a permanent wall, or a
//!   call whose estimate alone is over a cap is reported as one to wait out.
//! - The store lock is held across the network call, so two rooms can never
//!   have calls in flight at once (or the router future is not `Send`).
//! - A settled call is counted twice (reservation plus its cost).

use std::sync::Arc;
use std::time::Duration;

use room_core::config::{Caps, ModelRef};
use room_core::event::Actor;
use room_core::id::{PersonaId, RoomId, SeqIdGen, SessionId};
use room_core::json::Finite;
use room_core::kinds::{BudgetScope, EventKind};
use room_core::search::BoxFuture;
use room_core::time::{FakeClock, Timestamp};
use room_llm::*;
use room_store::{SharedStore, Store};
use room_tools::KillSwitch;
use tempfile::TempDir;

fn start() -> Timestamp {
    Timestamp::parse_rfc3339("2026-11-05T19:00:00Z").unwrap()
}

fn caps(week: f64) -> GateCaps {
    GateCaps {
        weekly_usd_cap: week,
        usd_per_day: week,
        usd_per_room_day: week,
        room_soft_usd_per_day: week,
        split: false,
    }
}

fn usd(x: f64) -> Finite {
    Finite::new(x).unwrap()
}

fn open(dir: &TempDir, clock: &Arc<FakeClock>) -> SharedStore {
    open_with(dir, clock, Arc::new(SeqIdGen::new()))
}

/// A restarted process continues the id sequence (ids are ULIDs in
/// production).
fn open_with(dir: &TempDir, clock: &Arc<FakeClock>, ids: Arc<SeqIdGen>) -> SharedStore {
    let store = Store::open(dir.path().join("room.db"), clock.clone(), ids).unwrap();
    SharedStore::new(store)
}

fn ctx(room: &str) -> CallContext {
    CallContext {
        actor: Actor::persona("skeptic", 1),
        session_id: Some(SessionId::new(room)),
        group_id: None,
        turn_id: None,
        caused_by: None,
        persona: Some(PersonaId::new("skeptic")),
        day: 1,
        round: 1,
        slot: 0,
        kind: CallKind::Turn,
    }
}

fn kinds_of(store: &SharedStore, kind: &str) -> usize {
    let s = store.lock();
    s.events(None)
        .unwrap()
        .iter()
        .filter(|e| e.body.name() == kind)
        .count()
}

// Review Focus 1: $0.03 left in the week, two rooms reserve $0.02 each at
// the same instant: exactly one reserves, the other is clamped (and waits,
// D22: the clamp is not permanent), never both.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_rooms_cannot_overshoot_the_week() {
    for _ in 0..25 {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(FakeClock::new(start(), 10));
        let store = open(&dir, &clock);
        let gate = BudgetGate::new(store.clone(), caps(1.0));
        // $0.97 already spent this week by a third room.
        let spent = gate.reserve(&ctx("room-c"), usd(0.97)).unwrap();
        gate.settle(spent, Some(usd(0.97))).unwrap();

        let go = Arc::new(tokio::sync::Barrier::new(2));
        let race = |room: &'static str| {
            let (gate, go) = (gate.clone(), go.clone());
            tokio::spawn(async move {
                go.wait().await;
                gate.reserve(&ctx(room), usd(0.02))
            })
        };
        let (a, b) = (race("room-a"), race("room-b"));
        let results = [a.await.unwrap(), b.await.unwrap()];
        let ok = results.iter().filter(|r| r.is_ok()).count();
        assert_eq!(ok, 1, "{results:?}");
        let clamp = results
            .iter()
            .find_map(|r| match r {
                Err(GateError::Clamped(c)) => Some(c.clone()),
                _ => None,
            })
            .expect("the loser is clamped");
        assert_eq!(clamp.scope, BudgetScope::Week);
        assert!(!clamp.permanent, "a week clamp frees with time");
        assert!(clamp.attempted > clamp.limit);
        // Two reservations (the third room's and the winner's), one clamp.
        assert_eq!(kinds_of(&store, "budget.reserved"), 2);
        assert_eq!(kinds_of(&store, "budget.clamped"), 1);
        assert_eq!(kinds_of(&store, "budget.settled"), 1);
    }
}

// Review Focus 2: a crash between `budget.reserved` and `budget.settled`.
#[test]
fn open_reservation_counts_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(FakeClock::new(start(), 10));
    let ids = Arc::new(SeqIdGen::new());
    {
        let store = open_with(&dir, &clock, ids.clone());
        let gate = BudgetGate::new(store, caps(1.0));
        // The process dies with the call in flight: never settled.
        let _in_flight = gate.reserve(&ctx("room-a"), usd(0.5)).unwrap();
    }
    let store = open_with(&dir, &clock, ids);
    let gate = BudgetGate::new(store.clone(), caps(1.0));
    // The open $0.50 counts as spent, for every room.
    let err = gate.reserve(&ctx("room-b"), usd(0.75)).unwrap_err();
    assert!(
        matches!(&err, GateError::Clamped(c) if c.scope == BudgetScope::Week && !c.permanent),
        "{err:?}"
    );
    assert_eq!(
        gate.cap_room(&RoomId::new("room-b"), 0.75).unwrap(),
        CapRoom::Wait {
            scope: BudgetScope::Week,
            counter: room_core::kinds::BudgetCounter::Usd
        }
    );

    // On resume the room settles it at its estimate, flagged estimated,
    // with the estimate as the envelope cost: it stays spent.
    let settled = gate.settle_open(&RoomId::new("room-a")).unwrap();
    assert_eq!(settled.len(), 1);
    let e = &settled[0];
    let EventKind::BudgetSettled(s) = &e.body else {
        panic!("{e:?}")
    };
    assert_eq!(s.usd.get(), 0.5);
    assert!(s.estimated);
    let cost = e.cost.as_ref().expect("the settle carries the spend");
    assert_eq!(cost.usd.get(), 0.5);
    assert!(cost.estimated);
    assert_eq!(e.session_id, Some(SessionId::new("room-a")));
    // Still spent: $0.75 more does not fit, $0.50 does.
    assert!(gate.reserve(&ctx("room-b"), usd(0.75)).is_err());
    let r = gate.reserve(&ctx("room-b"), usd(0.5)).unwrap();
    gate.settle(r, None).unwrap();
    // Settled once only.
    assert!(gate.settle_open(&RoomId::new("room-a")).unwrap().is_empty());

    // Replay equals the live tables (reservation rows included).
    let s = store.lock();
    let rebuilt = room_store::rebuild(&s.events(None).unwrap(), None).unwrap();
    assert_eq!(s.dump().unwrap(), rebuilt.dump().unwrap());
}

#[test]
fn room_day_cap_counts_only_its_room() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(FakeClock::new(start(), 10));
    let store = open(&dir, &clock);
    let gate = BudgetGate::new(
        store,
        GateCaps {
            weekly_usd_cap: 10.0,
            usd_per_day: 10.0,
            usd_per_room_day: 1.0,
            room_soft_usd_per_day: 0.5,
            split: false,
        },
    );
    // Room A fills its soft cap; the next call waits (not permanent).
    let r = gate.reserve(&ctx("room-a"), usd(0.5)).unwrap();
    gate.settle(r, Some(usd(0.5))).unwrap();
    let err = gate.reserve(&ctx("room-a"), usd(0.1)).unwrap_err();
    assert!(
        matches!(&err, GateError::Clamped(c)
            if c.scope == BudgetScope::DaySoft && !c.permanent && c.room == RoomId::new("room-a")),
        "{err:?}"
    );
    // Room B is untouched by A's spend.
    let r = gate.reserve(&ctx("room-b"), usd(0.5)).unwrap();
    gate.settle(r, Some(usd(0.4))).unwrap();
    // An estimate over the soft cap by itself: no wait frees it.
    let err = gate.reserve(&ctx("room-b"), usd(0.6)).unwrap_err();
    assert!(
        matches!(&err, GateError::Clamped(c) if c.scope == BudgetScope::DaySoft && c.permanent),
        "{err:?}"
    );
    assert!(matches!(
        gate.cap_room(&RoomId::new("room-b"), 0.6).unwrap(),
        CapRoom::Never {
            scope: BudgetScope::DaySoft,
            ..
        }
    ));
    // The window frees after 24 h.
    clock.advance_millis(24 * 3_600_000 + 1);
    assert_eq!(
        gate.cap_room(&RoomId::new("room-a"), 0.5).unwrap(),
        CapRoom::Fits
    );
}

/// Waits until two requests are in flight at once, then answers both from
/// the mock: proves the router sends outside the store lock.
struct BothAtOnce {
    mock: MockTransport,
    go: tokio::sync::Barrier,
}

impl HttpTransport for BothAtOnce {
    fn send<'a>(
        &'a self,
        key: &'a CallKey,
        req: &'a HttpRequest,
    ) -> BoxFuture<'a, Result<HttpResponse, TransportError>> {
        Box::pin(async move {
            self.go.wait().await;
            self.mock.send(key, req).await
        })
    }
}

const FIXTURE: &str = r#"{"chat": [
  {"persona": "skeptic", "day": 1, "round": 1, "slot": 0, "kind": "turn",
   "text": "One.", "usage": {"input": 100, "cached": 0, "output": 10}},
  {"persona": "skeptic", "day": 1, "round": 1, "slot": 0, "kind": "turn",
   "text": "Two.", "usage": {"input": 100, "cached": 0, "output": 10}}
]}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_rooms_have_calls_in_flight_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(FakeClock::new(start(), 10));
    let store = open(&dir, &clock);
    let gate = BudgetGate::new(store.clone(), caps(75.0));
    let transport = Arc::new(BothAtOnce {
        mock: MockTransport::from_fixture_json(FIXTURE).unwrap(),
        go: tokio::sync::Barrier::new(2),
    });
    let prices = PriceTable::from_json(
        r#"{"models": [{"provider": "mock", "model": "mock-1", "input_per_mtok": 1.0,
            "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false}]}"#,
    )
    .unwrap();
    let router = Arc::new(Router::new(
        RouterConfig {
            caps: Caps {
                weekly_usd_cap: 75.0,
                usd_per_day: 12.0,
                usd_per_room_day: 5.0,
                max_tokens_per_call: 256,
                search_calls_per_hour: 20,
                search_calls_per_month: None,
            },
            roles: [(
                "persona".to_owned(),
                ModelRef {
                    provider: "mock".into(),
                    model: "mock-1".into(),
                    reasoning: None,
                },
            )]
            .into(),
            embeddings: None,
            kill: Arc::new(KillSwitch::new(dir.path().join("KILL"))),
        },
        prices,
        [(
            "mock".to_owned(),
            Backend {
                adapter: Arc::new(OpenAiCompatible),
                transport,
                base_url: "mock://gate".into(),
                key: None,
            },
        )]
        .into(),
    ));
    let request = || ChatRequest {
        system: "You are Skeptic.".into(),
        messages: vec![Message {
            role: Role::User,
            content: "Speak.".into(),
        }],
        tools: vec![],
        max_tokens: 64,
        temperature: None,
        tool_choice: None,
    };
    let call = |room: &'static str| {
        let (router, gate, req) = (router.clone(), gate.clone(), request());
        tokio::spawn(async move { router.chat(&gate, &ctx(room), "persona", req).await })
    };
    let (a, b) = (call("room-a"), call("room-b"));
    let both = tokio::time::timeout(Duration::from_secs(10), async {
        (a.await.unwrap(), b.await.unwrap())
    })
    .await
    .expect("the second call never went out while the first was in flight");
    both.0.unwrap();
    both.1.unwrap();

    // Each call: reserved before its request, settled with its response.
    let s = store.lock();
    let ev = s.events(None).unwrap();
    for room in ["room-a", "room-b"] {
        let mine: Vec<&str> = ev
            .iter()
            .filter(|e| e.session_id == Some(SessionId::new(room)))
            .map(|e| e.body.name())
            .collect();
        assert_eq!(
            mine,
            [
                "budget.reserved",
                "model.request",
                "model.response",
                "budget.settled"
            ],
            "{room}"
        );
    }
    // The settle carries no cost of its own: the response does.
    for e in &ev {
        match &e.body {
            EventKind::BudgetSettled(st) => {
                assert!(e.cost.is_none());
                assert!(!st.estimated);
            }
            EventKind::ModelResponse(_) => assert!(e.cost.is_some()),
            _ => {}
        }
    }
    let spent: f64 = s
        .conn()
        .query_row("SELECT SUM(usd) FROM events", [], |r| r.get(0))
        .unwrap();
    let settled: f64 = s
        .conn()
        .query_row("SELECT SUM(usd) FROM budget_settlements", [], |r| r.get(0))
        .unwrap();
    assert!((spent - settled).abs() < 1e-12, "{spent} vs {settled}");
}

// Fix round 1: `reserve` and `cap_room` share one permanence rule. With
// the week nearly full (time frees it) and the estimate above the room's
// soft cap by itself (nothing frees it), both say the room is walled for
// good on `day_soft`, never "wait for the week".
#[test]
fn a_permanent_cap_wins_over_a_full_week() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(FakeClock::new(start(), 10));
    let store = open(&dir, &clock);
    let gate = BudgetGate::new(
        store,
        GateCaps {
            weekly_usd_cap: 1.0,
            usd_per_day: 1.0,
            usd_per_room_day: 1.0,
            room_soft_usd_per_day: 0.1,
            split: false,
        },
    );
    let spent = gate.reserve(&ctx("room-c"), usd(0.1)).unwrap();
    gate.settle(spent, Some(usd(0.1))).unwrap();
    let r = gate.reserve(&ctx("room-d"), usd(0.1)).unwrap();
    gate.settle(r, Some(usd(0.1))).unwrap();
    let r = gate.reserve(&ctx("room-e"), usd(0.1)).unwrap();
    gate.settle(r, Some(usd(0.1))).unwrap();
    let r = gate.reserve(&ctx("room-f"), usd(0.1)).unwrap();
    gate.settle(r, Some(usd(0.1))).unwrap();
    let r = gate.reserve(&ctx("room-g"), usd(0.1)).unwrap();
    gate.settle(r, Some(usd(0.1))).unwrap();
    // $0.50 of the $1 week spent; the next estimate ($0.6) overflows the
    // week (frees with time) and is over room-a's $0.1 soft cap by itself.
    let err = gate.reserve(&ctx("room-a"), usd(0.6)).unwrap_err();
    let GateError::Clamped(c) = &err else {
        panic!("{err:?}")
    };
    assert_eq!(
        (c.scope, c.permanent),
        (BudgetScope::DaySoft, true),
        "{c:?}"
    );
    let room = gate.cap_room(&RoomId::new("room-a"), 0.6).unwrap();
    assert!(
        matches!(
            room,
            CapRoom::Never {
                scope: BudgetScope::DaySoft,
                ..
            }
        ),
        "{room:?}"
    );
    // The same for a room with spend of its own.
    let err = gate.reserve(&ctx("room-c"), usd(0.6)).unwrap_err();
    assert!(
        matches!(&err, GateError::Clamped(c) if c.scope == BudgetScope::DaySoft && c.permanent),
        "{err:?}"
    );
}
