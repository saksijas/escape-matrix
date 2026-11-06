//! Run-harness checkpoint *drift auditor and quarantine* (v1 Task 7;
//! design v1 §5.4 D29, §9 D35 and D37).
//!
//! Ways it can fail, each covered below:
//! - A `corrupted` note is not quarantined, or its copies (notes whose
//!   `links` name it) are not, or a copy is quarantined without `via`.
//! - A copy is audited on its own instead of through its original.
//! - A `drifted` note is quarantined (wandering is desirable).
//! - A quarantined note is still recalled in a turn, scored by retrieval,
//!   or copied into a newborn.
//! - The auditor runs more than once in a real Europe/Sarajevo week, not
//!   on the first sim day after Monday 00:00 local, or by UTC instead of
//!   local time.
//! - A malformed audit reply blocks the day or writes verdicts; its notes
//!   are not judged next week.
//! - The author is never told, or told again on a later day (D37).
//! - Any row is edited or deleted (the dump before is not a subset of the
//!   dump after), or the quarantine tables accept `UPDATE`/`DELETE`.
//! - Live projections differ from their replay.

use std::collections::BTreeSet;
use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{ActorKind, Event};
use room_core::id::{MemoryId, PersonaId, RoomId, SessionId};
use room_core::kinds::{AuditVerdict, EventKind, MemoryKind};
use room_core::time::Timestamp;
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_engine::retrieval::{Query, score_memories};
use room_llm::MockTransport;
use serde_json::Value;

const ROOM: &str = "room-audit";
/// The first instant of the second real week (Monday 2026-11-09 00:00
/// Europe/Sarajevo, CET).
const MONDAY: &str = "2026-11-08T23:00:00.000Z";

fn cfg() -> OuterConfig {
    room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 1\n\
         [persona]\nstagnation_days = 2\nmutation_rate = 0.0\nmemory_retention_days = 1\n\
         [social]\nseed_memories = \"rich\"\n",
    )
}

fn start(h: &Harness, mock: Arc<MockTransport>) -> Engine {
    let cfg = cfg();
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, mock, kill.clone(), None);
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
    .unwrap()
}

fn room() -> RoomId {
    RoomId::new(ROOM)
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

/// Moves the fake clock forward to `to` (never back).
fn advance_to(h: &Harness, to: &str) {
    let to = Timestamp::parse_rfc3339(to).unwrap().unix_millis();
    let now = room_core::time::Clock::now(&*h.clock).unix_millis();
    assert!(now <= to, "the clock is already past {to}");
    h.clock.advance_millis(to - now);
}

async fn day(engine: &mut Engine) {
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
}

/// Days 1 and 2 (the first week's audit fails twice, the child copies two
/// notes), then the week turns and day 3 audits.
async fn run_to_quarantine(h: &Harness) -> Engine {
    let mock = Arc::new(h.mock("audit"));
    let mut engine = start(h, mock);
    day(&mut engine).await;
    day(&mut engine).await;
    advance_to(h, MONDAY);
    day(&mut engine).await;
    engine
}

fn m(id: &str) -> MemoryId {
    MemoryId::new(id)
}

/// Auditor model requests: (day, body).
fn audit_requests(ev: &[Event]) -> Vec<(u32, Value)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) if e.actor.id == "auditor" => {
                assert_eq!(e.actor.kind, ActorKind::System);
                Some((e.day.unwrap(), r.body.clone()))
            }
            _ => None,
        })
        .collect()
}

fn audited(ev: &[Event]) -> Vec<(MemoryId, AuditVerdict, u32)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::MemoryAudited(a) => Some((a.memory_id.clone(), a.verdict, e.day.unwrap())),
            _ => None,
        })
        .collect()
}

fn quarantines(ev: &[Event]) -> Vec<(Event, room_core::kinds::MemoryQuarantined)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::MemoryQuarantined(q) => Some((e.clone(), q.clone())),
            _ => None,
        })
        .collect()
}

