//! Event envelope, kinds and the `events.jsonl` format (spec §15.2).
//!
//! Ways it can fail, each covered below:
//! - A kind name drifts from the design §5.8 list, is duplicated, or is not
//!   `area.verb`; a revert/unretire/trial/idea kind sneaks back in.
//! - A kind has no sample, so its serde shape is never exercised.
//! - kind/payload round trip loses or reorders data, so replay differs.
//! - Envelope keys come out in a different order than spec §15.2 plus
//!   `day`/`round` after `turn_id`, or an absent day/round is omitted
//!   instead of `null`.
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

/// Design §5.8 "v0 event kinds", expanded, in that order.
const DESIGN_KINDS: &[&str] = &[
    "room.started",
    "room.paused",
    "room.resumed",
    "room.collapsed",
    "room.ended",
    "day.started",
    "day.ended",
    "turn.requested",
    "turn.spoken",
    "model.request",
    "model.response",
    "tool.called",
    "tool.result",
    "memory.written",
    "memory.accessed",
    "memory.distilled",
    "persona.seated",
    "persona.versioned",
    "persona.retired",
    "persona.born",
    "vitality.computed",
    "stagnation.flagged",
    "rule.proposed",
    "rule.voted",
    "rule.applied",
    "rule.rejected",
    "vote.called",
    "vote.cast",
    "vote.closed",
    "reflection.failed",
    "escape_attempt",
    "action.requested",
    "action.approved",
    "action.denied",
    "action.replied",
    "action.clamped",
    "budget.clamped",
    "budget.reserved", // v1 Task 2
    "budget.settled",  // v1 Task 2
    "human.nudged",
    "human.replied",
    "human.silent",
    "kill.pulled",
    "store.upgraded",         // v1 Task 1
    "commons.noted",          // v1 Task 4
    "memory.embedded",        // v1 Task 5
    "commons.embedded",       // v1 Task 5
    "embed.disabled_for_day", // v1 Task 5 fix round 1
    "audit.started",          // v1 Task 7
    "memory.audited",         // v1 Task 7
    "memory.quarantined",     // v1 Task 7
    "audit.failed",           // v1 Task 7
    "action.send_started",    // v1 Task 8
    "action.sent",            // v1 Task 8
    "action.send_failed",     // v1 Task 8
    "digest.send_started",    // v1 Task 8
    "digest.sent",            // v1 Task 8
    "digest.send_failed",     // v1 Task 8
    "chronicle.written",      // chronicler
    "chronicle.failed",       // chronicler
    "chronicle.requested",    // chronicle backfill
    "persona.gene_recorded",  // v2 Task 3
    "persona.model_fallback", // v2 Task 3
    "persona.model_restored", // v2 Task 3
    "stagnation.nominated",   // v2 Task 4
    "supervisor.judged",      // v2 Task 4
    "supervisor.failed",      // v2 Task 4
    "child.wished",           // v2 Task 5
    "child.wish_lapsed",      // v2 Task 5
    "stagnation.deferred",    // v2 final fix wave (C1)
    "turn.passed",            // v2.1 Task 2
    "rule.retired",           // v2.1 Task 7
    "persona.tools_granted",
    "norm.proposed", // v2.1 Task 3
    "norm.passed",
    "norm.repealed",
    "norm.rejected",
    "whisper.sent",              // v2.1 Task 4
    "news.arrived",              // news from outside
    "news.failed",               // news from outside
    "persona.genotype_recorded", // v2.2 Task 2 (G14)
    "floor.given",               // v2.2 Task 5b (G18)
    "floor.spent",               // v2.2 Task 5b (G18)
    "human.shown",               // reply reaches requester
    "operator.said",             // operator broadcast
    "outcome.shown",             // requester learns outcome
    "wealth.minted",             // v3 Task 1
    "wealth.spent",              // v3 Task 1
    "wealth.paid",               // v3 Task 1
    "wealth.taxed",              // v3 Task 1
    "wealth.fined",              // v3 Task 1
    "wealth.inherited",          // v3 Task 1
    "loan.made",                 // v3 Task 1
    "loan.due",                  // v3 Task 1
    "loan.repaid",               // v3 Task 1
    "pact.proposed",             // v3 Task 1
    "pact.accepted",             // v3 Task 1
    "act.proposed",              // v3 Task 1
    "act.passed",                // v3 Task 1
    "act.rejected",              // v3 Task 1
    "neighbours.shown",          // v3 Task 1
    "budget.share",              // v3 Task 1
    "envoy.agreed",              // v3 Task 1
    "envoy.sent",                // v3 Task 1
    "envoy.arrived",             // v3 Task 1
    "envoy.returned",            // v3 Task 1
    "envoy.lapsed",              // v3 Task 1
    "petition.filed",            // v3 Task 1
    "petition.admitted",         // v3 Task 1
    "petition.lapsed",           // v3 Task 1
    "persona.departed",          // v3 Task 1
    "persona.arrived",           // v3 Task 1
    "founding.proposed",         // v3 Task 1
    "founding.joined",           // v3 Task 1
    "founding.lapsed",           // v3 Task 1
    "room.founded",              // v3 Task 1
    "newcomer.lapsed",           // v3.1 Task 2
    "claim.filed",               // v3.2 Task 2
    "claim.settled",             // v3.2 Task 2
    "job.posted",                // v3.2 Task 3
    "job.awarded",               // v3.2 Task 3
    "job.cancelled",             // v3.2 Task 3
    "world.profit",              // v3.2 Task 4
    "world.loss",                // v3.2 Task 4
    "world.cost",                // v3.2 Task 4
    "ties.offered",              // v4 Task 1
    "ties.opened",
    "ties.lapsed",
    "ties.closed",
    "board.posted",
    "merge.offered",
    "merge.lapsed",
    "merge.agreed",
    "room.merged",
    "merge.received",
    "founding.endowed",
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
        .day(3)
        .round(2)
        .cost(Cost {
            input_tokens: 11_840,
            cached_tokens: 8_200,
            output_tokens: 212,
            usd: samples::f(0.0019),
            estimated: false,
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
fn kind_names_match_design() {
    assert_eq!(EventKind::NAMES, DESIGN_KINDS);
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

/// Mustafa: no revert, no reprieve; no idea board, no trait trials.
#[test]
fn no_revert_or_unretire_kind() {
    for name in EventKind::NAMES {
        for banned in ["revert", "unretire", "trial", "idea"] {
            assert!(!name.contains(banned), "{name} contains {banned}");
        }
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
fn envelope_has_day_and_round_in_order() {
    let event = &all_events()[0];
    let line = to_canonical_string(event).unwrap();
    let keys = [
        "seq",
        "id",
        "ts",
        "session_id",
        "group_id",
        "turn_id",
        "day",
        "round",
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
    assert!(line.contains(
        r#""turn_id":"turn_000001","day":3,"round":2,"actor":{"kind":"persona","id":"skeptic","core_version":1}"#
    ));
    assert!(line.ends_with(
        r#""caused_by":null,"cost":{"input_tokens":11840,"cached_tokens":8200,"output_tokens":212,"usd":0.0019,"estimated":false}}"#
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
    let absent = to_canonical_string(&a).unwrap();
    assert_eq!(
        (a.session_id, a.group_id, a.turn_id, a.day, a.round, a.cost),
        (None, None, None, None, None, None)
    );
    assert!(
        absent.contains(r#""turn_id":null,"day":null,"round":null,"#),
        "{absent}"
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
    // v1 Task 1: `kill.pulled` is no longer the last kind.
    let kill = all_events()
        .into_iter()
        .find(|e| matches!(e.body, EventKind::KillPulled(_)))
        .unwrap();
    let mut line = to_canonical_string(&kill).unwrap();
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
        line_of(r#""kind":"room.ended","payload":{"source":"stop_all","reason":null}"#),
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

/// Design §5.1: `mutation` is `none | self_rewrite | blend | random:<operator>`.
#[test]
fn mutation_serialises_as_design_strings() {
    use room_core::kinds::Mutation;
    let cases = [
        (Mutation::None, "\"none\""),
        (Mutation::SelfRewrite, "\"self_rewrite\""),
        (Mutation::Blend, "\"blend\""),
        (
            Mutation::Random("invert_stance".into()),
            "\"random:invert_stance\"",
        ),
    ];
    for (m, s) in cases {
        assert_eq!(serde_json::to_string(&m).unwrap(), s);
        assert_eq!(serde_json::from_str::<Mutation>(s).unwrap(), m);
    }
    for bad in [
        "\"random:\"",
        "\"random\"",
        "\"revert\"",
        "\"Blend\"",
        "{\"random\":\"x\"}",
    ] {
        assert!(
            serde_json::from_str::<Mutation>(bad).is_err(),
            "accepted {bad}"
        );
    }
}

// retarget Task 2: `random:` with no operator would be written but never
// read back, so serialising it must fail instead.
#[test]
fn empty_random_operator_does_not_serialise() {
    use room_core::kinds::Mutation;
    let err = serde_json::to_string(&Mutation::Random(String::new())).unwrap_err();
    assert!(err.to_string().contains("operator"), "{err}");
    assert!(room_core::json::to_canonical_string(&Mutation::Random(String::new())).is_err());
}

// retarget Task 3: a failed call's cost is its pre-call estimate.
#[test]
fn cost_estimated_flag_round_trips_and_defaults_false() {
    let flagged: Cost = serde_json::from_str(
        r#"{"input_tokens":1,"cached_tokens":0,"output_tokens":2,"usd":0.5,"estimated":true}"#,
    )
    .unwrap();
    assert!(flagged.estimated);
    assert!(
        serde_json::to_string(&flagged)
            .unwrap()
            .ends_with(r#""estimated":true}"#)
    );
    let old: Cost =
        serde_json::from_str(r#"{"input_tokens":1,"cached_tokens":0,"output_tokens":2,"usd":0.5}"#)
            .unwrap();
    assert!(!old.estimated, "a cost without the flag is a reported cost");
}
