//! Run-harness checkpoint *persona speech* (design §6 slice 1; retarget
//! Task 4): a room starts from the seeds and one persona speaks through
//! the mock.
//!
//! Ways it can fail, each covered below:
//! - `Engine::start` writes seed births without the room id (they would
//!   miss the room's `events.jsonl`), skips a cast member's birth, version,
//!   seat or seed memories, or seats someone other than the draw.
//! - `room.started.config` copies an API key value (it must come from the
//!   parsed config, which holds env var names only).
//! - The turn is not recorded as `turn.requested` → `model.request` →
//!   `model.response` → `turn.spoken`, the spoken text differs from the
//!   mock's, or the request headers carry the key.
//! - The kill switch is checked only by the router: a pulled switch must
//!   stop the turn before `turn.requested`, the mock is never called, and a
//!   second turn after the kill writes no second `kill.pulled`.
//! - A budget clamp does not pause the room.
//! - The default start (user decision 2026-11-06: philosophy only) writes
//!   a seed memory or a nudge; opt-in `rich` does not load each seed's
//!   three memories; a nudge does not land as the Moderator's `from_human`
//!   memory.
//! - The live projections and their replay differ.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{ActorKind, ByKind};
use room_core::id::{PersonaId, RoomId};
use room_core::kinds::{BirthKind, EventKind, MemoryKind, Mutation};
use room_e2e::{Harness, NoSearch};
use room_engine::engine::{Engine, EngineError, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::turn::take_turn;
use room_llm::{ApiKey, MockTransport};

const ROOM: &str = "room-persona-speech";
const FAKE_KEY: &str = "sk-fake-persona-speech-0123456789";

fn start(h: &Harness, cfg: &OuterConfig, mock: Arc<MockTransport>, nudge: Option<&str>) -> Engine {
    let kill = h.kill_switch();
    // The mock backend carries a key, so the test can prove it is redacted.
    let router = room_e2e::mock_router(cfg, mock, kill.clone(), Some(ApiKey::new(FAKE_KEY)));
    let seeds = load_seeds(&room_e2e::seeds_dir()).unwrap();
    Engine::start(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds,
            nudge: nudge.map(str::to_owned),
        },
    )
    .unwrap()
}