fn audit_starts(ev: &[Event]) -> Vec<(u32, String)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::AuditStarted(s) => Some((e.day.unwrap(), s.week.clone())),
            _ => None,
        })
        .collect()
}

/// Reflection requests by `persona`: (day, every message's text joined).
fn reflections(ev: &[Event], persona: &str) -> Vec<(u32, String)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r)
                if e.actor.id == persona && r.body["tools"][0]["function"]["name"] == "reflect" =>
            {
                Some((e.day.unwrap(), r.body["messages"].to_string()))
            }
            _ => None,
        })
        .collect()
}

fn text_of(ev: &[Event], id: &str) -> String {
    ev.iter()
        .find_map(|e| match &e.body {
            EventKind::MemoryWritten(w) if w.memory_id.as_str() == id => Some(w.text.clone()),
            _ => None,
        })
        .unwrap()
}

#[tokio::test]
async fn corrupted_note_is_quarantined_with_its_copies() {
    let h = Harness::new("audit");
    let engine = run_to_quarantine(&h).await;
    drop(engine);
    let ev = events(&h);

    // Week one (Thursday 2026-11-05): one pass on day 2, its reply
    // malformed twice; recorded as failed, no verdict, the day went on.
    let starts = audit_starts(&ev);
    assert_eq!(
        starts,
        [(2, "2026-11-02".to_owned()), (3, "2026-11-09".to_owned())]
    );
    let reqs = audit_requests(&ev);
    assert_eq!(
        reqs.iter().map(|(d, _)| *d).collect::<Vec<_>>(),
        [2, 2, 3],
        "a retry on day 2, one call on day 3"
    );
    for (_, body) in &reqs {
        // D12: forced to the one tool.
        assert_eq!(body["tool_choice"]["function"]["name"], "audit");
        assert_eq!(body["tools"].as_array().unwrap().len(), 1);
    }
    let failed: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::AuditFailed(f) => Some((e.day.unwrap(), f.memory_ids.clone())),
            _ => None,
        })
        .collect();
    let first_week = vec![m("mem_0037"), m("mem_0038"), m("mem_0039"), m("mem_0040")];
    assert_eq!(failed, [(2, first_week.clone())]);
    assert!(audited(&ev).iter().all(|(_, _, d)| *d == 3));

    // The child born on day 2 copied innovator's and video-desk's notes.
    let copies: Vec<(String, Vec<String>)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::MemoryWritten(w)
                if w.kind == MemoryKind::Distilled && !w.links.is_empty() =>
            {
                Some((w.memory_id.to_string(), w.links.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        copies,
        [
            ("mem_0041".to_owned(), vec!["mem_0037".to_owned()]),
            ("mem_0042".to_owned(), vec!["mem_0039".to_owned()]),
        ]
    );

    // Day 3: the originals only (the copies never), each judged once.
    let verdicts = audited(&ev);
    let ids: Vec<&str> = verdicts.iter().map(|(id, _, _)| id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "mem_0037", "mem_0038", "mem_0039", "mem_0040", "mem_0057", "mem_0058", "mem_0059"
        ]
    );
    assert_eq!(verdicts[0].1, AuditVerdict::Corrupted);
    assert_eq!(verdicts[2].1, AuditVerdict::Drifted);

    // The call shows each note with its sources' text.
    let day3 = reqs[2].1["messages"].to_string();
    assert!(day3.contains("mem_0037"));
    assert!(day3.contains(&text_of(&ev, "mem_0037")));
    assert!(
        day3.contains(&text_of(&ev, "mem_0001")),
        "a source of mem_0037"
    );
    assert!(
        !day3.contains("mem_0041"),
        "a copy is judged through its original"
    );

    // Quarantine: the note, then its copy via the original.
    let q = quarantines(&ev);
    assert_eq!(q.len(), 2);
    assert_eq!(
        (q[0].1.memory_id.as_str(), q[0].1.via.as_ref()),
        ("mem_0037", None)
    );
    assert_eq!(
        (
            q[1].1.memory_id.as_str(),
            q[1].1.via.as_ref().map(MemoryId::as_str)
        ),
        ("mem_0041", Some("mem_0037"))
    );
    assert!(q[0].1.reason.contains("no source says so"));
    assert_eq!(q[1].1.reason, q[0].1.reason);
    let audited_ev = ev
        .iter()
        .find(|e| matches!(&e.body, EventKind::MemoryAudited(a) if a.memory_id.as_str() == "mem_0037"))
        .unwrap();
    assert_eq!(q[0].0.caused_by.as_ref(), Some(&audited_ev.id));
    assert_eq!(q[0].0.actor.id, "auditor");
    assert_eq!(
        h.store.quarantined(&room()).unwrap(),
        BTreeSet::from([m("mem_0037"), m("mem_0041")])
    );

    // The day report lists the verdicts and the quarantine.
    let path = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::DayEnded(d) if d.day == 3 => d.report_path.clone(),
            _ => None,
        })
        .unwrap();
    let report = std::fs::read_to_string(h.dir.path().join(path)).unwrap();
    assert!(report.contains("\n## Audit\n"), "{report}");
    assert!(
        report.contains("- mem_0037 (innovator): corrupted"),
        "{report}"
    );
    assert!(
        report.contains("- mem_0039 (video-desk): drifted"),
        "{report}"
    );
    assert!(
        report.contains("- quarantined mem_0041 (persona_0001), a copy of mem_0037"),
        "{report}"
    );

    h.assert_artifact(&room());
    h.assert_replay_equal();
}

