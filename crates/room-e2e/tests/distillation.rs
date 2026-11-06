//! Run-harness checkpoint *distillation* (plan Task 9; design §5.2 end of
//! day step 2, §5.3).
//!
//! Ways it can fail, each covered below:
//! - Distillation runs before reflection, after `day.ended`, on episodes
//!   still inside `memory_retention_days`, or on non-episodic memories.
//! - The `distilled` memory has no (or the wrong) `source_ids`, no
//!   `memory.distilled`, or an importance other than 7.
//! - A raw episode is changed (it must stay byte-identical).
//! - The distill call does not force its tool (D12).
//! - `source_ids` naming a memory that was not in the prompt are accepted
//!   (one retry, then `reflection.failed { reason: "distill" }`, nothing
//!   written).
//! - A resumed day distils the same episodes twice, or asks a persona whose
//!   distillation already finished again.
//! - A reflection that crashed after its first memory is taken again on
//!   resume (duplicate memories; carried from the Task 8 review).
//! - Distilled text with line breaks fakes extra lines in a later prompt.
//! - Live projections differ from their replay.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{EventKind, MemoryKind, ToolOutcome};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, EngineError, RoomSetup};
use room_engine::personas::load_seeds;
use room_llm::MockTransport;
use serde_json::Value;

const ROOM: &str = "room-distillation";

fn cfg() -> OuterConfig {
    // v0 Task 10: no evolution here (no random mutation, no stagnation
    // inside the 40 days these runs take); selection_birth covers it.
    room_e2e::mock_config(
        "[world]\npopulation = 2\nrounds_per_day = 1\n[persona]\nmemory_retention_days = 1\n\
         mutation_rate = 0.0\nstagnation_days = 100\n",
    )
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

fn resume(h: &Harness, cfg: &OuterConfig, mock: Arc<MockTransport>) -> Engine {
    // v0 Task 10 fix round 1: resume needs the seed library.
    let cfg = &room_e2e::with_seeds(cfg.clone());
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, mock, kill.clone(), None);
    Engine::resume(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(ROOM),
    )
    .unwrap()
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn count(ev: &[Event], pred: impl Fn(&Event) -> bool) -> usize {
    ev.iter().filter(|e| pred(e)).count()
}

/// Every `distilled` memory written: (persona, source ids, importance, day).
fn distilled(ev: &[Event]) -> Vec<(String, Vec<String>, u8, u32)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::MemoryWritten(m) if m.kind == MemoryKind::Distilled => Some((
                m.persona_id.to_string(),
                m.source_ids.iter().map(ToString::to_string).collect(),
                m.importance,
                m.day,
            )),
            _ => None,
        })
        .collect()
}

/// The ids of `persona`'s episodic memories written on `day`.
fn episodes(ev: &[Event], persona: &str, day: u32) -> Vec<String> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::MemoryWritten(m)
                if m.kind == MemoryKind::Episodic
                    && m.day == day
                    && m.persona_id.as_str() == persona =>
            {
                Some(m.memory_id.to_string())
            }
            _ => None,
        })
        .collect()
}

/// Distill model requests by `persona` on `day`.
fn distill_requests(ev: &[Event], day: u32, persona: &str) -> Vec<Value> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r)
                if e.day == Some(day)
                    && e.actor.id == persona
                    && r.body["tools"][0]["function"]["name"] == "distill" =>
            {
                Some(r.body.clone())
            }
            _ => None,
        })
        .collect()
}

