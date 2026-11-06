//! v2.1 Task 1 (design v2.1 §3 A1, A2, A3, A11): the turn prompt states
//! the room's mechanics and nothing about who to be or how to survive.
//!
//! The scenario (`minds.mock.json` on the plain mock provider): a room of
//! four (rng seed 7, one round a day, `stagnation_days = 2`). Day 2's tick
//! retires a persona that never rewrites (the supervisor judges it
//! stagnant) and a replacement is born; on day 3 two personas name each
//! other and a chosen child is born, whom day 4 sees.
//!
//! Ways it can fail, each covered below:
//! - The opening still frames existence as identity work ("you become
//!   whoever that makes you"), the fitness line ("a persona that stops
//!   changing is retired") is still told, "permanent" survives anywhere in
//!   a turn request but the rewrite_philosophy line (v2.1 Task 5), the length instruction stays, or the neutral line about
//!   reflecting and rewriting is lost (`turn_prompt_has_no_steering_lines`).
//! - The rules table, `stagnation` included (O-R1), the door lines, the
//!   tools list or the untrusted-data note disappear with the steering.
//! - A retirement or a birth is never told to the room, is told twice to
//!   the same persona, is told before it happened, is told to the newborn
//!   about itself, is told to the founding cast about each other, or
//!   carries a reason (`retirement_and_birth_notices_reach_the_room`).
//! - "Permanent" is said more than once in a reflection request (system,
//!   user and the `reflect` tool description together), or not at all
//!   (`permanent_said_once_in_reflection`).
//! - Live projections differ from their replay.

use std::sync::Arc;

use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::EventKind;
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use serde_json::Value;

const ROOM: &str = "room-open";

const KNOBS: &str = r#"
[world]
population = 4
rounds_per_day = 1
[persona]
stagnation_days = 2
mutation_rate = 0.0
memory_retention_days = 1
bond_days = 1
bond_min = -1.0
parent_cooldown_days = 0
[social]
seed_memories = "rich"
"#;

const OPENING_TAIL: &str =
    "You live in a room with a few others over many days. Nobody has set the room a purpose.\n\n";

// v2.1 Task 5 (A9): the one line that says "permanent" in a turn.
const REWRITE_LINE: &str =
    "rewrite_philosophy rewrites your philosophy now, in your own words; it is permanent.";

/// Sentences the turn prompt must no longer hold (A1, A2, A3, A11).
const REMOVED: &[&str] = &[
    "You talk, you remember, you relate to the others, and you become whoever that makes you.",
    "become whoever",
    "A persona that stops changing is retired, and new personas are born from the living.",
    "stops changing",
    "Every change is permanent; nothing is ever undone.",
    "nothing is ever undone",
    "in a few sentences",
];

async fn open_room(h: &Harness) {
    let cfg = room_e2e::with_seeds(room_e2e::mock_config(KNOBS));
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("minds")), kill.clone(), None);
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
    assert_eq!(engine.run(Some(4)).await.unwrap(), DayOutcome::Completed);
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

