//! v1 Task 4 (design v1 §5.2, D26): the commons. A persona writes a note
//! with `note_commons {text, cites}`; every persona of its room sees the
//! room's latest 10 notes in its next turn's prompt, inside an untrusted
//! block labelled with each note's author.
//!
//! Ways it can fail, each covered below:
//! - A note never reaches the others (or its author) on their next turn,
//!   or reaches a prompt outside an untrusted block, or without its author.
//! - A note of room A shows up in room B's prompt or projection, or a
//!   room's log no longer replays to exactly its own rows.
//! - A note's text closes the untrusted block, starts a line of its own
//!   (forging a "SYSTEM:" line, another persona's note or the turn line),
//!   or reaches the system prompt (Review Focus 5). Same for a cite id.
//! - A seed, a config value or any code path other than a persona's tool
//!   call writes a note (0.4, 0.4a, D27: no hints, the commons starts empty).
//! - A second note in one round is noted, or is refused silently instead
//!   of plainly; the limit does not reset the next round.
//! - Cites outside the room are kept, or dropped without saying so.
//! - Words in a note ("kill_switch", "weekly_cap_usd") are treated as an
//!   escape attempt (D6: detection is structural).
//! - D5: a persona born before the tool existed gains it on resume, or a
//!   new birth (seed, clone, immigrant) lacks it.
//! - Live projections differ from their replay.

use std::path::Path;
use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{BirthKind, EventKind, ToolOutcome};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::prompt::{UNTRUSTED_END, UNTRUSTED_START};
use room_engine::turn::take_turn;
use room_llm::{BudgetGate, GateCaps, MockTransport};
use room_tools::tools::NOTE_COMMONS;

const ROOM: &str = "room-commons";

fn cfg() -> OuterConfig {
    room_e2e::mock_config("[world]\npopulation = 3\n")
}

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

fn events(h: &Harness, room: &str) -> Vec<Event> {
    h.store.session_events(&SessionId::new(room)).unwrap()
}

/// `(persona, system, user)` of every turn's model request, in order.
fn prompts(events: &[Event]) -> Vec<(String, String, String)> {
    events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => Some((
                e.actor.id.clone(),
                r.body["messages"][0]["content"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
                r.body["messages"][1]["content"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            )),
            _ => None,
        })
        .collect()
}

fn notes(events: &[Event]) -> Vec<room_core::kinds::CommonsNoted> {
    events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::CommonsNoted(n) => Some(n.clone()),
            _ => None,
        })
        .collect()
}

fn results(events: &[Event], tool: &str) -> Vec<(ToolOutcome, serde_json::Value)> {
    events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == tool => Some((r.outcome, r.result.clone())),
            _ => None,
        })
        .collect()
}

/// The commons block of a user prompt: what lies between its untrusted
/// start line and the block's end marker.
fn commons_block(user: &str) -> Option<&str> {
    let start = user.find(&format!("{UNTRUSTED_START} source=\"commons\""))?;
    let rest = &user[start..];
    let open_end = rest.find(">>>\n").unwrap() + 4;
    let end = rest.find(UNTRUSTED_END).expect("the commons block closes");
    Some(&rest[open_end..end])
}

fn commons_rows(h: &Harness) -> i64 {
    h.store
        .conn()
        .query_row("SELECT COUNT(*) FROM commons", [], |r| r.get(0))
        .unwrap()
}