#[tokio::test]
async fn drifted_note_is_kept() {
    let h = Harness::new("audit_drifted");
    let mut engine = run_to_quarantine(&h).await;
    day(&mut engine).await;
    drop(engine);
    let ev = events(&h);
    assert!(
        audited(&ev)
            .iter()
            .any(|(id, v, _)| id.as_str() == "mem_0039" && *v == AuditVerdict::Drifted)
    );
    let q = h.store.quarantined(&room()).unwrap();
    assert!(!q.contains(&m("mem_0039")));
    assert!(!q.contains(&m("mem_0042")), "nor its copy");
    let query = Query {
        text: "",
        vector: None,
    };
    let scored = score_memories(
        &h.store,
        &room(),
        &PersonaId::new("video-desk"),
        &query,
        4,
        0.0,
    )
    .unwrap();
    assert!(
        scored
            .iter()
            .any(|s| s.memory.memory_id.as_str() == "mem_0039")
    );
}

#[tokio::test]
async fn quarantined_note_never_retrieved_or_inherited() {
    let h = Harness::new("audit_retrieval");
    let mut engine = run_to_quarantine(&h).await;
    let ev = events(&h);
    let q_seq = quarantines(&ev)[0].0.seq;
    let quarantined = BTreeSet::from(["mem_0037".to_owned(), "mem_0041".to_owned()]);
    // Recalled before the audit, so the exclusion is what stops it later.
    assert!(ev.iter().any(|e| e.seq < q_seq
        && matches!(&e.body, EventKind::MemoryAccessed(a) if a.memory_id.as_str() == "mem_0037")));
    for _ in 0..5 {
        day(&mut engine).await;
    }
    drop(engine);
    let ev = events(&h);
    let after: Vec<&Event> = ev.iter().filter(|e| e.seq > q_seq).collect();
    for e in &after {
        match &e.body {
            EventKind::MemoryAccessed(a) => {
                assert!(
                    !quarantined.contains(a.memory_id.as_str()),
                    "recalled {e:?}"
                )
            }
            EventKind::MemoryWritten(w) => assert!(
                w.links.iter().all(|l| !quarantined.contains(l)),
                "copied {e:?}"
            ),
            EventKind::PersonaBorn(b) => assert!(
                b.inherited_memory_ids
                    .iter()
                    .all(|i| !quarantined.contains(i.as_str())),
                "inherited {e:?}"
            ),
            _ => {}
        }
    }
    // A birth after the quarantine drew on a persona holding one, so the
    // check above means something.
    let holders = ["innovator", "persona_0001"];
    assert!(
        after.iter().any(|e| matches!(&e.body,
            EventKind::PersonaBorn(b) if b.parents.iter().any(|p| holders.contains(&p.as_str())))),
        "no birth after the quarantine had innovator or persona_0001 as a parent"
    );
    let query = Query {
        text: "What innovator kept from before the room.",
        vector: None,
    };
    for persona in holders {
        let scored =
            score_memories(&h.store, &room(), &PersonaId::new(persona), &query, 8, 0.0).unwrap();
        assert!(
            scored
                .iter()
                .all(|s| !quarantined.contains(s.memory.memory_id.as_str()))
        );
    }
    h.assert_replay_equal();
}

