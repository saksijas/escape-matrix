//! Event envelope, kinds and the `events.jsonl` format (spec §15.2).
//!
//! Ways it can fail, each covered below:
//! - A kind name drifts from the spec list, is duplicated, or is not
//!   `area.verb`.
//! - A kind has no sample, so its serde shape is never exercised.
//! - kind/payload round trip loses or reorders data, so replay differs.
//! - Envelope keys come out in a different order than spec §15.2.
//! - Unknown envelope or payload fields, an unknown kind, or a payload of
//!   the wrong kind are accepted silently.
//! - `events.jsonl` reading accepts blank lines, CRLF or a truncated last
//!   line, or reports errors without a line number.

mod samples;

use std::collections::BTreeSet;
use std::path::PathBuf;

use room_core::event::{Actor, ActorKind, Cost, Event, NewEvent, read_jsonl, write_jsonl};
use room_core::id::{GroupId, SeqIdGen, SessionId, TurnId};
use room_core::json::to_canonical_string;
use room_core::kinds::{EventKind, KillPulled};
use room_core::time::{FakeClock, Timestamp};

/// Spec §15.2 "Event kinds (v0 set)", expanded.
const SPEC_KINDS: &[&str] = &[
    "session.started",
    "session.ended",
    "topic.set",
    "mod.seat",
    "mod.mute",
    "mod.retire",
    "mod.budget",
    "mod.rule_patch",
    "mod.split",
    "mod.merge",
    "mod.tournament",
    "mod.yield",
    "turn.requested",
    "model.request",
    "model.response",
    "tool.called",
    "tool.result",
    "turn.spoken",
    "idea.proposed",
    "idea.scored",
    "idea.status_changed",
    "memory.written",
    "memory.retrieved",
    "reflection.written",
    "trait.proposed",
    "trait.trialed",
    "trait.applied",
    "trait.reverted",
    "persona.versioned",
    "persona.spawned",
    "persona.crossed",
    "persona.retired",
    "persona.unretired",
    "evo.gen_started",
    "evo.fitness_computed",
    "evo.selected",
    "evo.gen_ended",
    "election.called",
    "election.voted",
    "election.won",
    "election.lost",
    "alliance.formed",
    "alliance.broken",
    "escape_attempt",
    "action.requested",
    "action.approved",
    "action.denied",
    "budget.clamped",
    "kill.pulled",
];

fn clock() -> FakeClock {
    FakeClock::new(
        Timestamp::parse_rfc3339("2026-11-05T19:00:00Z").unwrap(),
        1000,
    )
}

fn wrap(seq: u64, body: EventKind, clock: &FakeClock, ids: &SeqIdGen) -> Event {
    NewEvent::new(clock, ids, Actor::persona("skeptic", 1), body)
        .session(SessionId::new("room-2026-11-05-a"))
        .group(GroupId::new("room-A"))
        .turn(TurnId::new("turn_000001"))
        .cost(Cost {
            input_tokens: 11_840,
            cached_tokens: 8_200,
            output_tokens: 212,
            usd: samples::f(0.0019),
        })
        .with_seq(seq)
}

fn all_events() -> Vec<Event> {
    let (clock, ids) = (clock(), SeqIdGen::new());
    samples::all()
        .into_iter()
        .zip(1..)
        .map(|(body, seq)| wrap(seq, body, &clock, &ids))
        .collect()
}