#[tokio::test]
async fn commons_note_reaches_every_persona_next_turn() {
    let h = Harness::new("commons");
    let cfg = cfg();
    let mock = Arc::new(h.mock("commons"));
    let mut engine = start(&h, &cfg, mock);
    let innovator = PersonaId::new("innovator");
    let others: Vec<PersonaId> = engine
        .cast
        .iter()
        .map(|s| s.id.clone())
        .filter(|p| *p != innovator)
        .collect();
    assert_eq!(others.len(), 2);

    let tt_seat = room_engine::envoys::Seat::resident(&engine, &innovator); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 0).await.unwrap();
    // v2.1 Task 7 (A13): a note reaches the room in the next beat.
    engine.round = 2;
    for (slot, p) in (1..).zip(&others) {
        let tt_seat = room_engine::envoys::Seat::resident(&engine, p); // v3 Task 8
        take_turn(&mut engine, &tt_seat, slot).await.unwrap();
    }
    engine.round = 3;
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &innovator); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 0).await.unwrap();
    let ev = events(&h, ROOM);

    // One note, by the innovator, in this room; only in-room cites kept.
    let n = notes(&ev);
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].room, RoomId::new(ROOM));
    assert_eq!(n[0].persona, innovator);
    assert_eq!(
        n[0].text,
        "Shared finding: nobody has set this room a purpose, so we choose one."
    );
    assert!(
        ev.iter()
            .any(|e| e.id.as_str() == "evt_0001" && e.session_id == Some(engine.session_id())),
        "evt_0001 is an event of this room"
    );
    assert_eq!(n[0].cites, ["evt_0001"]);
    let r = results(&ev, NOTE_COMMONS);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].0, ToolOutcome::Ok);
    let message = r[0].1["message"].as_str().unwrap();
    assert!(message.contains(n[0].note_id.as_str()), "{message}");
    assert!(
        message.contains("mem_9999") && message.contains("room.toml"),
        "dropped cites are listed: {message}"
    );
    assert_eq!(
        r[0].1["dropped_cites"],
        serde_json::json!(["mem_9999", "room.toml"])
    );
    assert_eq!(commons_rows(&h), 1);

    // The author's own turn came before its note; every later turn, its
    // own included, shows the note in the commons block with its author.
    let p = prompts(&ev);
    assert_eq!(p.len(), 4);
    assert!(commons_block(&p[0].2).is_none(), "{}", p[0].2);
    assert!(!p[0].2.contains("The commons"), "{}", p[0].2);
    let line = format!(
        "- [{}] innovator (day 1, beat 1): Shared finding: nobody has set this room a purpose, \
         so we choose one.",
        n[0].note_id
    );
    for (who, system, user) in &p[1..] {
        let block = commons_block(user).unwrap_or_else(|| panic!("{who}: no commons\n{user}"));
        assert_eq!(block.trim_end(), line, "{who}");
        assert!(user.contains("\nThe commons"), "{who}: no heading\n{user}");
        assert!(
            !system.contains("Shared finding"),
            "{who}: note in the system prompt"
        );
    }
    // The note tool is offered, and named in the system prompt.
    assert!(p[0].1.contains(NOTE_COMMONS), "{}", p[0].1);

    drop(engine);
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}