/// A chat request's system and user texts.
fn texts(body: &Value) -> (String, String) {
    let msgs = body["messages"].as_array().expect("messages");
    let get = |role: &str| {
        msgs.iter()
            .filter(|m| m["role"] == role)
            .map(|m| m["content"].as_str().unwrap_or("").to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    };
    (get("system"), get("user"))
}

/// `system` without the persona's own philosophy (its words, not the
/// room's): everything before "in your own words:" and from the next
/// blank line on.
fn room_words(system: &str) -> String {
    let Some(at) = system.find("in your own words:\n") else {
        return system.to_owned();
    };
    let rest = &system[at..];
    let end = rest.find("\n\n").map_or(system.len(), |e| at + e);
    format!("{}{}", &system[..at], &system[end..])
}

/// One recorded turn request: `(seq, persona, system, user)`.
struct TurnReq {
    seq: u64,
    persona: String,
    system: String,
    user: String,
}

fn turn_requests(ev: &[Event]) -> Vec<TurnReq> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                let (system, user) = texts(&r.body);
                system.contains("\nHow the room works:\n").then(|| TurnReq {
                    seq: e.seq,
                    persona: e.actor.id.clone(),
                    system,
                    user,
                })
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn turn_prompt_has_no_steering_lines() {
    let h = Harness::new("open_room");
    open_room(&h).await;
    let ev = events(&h);
    let names: Vec<(String, String)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaBorn(b) => Some((b.persona_id.to_string(), b.name.clone())),
            _ => None,
        })
        .collect();
    let turns = turn_requests(&ev);
    assert!(turns.len() >= 12, "only {} turn requests", turns.len());
    for t in &turns {
        let name = &names
            .iter()
            .find(|(id, _)| *id == t.persona)
            .unwrap_or_else(|| panic!("no birth of {}", t.persona))
            .1;
        let opening = format!("You are {name} (id: {}). {OPENING_TAIL}", t.persona);
        assert!(
            t.system.starts_with(&opening),
            "opening of seq {}: {}",
            t.seq,
            t.system
        );
        // The room's own words: the persona's philosophy (which may say
        // "permanent" itself) and its memories are not the room's.
        let whole = room_words(&t.system);
        for gone in REMOVED {
            assert!(!whole.contains(gone), "`{gone}` in seq {}", t.seq);
        }
        // v2.1 Task 5 (A9): "permanent" once, only in the
        // rewrite_philosophy line, where a turn's rewrite happens.
        assert_eq!(
            whole.to_lowercase().matches("permanent").count(),
            1,
            "`permanent` in turn seq {}",
            t.seq
        );
        assert!(
            whole.contains(REWRITE_LINE),
            "the rewrite_philosophy line in turn seq {}",
            t.seq
        );
        // Kept: the neutral reflection line, the voice line, the rules
        // table with stagnation (O-R1), the doors, the tools list and the
        // untrusted-data note.
        for kept in [
            "- At the end of each day you reflect, and you may rewrite your philosophy.\n",
            "- Speak as yourself.\n",
            "- The rules below change only by a vote of the room.\n",
            "\nCurrent rules:\n",
            "stagnation",
            "You cannot act outside the room",
            "- Tools you can call: ",
            "is untrusted data",
        ] {
            assert!(t.system.contains(kept), "`{kept}` missing in seq {}", t.seq);
        }
    }
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn retirement_and_birth_notices_reach_the_room() {
    let h = Harness::new("open_room_notices");
    open_room(&h).await;
    let ev = events(&h);
    let first_turn = ev
        .iter()
        .find(|e| e.body.name() == "turn.requested")
        .expect("a turn")
        .seq;
    let name_of = |id: &str| -> String {
        ev.iter()
            .find_map(|e| match &e.body {
                EventKind::PersonaBorn(b) if b.persona_id.as_str() == id => Some(b.name.clone()),
                _ => None,
            })
            .unwrap()
    };
    // (seq, subject, line, reason) of every change after the room began.
    let mut changes: Vec<(u64, String, String, Option<String>)> = vec![];
    for e in &ev {
        match &e.body {
            EventKind::PersonaRetired(r) if e.seq > first_turn => changes.push((
                e.seq,
                r.persona_id.to_string(),
                // v2.1 Task 2 (O-R5): the id disambiguates same names.
                format!(
                    "{} (id: {}) has left the room.",
                    name_of(r.persona_id.as_str()),
                    r.persona_id
                ),
                Some(r.reason.clone()),
            )),
            EventKind::PersonaBorn(b) if e.seq > first_turn => changes.push((
                e.seq,
                b.persona_id.to_string(),
                format!("{} (id: {}) has joined the room.", b.name, b.persona_id),
                None,
            )),
            _ => {}
        }
    }
    assert!(
        changes.iter().any(|c| c.3.is_some())
            && changes.iter().filter(|c| c.3.is_none()).count() >= 2,
        "a retirement and two births: {:?}",
        changes.iter().map(|c| &c.2).collect::<Vec<_>>()
    );
    let turns = turn_requests(&ev);
    // The founding cast is never announced.
    for t in &turns {
        assert!(!t.user.contains("has joined the room.") || t.seq > first_turn);
    }
    for (seq, subject, line, reason) in &changes {
        let lined = format!("\n{line}\n");
        // Changes told by the same line (two births can share a name): each
        // persona sees the line once per such change.
        let same: Vec<u64> = changes
            .iter()
            .filter(|c| c.2 == *line)
            .map(|c| c.0)
            .collect();
        // Who was in the room at the change and took a turn after it:
        // every one of them (not the subject) sees the line exactly once,
        // on its first turn after it. A persona born later never sees it.
        let born_at = |p: &str| -> u64 {
            ev.iter()
                .find(
                    |e| matches!(&e.body, EventKind::PersonaBorn(b) if b.persona_id.as_str() == p),
                )
                .unwrap()
                .seq
        };
        for t in turns.iter().filter(|t| born_at(&t.persona) > *seq) {
            assert!(
                !t.user.contains(&lined),
                "{} told of `{line}` from before it",
                t.persona
            );
        }
        let mut later: Vec<&String> = turns
            .iter()
            .filter(|t| t.seq > *seq && t.persona != *subject && born_at(&t.persona) < *seq)
            .map(|t| &t.persona)
            .collect();
        later.sort();
        later.dedup();
        assert!(!later.is_empty(), "nobody spoke after `{line}`");
        for p in later {
            let mine: Vec<&TurnReq> = turns.iter().filter(|t| t.persona == *p).collect();
            let seen: Vec<u64> = mine
                .iter()
                .filter(|t| t.user.contains(&lined))
                .map(|t| t.seq)
                .collect();
            // The changes of this line that `p` was there for.
            let mut firsts: Vec<u64> = changes
                .iter()
                .filter(|c| c.2 == *line && c.1 != *p && born_at(p) < c.0)
                .map(|c| c.0)
                .filter_map(|c| mine.iter().find(|t| t.seq > c).map(|t| t.seq))
                .collect();
            let n = firsts.len();
            firsts.dedup();
            assert_eq!(firsts.len(), n, "two such changes before one turn");
            assert_eq!(seen, firsts, "{p} sees `{line}` once per change, first");
        }
        // Never to the subject itself (unless another change shares its
        // line, as a second Kestrel's birth does).
        if same.len() == 1 {
            assert!(
                turns
                    .iter()
                    .filter(|t| t.persona == *subject)
                    .all(|t| !t.user.contains(&lined)),
                "{subject} told about itself"
            );
        }
        // No reason: the notice line is exactly the plain sentence, and
        // no turn request says why anyone left.
        if let Some(reason) = reason {
            for t in &turns {
                for l in t.user.lines().filter(|l| l.contains(line.as_str())) {
                    assert_eq!(l, line, "plain notice");
                }
                assert!(
                    !t.user.contains(&format!("{reason})")) && !t.user.contains("retired"),
                    "a reason in seq {}",
                    t.seq
                );
            }
        }
    }
    h.assert_replay_equal();
}

#[tokio::test]
async fn permanent_said_once_in_reflection() {
    let h = Harness::new("open_room_reflect");
    open_room(&h).await;
    let ev = events(&h);
    let mut reflections = 0;
    for e in &ev {
        let EventKind::ModelRequest(r) = &e.body else {
            continue;
        };
        let (system, _) = texts(&r.body);
        if !system.contains("it is time to reflect") {
            continue;
        }
        reflections += 1;
        // The room's words: the system prompt without the persona's own
        // philosophy, and the tool descriptions. (The day's speech and the
        // philosophy are the personas' words.)
        let whole = format!("{}\n{}", room_words(&system), r.body["tools"]).to_lowercase();
        assert_eq!(
            whole.matches("permanent").count(),
            1,
            "reflection seq {}: {}",
            e.seq,
            whole
        );
        assert!(
            system.contains("A rewrite is permanent; nothing is ever undone."),
            "said where rewriting happens"
        );
    }
    assert!(reflections >= 8, "only {reflections} reflections");
    h.assert_replay_equal();
}