#[tokio::test]
async fn persona_speech() {
    let h = Harness::new("persona_speech");
    let cfg = room_e2e::mock_config("[world]\npopulation = 2\n");
    let mock = Arc::new(h.mock("persona_speech"));
    let mut engine = start(&h, &cfg, mock.clone(), None);

    let innovator = PersonaId::new("innovator");
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &innovator); // v3 Task 8
    let turn = take_turn(&mut engine, &tt_seat, 0).await.unwrap();
    assert_eq!(turn.text, "I am here.");
    assert_eq!(turn.persona_id, innovator);
    assert!(turn.tool_calls.is_empty());
    assert_eq!(mock.calls(), 1);

    let events = h.store.session_events(&engine.session_id()).unwrap();
    let all = h.store.events(None).unwrap();
    assert_eq!(events.len(), all.len(), "every event carries the room id");

    // room.started: the cast, the rules and the parsed config, no key value.
    let EventKind::RoomStarted(started) = &events[0].body else {
        panic!("first event: {:?}", events[0])
    };
    assert_eq!(started.rng_seed, 7);
    let seats: Vec<&str> = started
        .seating
        .iter()
        .map(|s| s.persona_id.as_str())
        .collect();
    assert_eq!(seats, ["innovator", "moderator"]);
    let config = started.config.to_string();
    assert!(config.contains(room_e2e::MOCK_KEY_ENV), "{config}");
    assert!(!config.contains(FAKE_KEY), "key value in room.started");
    assert_eq!(started.config["world"]["population"], 2);
    assert!(!started.rules.is_empty());

    // Per cast member: born, versioned v1, seated; defaults load no seed
    // memories and there is no nudge (autonomous start).
    for id in ["innovator", "moderator"] {
        let mine = |kind: &str| {
            events
                .iter()
                .filter(|e| e.body.name() == kind)
                .filter(|e| serde_json::to_value(&e.body).unwrap()["payload"]["persona_id"] == id)
                .count()
        };
        assert_eq!(mine("persona.born"), 1, "{id}");
        assert_eq!(mine("persona.versioned"), 1, "{id}");
        assert_eq!(mine("persona.seated"), 1, "{id}");
    }
    for kind in ["memory.written", "human.nudged"] {
        assert!(
            !names_of(&events).contains(&kind),
            "default start wrote {kind}"
        );
    }
    for e in &events {
        match &e.body {
            EventKind::PersonaBorn(b) => {
                assert_eq!((b.birth_kind, b.generation), (BirthKind::Seed, 0));
                // Ruling D5: tools are fixed at birth, from the seed.
                let seed = engine.cast.iter().find(|s| s.id == b.persona_id).unwrap();
                // v2.1 Task 2 (O-R4): plus the room's tools.
                assert_eq!(
                    b.tools_allowed,
                    room_tools::tools::with_room_tools(&seed.tools_allowed)
                );
            }
            EventKind::PersonaVersioned(v) => {
                assert_eq!((v.version, &v.mutation), (1, &Mutation::None));
                let p = &v.provenance;
                assert_eq!(
                    (p.by.kind, p.by.id.as_str(), p.by.via.as_str()),
                    (ByKind::System, "seed", "seed")
                );
                assert_eq!(p.reason, "seed");
                assert_eq!(
                    p.evidence,
                    [format!("seeds/personas/{}.json", v.persona_id)]
                );
                assert!(!v.philosophy.is_empty());
            }
            _ => {}
        }
    }

    // The turn: requested → (v1 Task 2: reserved) → request → response →
    // (settled) → spoken.
    let names = names_of(&events);
    let tail = &names[names.len() - 6..];
    assert_eq!(
        tail,
        [
            "turn.requested",
            "budget.reserved",
            "model.request",
            "model.response",
            "budget.settled",
            "turn.spoken"
        ]
    );
    assert_eq!(names.iter().filter(|n| **n == "turn.spoken").count(), 1);
    assert_eq!(names.iter().filter(|n| **n == "model.request").count(), 1);
    assert_eq!(names.iter().filter(|n| **n == "model.response").count(), 1);
    let EventKind::TurnSpoken(spoken) = &events.last().unwrap().body else {
        unreachable!()
    };
    assert_eq!(spoken.text, "I am here.");
    assert!(spoken.tool_call_ids.is_empty());
    assert_eq!(spoken.persona_id, innovator);
    assert_eq!(events.last().unwrap().actor.kind, ActorKind::Persona);
    let EventKind::ModelRequest(req) = &events[events.len() - 4].body else {
        unreachable!()
    };
    let headers = serde_json::to_string(&req.headers).unwrap();
    assert!(!headers.contains(FAKE_KEY), "{headers}");
    assert!(headers.contains("[redacted]"), "{headers}");
    let system = req.body["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("Innovator"), "{system}");
    let user = req.body["messages"][1]["content"].as_str().unwrap();
    assert!(user.contains("Nobody has spoken yet"), "{user}");
    let dump = h.store.dump().unwrap();
    assert!(!dump.contains(FAKE_KEY), "key value in the store");

    drop(engine);
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}

#[tokio::test]
async fn second_room_start_is_refused_and_writes_nothing() {
    let h = Harness::new("second_room_start");
    // v1 Task 3 (R7): the default cap is 3; this is D4 at a cap of 1.
    let cfg = room_e2e::mock_config("[world]\nroom_cap = 1\npopulation = 2\n");
    let mock = Arc::new(h.mock("persona_speech"));
    let first = start(&h, &cfg, mock.clone(), None);
    let before = h.store.events(None).unwrap().len();
    let dump = h.store.dump().unwrap();

    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, mock, kill.clone(), None);
    let err = Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new("room-second"),
            rng_seed: 8,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .err()
    .expect("second start must be refused");
    // v1 Task 1: D4 refuses more than `world.room_cap` rooms.
    assert!(
        matches!(err, EngineError::RoomCap { cap: 1, held: 1 }),
        "{err:?}"
    );
    assert_eq!(
        err.to_string(),
        "room.db already holds 1 room(s), the world.room_cap of 1; use `room resume`"
    );
    assert_eq!(
        h.store.events(None).unwrap().len(),
        before,
        "events written"
    );
    assert_eq!(h.store.dump().unwrap(), dump, "projections changed");
    drop(first);
    h.assert_replay_equal();
}

