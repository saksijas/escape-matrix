//! Reflection repair (first paid run, day 3): a `relationship` memory with
//! no `about_persona_id`, or one naming nobody of the room, is repaired on
//! the reply it came in, instead of failing the whole reflection.
//!
//! Ways it can fail, each covered below:
//! - The reflection still fails (or is retried) and every valid memory of
//!   it is lost.
//! - A text naming exactly one other living persona (by name or id, any
//!   case, whole words) is not given that persona's id; or the author's
//!   own name counts as a match; or a longer word ("innovators") matches.
//! - Two names, or none, do not downgrade the memory to `episodic`, or the
//!   downgraded memory keeps `respect`/`warmth` (which only a relationship
//!   carries) or is dropped.
//! - An unknown id is kept, or is not repaired the same way.
//! - The repair is not recorded (`tool.result.repaired`), or the daily
//!   report does not count it.
//! - Any other invalid memory (here: importance 0, then 0 memories) is
//!   repaired instead of retried once and then `reflection.failed`.
//! - Live projections differ from their replay.

use std::sync::Arc;

use room_core::event::Event;
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{EventKind, MemoryKind, MemoryWritten, ToolOutcome};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::report;
use serde_json::{Value, json};

const ROOM: &str = "room-reflect-repair";

async fn run(h: &Harness) -> Vec<Event> {
    let cfg = room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n",
    );
    let kill = h.kill_switch();
    let router =
        room_e2e::mock_router(&cfg, Arc::new(h.mock("reflect_repair")), kill.clone(), None);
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
    drop(engine);
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn written<'a>(ev: &'a [Event], persona: &str) -> Vec<&'a MemoryWritten> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::MemoryWritten(m) if m.persona_id.as_str() == persona && m.day == 1 => {
                Some(m)
            }
            _ => None,
        })
        .collect()
}

/// `(persona, outcome, result)` of every `reflect` tool result, in order.
fn reflect_results(ev: &[Event]) -> Vec<(String, ToolOutcome, Value)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == "reflect" => {
                let who = ev
                    .iter()
                    .find(|c| Some(&c.id) == e.caused_by.as_ref())
                    .map(|c| c.actor.id.clone())
                    .unwrap();
                Some((who, r.outcome, r.result.clone()))
            }
            _ => None,
        })
        .collect()
}

fn about(m: &MemoryWritten) -> Option<&str> {
    m.about_persona_id.as_ref().map(PersonaId::as_str)
}

#[tokio::test]
async fn relationship_without_a_known_id_is_repaired() {
    let h = Harness::new("reflect_repair");
    let ev = run(&h).await;
    let results = reflect_results(&ev);
    let of = |p: &str| -> Vec<(ToolOutcome, Value)> {
        results
            .iter()
            .filter(|(w, _, _)| w == p)
            .map(|(_, o, r)| (*o, r.clone()))
            .collect()
    };

    // Innovator: both relationship memories named their one other persona
    // (its own name does not count); accepted on the first reply.
    let inno = of("innovator");
    assert_eq!(inno.len(), 1, "no retry: {inno:?}");
    assert_eq!(inno[0].0, ToolOutcome::Ok);
    let w = written(&ev, "innovator");
    assert_eq!(w.len(), 4);
    assert_eq!(w[0].kind, MemoryKind::Relationship);
    assert_eq!(about(w[0]), Some("video-desk"));
    assert_eq!(w[0].warmth.map(|x| x.get()), Some(0.4));
    assert_eq!(w[1].kind, MemoryKind::Relationship);
    assert_eq!(about(w[1]), Some("moderator"));
    assert_eq!(
        inno[0].1["repaired"],
        json!([
            {"memory_index": 1, "action": "named", "about_persona_id": "video-desk",
             "memory_id": w[0].memory_id.as_str()},
            {"memory_index": 2, "action": "named", "about_persona_id": "moderator",
             "memory_id": w[1].memory_id.as_str()},
        ])
    );

    // Moderator: an unknown id naming two personas, a text naming none
    // ("innovators" is not "innovator"; "Moderator" is the author) → both
    // episodic, feelings dropped; an unknown id naming one → named.
    let modr = of("moderator");
    assert_eq!(modr.len(), 1, "no retry: {modr:?}");
    assert_eq!(modr[0].0, ToolOutcome::Ok);
    let w = written(&ev, "moderator");
    assert_eq!(w.len(), 4);
    assert_eq!(
        w.iter().map(|m| (m.kind, about(m))).collect::<Vec<_>>(),
        [
            (MemoryKind::Episodic, None),
            (MemoryKind::Episodic, None),
            (MemoryKind::Relationship, Some("innovator")),
            (MemoryKind::Episodic, None),
        ]
    );
    assert_eq!(w[0].text, "Innovator and video-desk argued all day.");
    assert!(w[1].respect.is_none() && w[1].warmth.is_none());
    assert_eq!(w[2].respect.map(|x| x.get()), Some(-0.2));
    assert_eq!(
        modr[0].1["repaired"],
        json!([
            {"memory_index": 1, "action": "downgraded", "memory_id": w[0].memory_id.as_str()},
            {"memory_index": 2, "action": "downgraded", "memory_id": w[1].memory_id.as_str()},
            {"memory_index": 3, "action": "named", "about_persona_id": "innovator",
             "memory_id": w[2].memory_id.as_str()},
        ])
    );

    // Video-desk: importance 0, then no memories (v2.1 Task 5: 0 is the
    // only count below the range) — not repairable, so one
    // retry and `reflection.failed`, nothing written.
    let vd = of("video-desk");
    assert_eq!(
        vd.iter().map(|(o, _)| *o).collect::<Vec<_>>(),
        [ToolOutcome::Malformed, ToolOutcome::Malformed]
    );
    assert!(vd.iter().all(|(_, r)| r.get("repaired").is_none()));
    assert!(written(&ev, "video-desk").is_empty());
    let failed: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ReflectionFailed(f) => Some(f.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].persona_id.as_str(), "video-desk");
    assert!(
        failed[0].reason.contains("0 memories"),
        "{}",
        failed[0].reason
    );

    // The report counts the repairs under reflection failures.
    let text = report::render(&h.store, &RoomId::new(ROOM), 1).unwrap();
    assert!(
        text.contains(
            "- reflect: 1 (video-desk)\n- distill: 0\n- blend: 0\n- mutate: 0\n\
             - repaired: 5 (named 3, downgraded 2)\n"
        ),
        "{text}"
    );

    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}