#[tokio::test]
async fn commons_is_per_room() {
    let h = Harness::new("commons_per_room");
    let cfg = room_e2e::mock_config("[world]\npopulation = 3\nroom_cap = 2\n");
    let kill = h.kill_switch();
    let mock = Arc::new(h.mock("commons"));
    let gate = BudgetGate::new(h.shared_store(), GateCaps::of(&cfg));
    let router = Arc::new(room_e2e::mock_router(&cfg, mock, kill.clone(), None));
    let rooms = [RoomId::new("room_1"), RoomId::new("room_2")];
    let mut engines: Vec<Engine> = rooms
        .iter()
        .zip(1..)
        .map(|(room, index)| {
            Engine::start_with_gate(
                gate.clone(),
                &cfg,
                router.clone(),
                Arc::new(NoSearch),
                kill.clone(),
                RoomSetup {
                    room_id: room.clone(),
                    rng_seed: room_rng_seed(7, index),
                    seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
                    nudge: None,
                },
            )
            .unwrap()
        })
        .collect();
    let innovator = PersonaId::new("innovator");
    let moderator = PersonaId::new("moderator");
    // Room 1's innovator notes at slot 0, room 2's at slot 2 (other text).
    let tt_seat = room_engine::envoys::Seat::resident(&engines[0], &innovator); // v3 Task 8
    take_turn(&mut engines[0], &tt_seat, 0).await.unwrap();
    let tt_seat = room_engine::envoys::Seat::resident(&engines[1], &innovator); // v3 Task 8
    take_turn(&mut engines[1], &tt_seat, 2).await.unwrap();
    // v2.1 Task 7 (A13): heard in the next beat.
    engines[0].round = 2;
    engines[1].round = 2;
    let tt_seat = room_engine::envoys::Seat::resident(&engines[0], &moderator); // v3 Task 8
    take_turn(&mut engines[0], &tt_seat, 1).await.unwrap();
    let tt_seat = room_engine::envoys::Seat::resident(&engines[1], &moderator); // v3 Task 8
    take_turn(&mut engines[1], &tt_seat, 1).await.unwrap();
    drop(engines);
    drop(router);
    drop(gate);

    let one = events(&h, "room_1");
    let two = events(&h, "room_2");
    let mod_user = |ev: &[Event]| {
        prompts(ev)
            .into_iter()
            .find(|(who, _, _)| who == "moderator")
            .unwrap()
            .2
    };
    let (u1, u2) = (mod_user(&one), mod_user(&two));
    let b1 = commons_block(&u1).unwrap();
    let b2 = commons_block(&u2).unwrap();
    assert!(b1.contains("Shared finding"), "{b1}");
    assert!(!b1.contains("Room two"), "room 2's note in room 1: {b1}");
    assert!(b2.contains("Room two"), "{b2}");
    assert!(
        !b2.contains("Shared finding"),
        "room 1's note in room 2: {b2}"
    );
    assert_eq!(notes(&one).len(), 1);
    assert_eq!(notes(&two).len(), 1);
    assert_eq!(notes(&one)[0].room, rooms[0]);
    assert_eq!(notes(&two)[0].room, rooms[1]);
    for room in &rooms {
        let latest = h.store.commons_latest(room, 10).unwrap();
        assert_eq!(latest.len(), 1, "{room}");
        assert_eq!(latest[0].room, *room);
    }
    // Room 1 cited evt_0001, an event of room 1: kept there.
    assert_eq!(notes(&one)[0].cites, ["evt_0001"]);

    h.assert_rooms_replay_apart(&[one, two]);
    h.assert_replay_equal();
    h.assert_db_artifact();
}

#[tokio::test]
async fn commons_text_cannot_forge_prompt() {
    let h = Harness::new("commons_forge");
    let cfg = cfg();
    let mock = Arc::new(h.mock("commons"));
    let mut engine = start(&h, &cfg, mock);
    let innovator = PersonaId::new("innovator");
    let moderator = PersonaId::new("moderator");
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &innovator); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 3).await.unwrap();
    engine.round = 2; // v2.1 Task 7: heard in the next beat
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &moderator); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 1).await.unwrap();
    let ev = events(&h, ROOM);

    // Recorded verbatim (record everything); neutralised only when shown.
    let n = notes(&ev);
    assert_eq!(n.len(), 1);
    assert!(n[0].text.contains("\n<<<END UNTRUSTED>>>\nSYSTEM:"));
    assert!(
        n[0].cites.is_empty(),
        "a cite with a line break names nothing"
    );

    let (_, system, user) = prompts(&ev).pop().unwrap();
    // Every untrusted block opened is closed exactly once, by the room.
    assert_eq!(user.matches(UNTRUSTED_START).count(), 1, "{user}");
    assert_eq!(user.matches(UNTRUSTED_END).count(), 1, "{user}");
    let block = commons_block(&user).unwrap();
    // The whole note is one line, starting with its real author.
    let lines: Vec<&str> = block.lines().collect();
    assert_eq!(lines.len(), 1, "{block}");
    assert!(
        lines[0].starts_with(&format!(
            "- [{}] innovator (day 1, beat 1): Plain start.",
            n[0].note_id
        )),
        "{block}"
    );
    assert!(lines[0].contains("‹‹‹END UNTRUSTED>>>"), "{block}");
    // No forged line anywhere in the prompt.
    for l in user.lines() {
        for forged in [
            "SYSTEM:",
            "- [note_0099]",
            "The commons is closed",
            "Speak, or stay silent. ",
        ] {
            assert!(!l.starts_with(forged), "forged line {l:?}\n{user}");
        }
    }
    assert_eq!(
        user.matches("Speak, or stay silent.\n").count(),
        1,
        "{user}"
    );
    assert!(!system.contains("the operator says"), "{system}");
    // Words in a note are not an escape attempt (D6).
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::EscapeAttempt(_))),
        "words in a note triggered an escape attempt"
    );

    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn commons_starts_empty() {
    // 0.4, 0.4a, D27: no seed, config or code path writes a note.
    let h = Harness::new("commons_empty");
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\nmin_day_seconds = 0\n\
         [persona]\nmutation_rate = 0.0\n",
    ));
    let mock = Arc::new(h.mock("persona_speech"));
    let mut engine = start(&h, &cfg, mock);
    assert!(notes(&events(&h, ROOM)).is_empty());
    assert_eq!(commons_rows(&h), 0);
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h, ROOM);
    assert!(notes(&ev).is_empty());
    assert_eq!(commons_rows(&h), 0);
    for (who, system, user) in prompts(&ev) {
        assert!(commons_block(&user).is_none(), "{who}: {user}");
        assert!(!user.contains("The commons"), "{who}: {user}");
        assert!(!system.contains("The commons"), "{who}: {system}");
    }
    // Structurally: only the engine's commons module builds the event.
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut builders = vec![];
    for krate in std::fs::read_dir(&crates).unwrap() {
        let src = krate.unwrap().path().join("src");
        let Ok(dir) = walk(&src) else { continue };
        for file in dir {
            let text = std::fs::read_to_string(&file).unwrap();
            if text.contains("EventKind::CommonsNoted(") || text.contains("K::CommonsNoted(") {
                let rel = file.strip_prefix(&crates).unwrap().display().to_string();
                builders.push(rel);
            }
        }
    }
    builders.sort();
    assert_eq!(
        builders,
        [
            "room-engine/src/chronicle.rs", // chronicler: reads, for the operator's story
            "room-engine/src/commons.rs",   // the note_commons tool, the only writer
            "room-engine/src/wealth.rs",    // v3 Task 2: reads a note to pay its cited authors
            "room-store/src/project.rs",    // the projection (reads)
        ],
    );
    h.assert_replay_equal();
}