#[tokio::test]
async fn kill_before_turn_stops() {
    let h = Harness::new("kill_before_turn");
    let cfg = room_e2e::mock_config("[world]\npopulation = 2\n");
    let mock = Arc::new(h.mock("persona_speech"));
    let mut engine = start(&h, &cfg, mock.clone(), None);
    engine.kill.pull().unwrap();

    let innovator = PersonaId::new("innovator");
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &innovator); // v3 Task 8
    let err = take_turn(&mut engine, &tt_seat, 0).await.unwrap_err();
    assert!(matches!(err, EngineError::Killed), "{err:?}");
    let events = h.store.events(None).unwrap();
    let last = events.last().unwrap();
    assert_eq!(last.body.name(), "kill.pulled", "{last:?}");
    assert_eq!(last.session_id, Some(engine.session_id()));
    assert!(!events.iter().any(|e| e.body.name() == "turn.requested"));
    assert_eq!(mock.calls(), 0, "the mock was called after the kill");

    let tt_seat = room_engine::envoys::Seat::resident(&engine, &innovator); // v3 Task 8
    let again = take_turn(&mut engine, &tt_seat, 1).await.unwrap_err();
    assert!(matches!(again, EngineError::Killed), "{again:?}");
    assert_eq!(
        h.store.events(None).unwrap().len(),
        events.len(),
        "a second turn after the kill wrote events"
    );
    assert_eq!(mock.calls(), 0);
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn clamped_turn_pauses_room() {
    let h = Harness::new("clamped_turn");
    let cfg = room_e2e::mock_config_capped(
        "[world]\npopulation = 2\ncost_pressure_usd_per_day = 0.0001\n",
        0.0001,
    );
    let mock = Arc::new(h.mock("persona_speech"));
    let mut engine = start(&h, &cfg, mock.clone(), None);

    let tt_seat = room_engine::envoys::Seat::resident(&engine, &PersonaId::new("moderator")); // v3 Task 8
    let err = take_turn(&mut engine, &tt_seat, 0).await.unwrap_err();
    let EngineError::Paused { reason } = &err else {
        panic!("{err:?}")
    };
    // v1 Task 2 (D34): the estimate alone is over the $0.0001 week, so no
    // wait frees it: the room is parked.
    assert_eq!(reason, "parked: week");
    assert_eq!(engine.parked(), Some(room_core::kinds::BudgetScope::Week));
    let events = h.store.events(None).unwrap();
    let names: Vec<&str> = events.iter().map(|e| e.body.name()).collect();
    assert_eq!(
        &names[names.len() - 3..],
        ["turn.requested", "budget.clamped", "room.paused"]
    );
    assert_eq!(mock.calls(), 0);
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn rich_seed_memories_are_opt_in() {
    let h = Harness::new("rich_seed_memories");
    let cfg =
        room_e2e::mock_config("[world]\npopulation = 3\n[social]\nseed_memories = \"rich\"\n");
    let mock = Arc::new(h.mock("persona_speech"));
    let engine = start(&h, &cfg, mock, None);
    let events = h.store.events(None).unwrap();
    for seed in &engine.cast {
        let texts: Vec<&str> = events
            .iter()
            .filter_map(|e| match &e.body {
                EventKind::MemoryWritten(m) if m.persona_id == seed.id => {
                    assert_eq!((m.kind, m.importance, m.day), (MemoryKind::Episodic, 5, 0));
                    Some(m.text.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(texts, seed.seed_memories, "{}", seed.id);
    }
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn nudge_lands_as_moderator_memory() {
    let h = Harness::new("nudge");
    let cfg = room_e2e::mock_config("[world]\npopulation = 3\n");
    let mock = Arc::new(h.mock("persona_speech"));
    let engine = start(&h, &cfg, mock, Some("Be gentle with each other."));
    assert_eq!(engine.cast.len(), 3);

    let events = h.store.events(None).unwrap();
    let memories: Vec<_> = events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::MemoryWritten(m) => Some((e, m)),
            _ => None,
        })
        .collect();
    assert_eq!(memories.len(), 1, "default blank seed memories, one nudge");
    let (mem_event, m) = memories[0];
    assert_eq!(m.kind, MemoryKind::FromHuman);
    assert_eq!(m.persona_id.as_str(), "moderator");
    assert_eq!(m.text, "Be gentle with each other.");
    assert_eq!(mem_event.actor.kind, ActorKind::Operator);
    let nudged = events
        .iter()
        .find_map(|e| match &e.body {
            EventKind::HumanNudged(n) => Some(n),
            _ => None,
        })
        .expect("human.nudged");
    assert_eq!(nudged.memory_id, m.memory_id);
    drop(engine);
    h.assert_replay_equal();
}

fn names_of(events: &[room_core::event::Event]) -> Vec<&'static str> {
    events.iter().map(|e| e.body.name()).collect()
}