#[tokio::test]
async fn auditor_runs_once_per_real_week() {
    let h = Harness::new("audit_weekly");
    let mock = Arc::new(h.mock("audit"));
    let mut engine = start(&h, mock);
    // Week of Monday 2026-11-02 (the clock starts Thursday 2026-11-05).
    day(&mut engine).await;
    day(&mut engine).await; // the week's pass (its reply fails)
    day(&mut engine).await; // unaudited notes, same week: no pass
    // Sunday 23:30 in Sarajevo (22:30 UTC): still the same week.
    advance_to(&h, "2026-11-08T22:30:00.000Z");
    day(&mut engine).await;
    // Monday 00:00 in Sarajevo, still Sunday in UTC: a new week.
    advance_to(&h, MONDAY);
    day(&mut engine).await;
    day(&mut engine).await; // same week again: no pass
    drop(engine);
    let ev = events(&h);
    assert_eq!(
        audit_starts(&ev),
        [(2, "2026-11-02".to_owned()), (5, "2026-11-09".to_owned())]
    );
    let days: BTreeSet<u32> = audit_requests(&ev).iter().map(|(d, _)| *d).collect();
    assert_eq!(days, BTreeSet::from([2, 5]));
    // The failed week's notes were judged the next week, with day 3's.
    let judged: Vec<(String, u32)> = audited(&ev)
        .into_iter()
        .map(|(id, _, d)| (id.to_string(), d))
        .collect();
    assert_eq!(judged.len(), 7);
    assert!(judged.iter().all(|(_, d)| *d == 5));
    h.assert_artifact(&room());
    h.assert_replay_equal();
}

#[tokio::test]
async fn author_learns_of_quarantine_in_next_reflection() {
    let h = Harness::new("audit_notice");
    let mut engine = run_to_quarantine(&h).await;
    day(&mut engine).await;
    day(&mut engine).await;
    drop(engine);
    let ev = events(&h);
    let reason = quarantines(&ev)[0].1.reason.clone();
    let told = |persona: &str, day: u32, needle: &str| -> Vec<bool> {
        reflections(&ev, persona)
            .into_iter()
            .filter(|(d, _)| *d == day)
            .map(|(_, text)| text.contains(needle))
            .collect()
    };
    let note = format!("Your note mem_0037 was quarantined: {reason}");
    assert!(!told("innovator", 3, &note).is_empty());
    assert!(told("innovator", 3, &note).iter().all(|t| !t), "not before");
    let day4 = told("innovator", 4, &note);
    assert!(!day4.is_empty() && day4.iter().all(|t| *t), "told on day 4");
    assert!(
        told("innovator", 5, "quarantined").iter().all(|t| !t),
        "once"
    );
    assert!(!told("innovator", 5, "quarantined").is_empty());
    // The copy's holder is told too, naming the original.
    let copy = told(
        "persona_0001",
        4,
        "Your note mem_0041 (a copy of mem_0037) was quarantined",
    );
    assert!(!copy.is_empty() && copy.iter().all(|t| *t));
    // Nobody else is.
    assert!(told("moderator", 4, "quarantined").iter().all(|t| !t));
}