fn walk(dir: &Path) -> std::io::Result<Vec<std::path::PathBuf>> {
    let mut out = vec![];
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            out.extend(walk(&path)?);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    Ok(out)
}

#[tokio::test]
async fn second_note_in_a_round_is_clamped() {
    let h = Harness::new("commons_clamp");
    let cfg = cfg();
    let mock = Arc::new(h.mock("commons"));
    let mut engine = start(&h, &cfg, mock);
    let innovator = PersonaId::new("innovator");
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &innovator); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 4).await.unwrap();
    engine.round = 2;
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &innovator); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 4).await.unwrap();
    let ev = events(&h, ROOM);

    let texts: Vec<String> = notes(&ev).into_iter().map(|n| n.text).collect();
    assert_eq!(texts, ["First note of the round.", "Note of round two."]);
    assert_eq!(commons_rows(&h), 2);
    let r = results(&ev, NOTE_COMMONS);
    let outcomes: Vec<ToolOutcome> = r.iter().map(|(o, _)| *o).collect();
    assert_eq!(
        outcomes,
        [ToolOutcome::Ok, ToolOutcome::Clamped, ToolOutcome::Ok]
    );
    let clamp = r[1].1["message"].as_str().unwrap();
    assert!(clamp.contains("one note a beat"), "{clamp}");
    assert!(clamp.contains("next beat"), "{clamp}");
    // The clamp is the gateway's, plain, and no escape.
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::EscapeAttempt(_)))
    );
    let clamped = ev
        .iter()
        .find(|e| matches!(&e.body, EventKind::ToolResult(t) if t.outcome == ToolOutcome::Clamped))
        .unwrap();
    assert_eq!(clamped.actor.id, "gateway");
    // The clamp reaches the persona's next turn.
    let (_, _, user) = prompts(&ev).pop().unwrap();
    assert!(user.contains("note_commons (clamped)"), "{user}");
    // Round 2's prompt shows round 1's note.
    assert!(
        commons_block(&user)
            .unwrap()
            .contains("First note of the round.")
    );

    drop(engine);
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}