/// The `memories` rows of `ids`, as a stable text dump.
fn rows(h: &Harness, ids: &[String]) -> String {
    let mut out = String::new();
    for id in ids {
        let row: String = h
            .store
            .conn()
            .query_row(
                "SELECT json_array(event_seq, ts, memory_id, persona_id, kind, text, importance, \
                 day, links, source_ids, evidence, about_persona_id, session_id) \
                 FROM memories WHERE memory_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        out.push_str(&row);
        out.push('\n');
    }
    out
}

#[tokio::test]
async fn distillation() {
    let h = Harness::new("distillation");
    let cfg = cfg();
    let mock = Arc::new(h.mock("distillation"));
    let mut engine = start(&h, &cfg, mock.clone());

    // Days 1 and 2: nothing is older than one day yet.
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    assert!(distilled(&ev).is_empty());
    assert!(distill_requests(&ev, 2, "innovator").is_empty());
    let day1 = episodes(&ev, "innovator", 1);
    assert_eq!(day1.len(), 3);
    let before = rows(&h, &day1);

    // Day 3: the day-1 episodes are distilled, once.
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    assert_eq!(
        distilled(&ev),
        [("innovator".to_owned(), day1.clone(), 7, 3)],
        "exactly one note, over the day-1 episodes"
    );
    // The moderator wrote no episodes, so it was never asked.
    assert!(distill_requests(&ev, 3, "moderator").is_empty());
    // The raw episodes are untouched.
    assert_eq!(rows(&h, &day1), before);
    // memory.distilled names the note and its sources.
    let note = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::MemoryWritten(m) if m.kind == MemoryKind::Distilled => {
                Some((e.seq, m.memory_id.clone()))
            }
            _ => None,
        })
        .unwrap();
    let marks: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::MemoryDistilled(d) => Some((e.seq, d.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(marks.len(), 1);
    assert!(marks[0].0 > note.0);
    assert_eq!(marks[0].1.memory_id, note.1);
    assert_eq!(marks[0].1.persona_id.as_str(), "innovator");
    let sources: Vec<String> = marks[0]
        .1
        .source_ids
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(sources, day1);
    // Order (design §5.2): reflection, then distillation, then day.ended.
    let last_reflect = ev
        .iter()
        .filter(|e| e.day == Some(3))
        .rfind(|e| matches!(&e.body, EventKind::ToolResult(r) if r.tool == "reflect"))
        .unwrap()
        .seq;
    let ended = ev
        .iter()
        .find(|e| matches!(&e.body, EventKind::DayEnded(d) if d.day == 3))
        .unwrap()
        .seq;
    assert!(last_reflect < note.0 && marks[0].0 < ended);
    // The call forced its tool and showed exactly the day-1 episodes.
    let req = distill_requests(&ev, 3, "innovator");
    assert_eq!(req.len(), 1);
    assert_eq!(req[0]["tool_choice"]["function"]["name"], "distill");
    let tools: Vec<&str> = req[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(tools, ["distill"]);
    let user = req[0]["messages"][1]["content"].as_str().unwrap();
    for id in &day1 {
        assert!(user.contains(&format!("[{id}]")), "{user}");
    }
    for id in episodes(&ev, "innovator", 2) {
        assert!(!user.contains(&id), "day 2 is inside the window: {user}");
    }
    // Turns are never offered distill.
    let turn_tools = count(&ev, |e| {
        matches!(&e.body, EventKind::ModelRequest(r)
            if e.turn_id.is_some() && r.body.to_string().contains("\"distill\""))
    });
    assert_eq!(turn_tools, 0);

    // Day 4: the note reaches the innovator's turn on one line; day 2 is
    // distilled; day 1 is never distilled again.
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    let day2 = episodes(&ev, "innovator", 2);
    assert_eq!(
        distilled(&ev),
        [
            ("innovator".to_owned(), day1.clone(), 7, 3),
            ("innovator".to_owned(), day2, 7, 4),
        ]
    );
    let turn = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r)
                if e.day == Some(4) && e.actor.id == "innovator" && e.turn_id.is_some() =>
            {
                Some(
                    r.body["messages"][1]["content"]
                        .as_str()
                        .unwrap()
                        .to_owned(),
                )
            }
            _ => None,
        })
        .unwrap();
    let line = turn
        .lines()
        .find(|l| l.contains("Day one, kept:"))
        .unwrap_or_else(|| panic!("the note is injected: {turn}"));
    assert!(line.contains("(distilled, day 3)"), "{line}");
    assert!(line.contains("the room heard me first"), "{line}");
    assert!(!turn.lines().any(|l| l.starts_with("the room heard")));
    assert_eq!(rows(&h, &day1), before);

    drop(engine);
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn distill_source_ids_must_be_inputs() {
    let h = Harness::new("distill_source_ids");
    let cfg = cfg();
    let mut engine = start(&h, &cfg, Arc::new(h.mock("distillation")));
    engine.day = 21;
    assert_eq!(engine.run(Some(3)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    let day21 = episodes(&ev, "innovator", 21);
    // Day 23: `mem_nope` was not in the prompt → retried once, then the
    // note over the real inputs.
    let req = distill_requests(&ev, 23, "innovator");
    assert_eq!(req.len(), 2);
    let correction = req[1]["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(correction.contains("mem_nope"), "{correction}");
    assert_eq!(req[1]["tool_choice"]["function"]["name"], "distill");
    let outcomes: Vec<ToolOutcome> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == "distill" && e.day == Some(23) => Some(r.outcome),
            _ => None,
        })
        .collect();
    assert_eq!(outcomes, [ToolOutcome::Malformed, ToolOutcome::Ok]);
    assert_eq!(
        distilled(&ev),
        [("innovator".to_owned(), day21.clone(), 7, 23)]
    );

    // Day 24: a moderator memory, then no sources → reflection.failed
    // { reason: "distill" }, nothing written.
    let memories_before = count(&ev, |e| matches!(e.body, EventKind::MemoryWritten(_)));
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    assert_eq!(distill_requests(&ev, 24, "innovator").len(), 2);
    let failed: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ReflectionFailed(f) => {
                Some((e.day, f.persona_id.to_string(), f.reason.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        failed,
        [(Some(24), "innovator".to_owned(), "distill".to_owned())]
    );
    assert_eq!(distilled(&ev).len(), 1, "nothing written by the failure");
    assert_eq!(
        count(&ev, |e| matches!(e.body, EventKind::MemoryDistilled(_))),
        1
    );
    // Day 24's six reflection memories, and no note.
    assert_eq!(
        count(&ev, |e| matches!(e.body, EventKind::MemoryWritten(_))),
        memories_before + 6
    );
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn distill_resume_is_idempotent() {
    let h = Harness::new("distill_resume");
    let cfg = cfg();
    let mock = Arc::new(h.mock("distillation"));
    let mut engine = start(&h, &cfg, mock.clone());
    engine.day = 11;
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    // Day 13 crashes on the moderator's distill call, after the
    // innovator's note.
    assert!(matches!(
        engine.run(Some(1)).await,
        Err(EngineError::Router(_))
    ));
    drop(engine);
    let ev = events(&h);
    let inn = episodes(&ev, "innovator", 11);
    let modr = episodes(&ev, "moderator", 11);
    assert_eq!(
        distilled(&ev),
        [("innovator".to_owned(), inn.clone(), 7, 13)]
    );

    let mut engine = resume(&h, &cfg, mock);
    assert_eq!(engine.day, 13);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    assert_eq!(
        distilled(&ev),
        [
            ("innovator".to_owned(), inn, 7, 13),
            ("moderator".to_owned(), modr, 7, 13),
        ],
        "each episode distilled once"
    );
    assert_eq!(distill_requests(&ev, 13, "innovator").len(), 1);
    assert_eq!(distill_requests(&ev, 13, "moderator").len(), 2);
    assert_eq!(
        count(
            &ev,
            |e| matches!(&e.body, EventKind::DayEnded(d) if d.day == 13)
        ),
        1
    );
    // A source id is in at most one note.
    let mut all: Vec<String> = distilled(&ev).into_iter().flat_map(|d| d.1).collect();
    let n = all.len();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), n);
    drop(engine);
    h.assert_replay_equal();
}

/// The highest number minted per id prefix in `text` (`mem_0007` → mem 7).
fn max_ids(text: &str) -> Vec<(String, u64)> {
    let mut out: std::collections::BTreeMap<String, u64> = Default::default();
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'_' && i + 4 < b.len() && b[i + 1..].iter().take(4).all(u8::is_ascii_digit) {
            let mut s = i;
            while s > 0 && b[s - 1].is_ascii_lowercase() {
                s -= 1;
            }
            let mut e = i + 1;
            while e < b.len() && b[e].is_ascii_digit() {
                e += 1;
            }
            if s < i {
                let prefix = text[s..i].to_owned();
                let n: u64 = text[i + 1..e].parse().unwrap();
                let m = out.entry(prefix).or_insert(0);
                *m = (*m).max(n);
            }
            i = e;
        } else {
            i += 1;
        }
    }
    out.into_iter().collect()
}

/// Carried from the Task 8 review: a crash after the first memory of a
/// reflection was written. Resume does not reflect that persona again
/// that day (the partial set stays; nothing extra is recorded).
#[tokio::test]
async fn reflection_crash_after_first_memory_is_not_redone() {
    // The full day, in a first room.
    let full = Harness::new("reflection_crash_full");
    let cfg = cfg();
    let mut engine = start(&full, &cfg, Arc::new(full.mock("distillation")));
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let all = full.store.events(None).unwrap();
    let first_memory = all
        .iter()
        .find(|e| {
            matches!(&e.body, EventKind::MemoryWritten(m)
                if m.day == 1 && m.persona_id.as_str() == "innovator")
        })
        .unwrap()
        .seq;

    // The same log, cut right after that memory: the process died there.
    let mut h = Harness::new("reflection_crash");
    let prefix: Vec<Event> = all.into_iter().filter(|e| e.seq <= first_memory).collect();
    for e in &prefix {
        h.store.import(e).unwrap();
    }
    let text = String::from_utf8(room_core::event::write_jsonl(&prefix).unwrap()).unwrap();
    for (p, n) in max_ids(&text) {
        for _ in 0..n {
            let _ = room_core::id::IdGen::next_id(&*h.ids, &p);
        }
    }
    let last = prefix.last().unwrap().ts.unix_millis();
    h.clock.advance_millis(
        last - room_core::time::Timestamp::parse_rfc3339(room_e2e::START)
            .unwrap()
            .unix_millis()
            + 1000,
    );

    let mut engine = resume(&h, &cfg, Arc::new(h.mock("distillation")));
    assert_eq!(engine.day, 1);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let reflect_requests = |p: &str| {
        count(&ev, |e| {
            e.day == Some(1)
                && e.turn_id.is_none()
                && e.actor.id == p
                && matches!(e.body, EventKind::ModelRequest(_))
        })
    };
    assert_eq!(reflect_requests("innovator"), 1, "not reflected again");
    assert_eq!(reflect_requests("moderator"), 1);
    let memories = |p: &str| {
        count(&ev, |e| {
            matches!(&e.body, EventKind::MemoryWritten(m)
                if m.day == 1 && m.persona_id.as_str() == p)
        })
    };
    assert_eq!(memories("innovator"), 1, "the partial set is kept");
    assert_eq!(memories("moderator"), 3);
    // Nothing extra was recorded for the innovator's broken reflection.
    assert_eq!(
        count(
            &ev,
            |e| matches!(&e.body, EventKind::ToolResult(r) if r.tool == "reflect")
        ),
        1
    );
    assert_eq!(
        count(&ev, |e| matches!(e.body, EventKind::ReflectionFailed(_))),
        0
    );
    assert_eq!(
        count(
            &ev,
            |e| matches!(&e.body, EventKind::DayEnded(d) if d.day == 1)
        ),
        1
    );
    h.assert_replay_equal();
}

/// Fix round 1 (ruling D13): a backlog of more than `DISTILL_BATCH`
/// uncovered episodes is distilled over successive days, 20 at a time,
/// oldest first, without a failure.
#[tokio::test]
async fn backlog_is_distilled_twenty_at_a_time() {
    let h = Harness::new("distill_backlog");
    let cfg = cfg();
    let mut engine = start(&h, &cfg, Arc::new(h.mock("distillation")));
    // Days 31–38 keep everything close (a long retention), so 24 of the
    // innovator's episodes pile up; then retention drops to one day.
    engine.day = 31;
    engine.knobs.persona.memory_retention_days = 100;
    assert_eq!(engine.run(Some(8)).await.unwrap(), DayOutcome::Completed);
    engine.knobs.persona.memory_retention_days = 1;
    let ev = events(&h);
    assert!(distilled(&ev).is_empty());
    let backlog: Vec<String> = (31..=37)
        .flat_map(|d| episodes(&ev, "innovator", d))
        .collect();
    assert_eq!(backlog.len(), 21);
    assert_eq!(room_engine::distill::DISTILL_BATCH, 20);

    // Day 39: the oldest 20 only.
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    let req = distill_requests(&ev, 39, "innovator");
    assert_eq!(req.len(), 1, "no retry");
    let user = req[0]["messages"][1]["content"].as_str().unwrap();
    assert_eq!(
        user.lines().filter(|l| l.starts_with("- [mem_")).count(),
        20
    );
    assert!(!user.contains(&format!("[{}]", backlog[20])), "{user}");
    assert_eq!(
        distilled(&ev),
        [("innovator".to_owned(), backlog[..20].to_vec(), 7, 39)]
    );

    // Day 40: the one left over, then day 38's three.
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    let mut rest = vec![backlog[20].clone()];
    rest.extend(episodes(&ev, "innovator", 38));
    assert_eq!(distilled(&ev)[1], ("innovator".to_owned(), rest, 7, 40));
    assert_eq!(distilled(&ev).len(), 2);
    assert_eq!(
        count(&ev, |e| matches!(e.body, EventKind::ReflectionFailed(_))),
        0
    );
    drop(engine);
    h.assert_replay_equal();
}