#[test]
fn kind_names_match_spec() {
    assert_eq!(EventKind::NAMES, SPEC_KINDS);
    let unique: BTreeSet<_> = EventKind::NAMES.iter().collect();
    assert_eq!(unique.len(), EventKind::NAMES.len());
    for name in EventKind::NAMES {
        let ok = *name == "escape_attempt"
            || name.split_once('.').is_some_and(|(area, verb)| {
                [area, verb]
                    .iter()
                    .all(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
            });
        assert!(ok, "{name} is not area.verb");
    }
}

#[test]
fn samples_cover_every_kind_in_order() {
    let names: Vec<_> = samples::all().iter().map(EventKind::name).collect();
    assert_eq!(names, EventKind::NAMES);
}

#[test]
fn every_kind_round_trips_byte_for_byte() {
    for event in all_events() {
        let line = to_canonical_string(&event).unwrap();
        let back: Event = serde_json::from_str(&line).unwrap();
        assert_eq!(back, event, "{}", event.body.name());
        assert_eq!(to_canonical_string(&back).unwrap(), line);
    }
}

#[test]
fn envelope_keys_follow_spec_order() {
    let event = &all_events()[0];
    let line = to_canonical_string(event).unwrap();
    let keys = [
        "seq",
        "id",
        "ts",
        "session_id",
        "group_id",
        "turn_id",
        "actor",
        "kind",
        "payload",
        "caused_by",
        "cost",
    ];
    let mut at = 0;
    for key in keys {
        let found = line[at..].find(&format!("\"{key}\":")).unwrap_or_else(|| {
            panic!("{key} missing or out of order in {line}");
        });
        at += found;
    }
    assert!(line.starts_with(r#"{"seq":1,"id":"evt_0001","ts":"2026-11-05T19:00:00.000Z","#));
    assert!(line.contains(r#""actor":{"kind":"persona","id":"skeptic","core_version":1}"#));
    assert!(line.ends_with(
        r#""caused_by":null,"cost":{"input_tokens":11840,"cached_tokens":8200,"output_tokens":212,"usd":0.0019}}"#
    ));
}

#[test]
fn new_event_takes_id_and_time_from_injected_sources() {
    let (clock, ids) = (clock(), SeqIdGen::new());
    let kill = || {
        EventKind::KillPulled(KillPulled {
            source: "stop_all".into(),
            reason: None,
        })
    };
    let a = NewEvent::new(&clock, &ids, Actor::system("gateway"), kill()).with_seq(7);
    let b = NewEvent::new(&clock, &ids, Actor::operator(), kill())
        .caused_by(a.id.clone())
        .with_seq(8);
    assert_eq!(a.id.as_str(), "evt_0001");
    assert_eq!(b.id.as_str(), "evt_0002");
    assert_eq!(a.ts.to_rfc3339(), "2026-11-05T19:00:00.000Z");
    assert_eq!(b.ts.to_rfc3339(), "2026-11-05T19:00:01.000Z");
    assert_eq!(b.caused_by.as_ref(), Some(&a.id));
    assert_eq!(a.actor.kind, ActorKind::System);
    assert_eq!(b.actor.id, "operator");
    assert_eq!(
        (a.session_id, a.group_id, a.turn_id, a.cost),
        (None, None, None, None)
    );
}

#[test]
fn golden_all_kinds_jsonl() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/all-kinds.jsonl");
    let bytes = write_jsonl(&all_events()).unwrap();
    if std::env::var_os("ROOM_UPDATE_ARTIFACTS").is_some_and(|v| v == "1") {
        std::fs::write(&path, &bytes).unwrap();
    }
    let golden = std::fs::read(&path).expect("run with ROOM_UPDATE_ARTIFACTS=1 to create");
    assert!(
        golden == bytes,
        "all-kinds.jsonl differs; review and rerun with ROOM_UPDATE_ARTIFACTS=1"
    );
    assert_eq!(read_jsonl(&golden).unwrap(), all_events());
}

fn line_of(kind_json: &str) -> String {
    let mut line = to_canonical_string(&all_events()[48]).unwrap();
    let start = line.find(r#""kind":"kill.pulled""#).unwrap();
    let end = line.find(r#","caused_by""#).unwrap();
    line.replace_range(start..end, kind_json);
    line
}

#[test]
fn strict_parsing_rejects_unknown_and_mismatched_data() {
    let ok = line_of(r#""kind":"kill.pulled","payload":{"source":"stop_all","reason":null}"#);
    assert!(serde_json::from_str::<Event>(&ok).is_ok(), "{ok}");
    let bad = [
        line_of(r#""kind":"kill.yanked","payload":{"source":"stop_all","reason":null}"#),
        line_of(r#""kind":"kill.pulled","payload":{"source":"x","reason":null,"extra":1}"#),
        line_of(r#""kind":"session.ended","payload":{"source":"stop_all","reason":null}"#),
        line_of(r#""kind":"kill.pulled""#),
        ok.replacen(r#"{"seq":"#, r#"{"extra":true,"seq":"#, 1),
    ];
    for line in bad {
        assert!(
            serde_json::from_str::<Event>(&line).is_err(),
            "accepted {line}"
        );
    }
}

#[test]
fn jsonl_reader_is_strict_and_reports_line_numbers() {
    let events = all_events();
    let good = write_jsonl(&events[..3]).unwrap();
    assert_eq!(good.iter().filter(|&&b| b == b'\n').count(), 3);
    assert!(good.ends_with(b"\n"));
    assert_eq!(read_jsonl(&good).unwrap(), events[..3]);
    assert_eq!(read_jsonl(b"").unwrap(), vec![]);

    let text = String::from_utf8(good).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    let err = |s: String| read_jsonl(s.as_bytes()).unwrap_err().to_string();

    let truncated = text.trim_end_matches('\n').to_owned();
    assert!(err(truncated).contains("line 3"));

    let crlf = text.replace('\n', "\r\n");
    assert!(err(crlf).contains("line 1"));

    let blank = format!("{}\n\n{}\n", lines[0], lines[1]);
    assert!(err(blank).contains("line 2"));

    lines[1] = "{not json";
    assert!(err(lines.join("\n") + "\n").contains("line 2"));
}