#[tokio::test]
async fn audit_never_edits_a_row() {
    let h = Harness::new("audit_rows");
    let mock = Arc::new(h.mock("audit"));
    let mut engine = start(&h, mock);
    day(&mut engine).await;
    day(&mut engine).await;
    advance_to(&h, MONDAY);
    let rows = |dump: &str| -> BTreeSet<String> {
        let mut table = String::new();
        let mut out = BTreeSet::new();
        for line in dump.lines() {
            match line.strip_prefix("# ") {
                Some(t) => table = t.to_owned(),
                None => {
                    out.insert(format!("{table}\t{line}"));
                }
            }
        }
        out
    };
    let before = rows(&h.store.dump().unwrap());
    day(&mut engine).await;
    drop(engine);
    let after = rows(&h.store.dump().unwrap());
    let lost: Vec<&String> = before.difference(&after).collect();
    assert!(lost.is_empty(), "rows changed or removed: {lost:?}");
    assert!(!quarantines(&events(&h)).is_empty());
    let memories =
        |set: &BTreeSet<String>| set.iter().filter(|r| r.starts_with("memories\t")).count();
    assert!(memories(&after) >= memories(&before));
    for sql in [
        "UPDATE memory_quarantine SET reason = 'x'",
        "DELETE FROM memory_quarantine",
        "UPDATE memory_audits SET verdict = 'faithful'",
        "DELETE FROM memory_audits",
        "UPDATE memories SET text = 'x' WHERE memory_id = 'mem_0037'",
    ] {
        assert!(h.store.conn().execute(sql, []).is_err(), "{sql}");
    }
    h.assert_replay_equal();
}

// Fix round 1: the provider-failure path.
#[tokio::test]
async fn audit_provider_failure_never_blocks_the_day() {
    let h = Harness::new("audit_outage");
    let mock = Arc::new(h.mock("audit_outage"));
    let mut engine = start(&h, mock);
    day(&mut engine).await;
    // Day 2: the audit provider answers HTTP 503 (after the router's
    // retries); the day still completes.
    day(&mut engine).await;
    let ev = events(&h);
    let failed: Vec<(Event, room_core::kinds::AuditFailed)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::AuditFailed(f) => Some((e.clone(), f.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(failed.len(), 1);
    let (failed_ev, f) = &failed[0];
    assert_eq!(failed_ev.day, Some(2));
    assert_eq!(
        f.memory_ids,
        [m("mem_0037"), m("mem_0038"), m("mem_0039"), m("mem_0040")]
    );
    assert!(f.reason.contains("503"), "{}", f.reason);
    assert!(audited(&ev).is_empty());
    let ended = ev
        .iter()
        .find(|e| matches!(&e.body, EventKind::DayEnded(d) if d.day == 2))
        .expect("day 2 ended");
    assert!(ended.seq > failed_ev.seq, "day.ended follows the failure");
    assert!(
        !ev.iter()
            .any(|e| matches!(&e.body, EventKind::RoomPaused(_))),
        "the room was not paused"
    );
    // Next week: the failed notes are judged, with day 3's.
    advance_to(&h, MONDAY);
    day(&mut engine).await;
    drop(engine);
    let ev = events(&h);
    let judged: Vec<String> = audited(&ev)
        .into_iter()
        .filter(|(_, _, d)| *d == 3)
        .map(|(id, _, _)| id.to_string())
        .collect();
    assert_eq!(
        judged,
        [
            "mem_0037", "mem_0038", "mem_0039", "mem_0040", "mem_0057", "mem_0058", "mem_0059"
        ]
    );
    h.assert_artifact(&room());
    h.assert_replay_equal();
}