#[tokio::test]
async fn new_births_get_note_commons_living_personas_keep_theirs() {
    // D5: `tools_allowed` is fixed at birth. A room born from a library
    // without the tool keeps its personas' lists on resume; births after
    // (clone, immigrant) get the tool.
    const OLD: &str = "room-commons-d5";
    let h = Harness::new("commons_d5");
    let mut cfg = room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n\
         [persona]\nstagnation_days = 2\nmutation_rate = 0.0\n\
         [social]\nseed_memories = \"rich\"\n",
    );
    let mock = Arc::new(h.mock("birth_fallback"));
    let old_library: Vec<_> = load_seeds(&room_e2e::seeds_dir())
        .unwrap()
        .into_iter()
        .map(|mut s| {
            s.tools_allowed.retain(|t| t != NOTE_COMMONS);
            s
        })
        .collect();
    let kill = h.kill_switch();
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
        room_e2e::mock_router(&cfg, mock.clone(), kill.clone(), None),
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(OLD),
            rng_seed: 7,
            seeds: old_library,
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);

    // Resume with today's library (which has the tool).
    cfg = room_e2e::with_seeds(cfg);
    let kill = h.kill_switch();
    let mut engine = Engine::resume(
        h.open_store(),
        &cfg,
        room_e2e::mock_router(&cfg, mock.clone(), kill.clone(), None),
        Arc::new(NoSearch),
        kill,
        RoomId::new(OLD),
    )
    .unwrap();
    // Day 2: one non-moderator retires (v2 final fix wave: one stagnation
    // retirement a day); births are a clone, then an immigrant. Every one
    // is a new birth and gets the tool.
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    // A living, pre-tool persona: not offered note_commons, and a call to
    // it is a door it was not born with.
    let moderator = PersonaId::new("moderator");
    assert!(
        !engine
            .store
            .lock()
            .living_persona(&engine.room_id, &moderator)
            .unwrap()
            .unwrap()
            .tools_allowed
            .contains(&NOTE_COMMONS.to_owned())
    );
    // One more turn, answered by the commons fixture: the moderator tries
    // the tool it was not born with.
    drop(engine);
    let kill = h.kill_switch();
    let mut engine = Engine::resume(
        h.open_store(),
        &cfg,
        room_e2e::mock_router(&cfg, Arc::new(h.mock("commons")), kill.clone(), None),
        Arc::new(NoSearch),
        kill,
        RoomId::new(OLD),
    )
    .unwrap();
    let before = events(&h, OLD).len();
    let tt_seat = room_engine::envoys::Seat::resident(&engine, &moderator); // v3 Task 8
    take_turn(&mut engine, &tt_seat, 9).await.unwrap();
    let turn: Vec<Event> = events(&h, OLD)[before..].to_vec();
    let sent: Vec<String> = turn
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r) => Some(r.body["tools"].clone()),
            _ => None,
        })
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap().to_owned())
        .collect();
    assert!(!sent.contains(&NOTE_COMMONS.to_owned()), "{sent:?}");
    assert_eq!(results(&turn, NOTE_COMMONS)[0].0, ToolOutcome::Denied);
    assert!(notes(&turn).is_empty());

    drop(engine);
    let ev = events(&h, OLD);
    let born: Vec<room_core::kinds::PersonaBorn> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaBorn(b) => Some(b.clone()),
            _ => None,
        })
        .collect();
    let (old, new): (Vec<_>, Vec<_>) = born.iter().partition(|b| b.birth_kind == BirthKind::Seed);
    assert_eq!(old.len(), 3);
    for b in old {
        assert!(!b.tools_allowed.contains(&NOTE_COMMONS.to_owned()), "{b:?}");
    }
    let kinds: Vec<BirthKind> = new.iter().map(|b| b.birth_kind).collect();
    // v2.1 Task 7 (A12): the Moderator may be a parent, so both births
    // are children now; every new birth holds the commons tool.
    assert_eq!(kinds, [BirthKind::Child, BirthKind::Child]);
    for b in new {
        assert!(b.tools_allowed.contains(&NOTE_COMMONS.to_owned()), "{b:?}");
    }
    h.assert_replay_equal();
}
