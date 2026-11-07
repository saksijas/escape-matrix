//! Vitality numbers (design §5.4; plan Task 10), computed from the
//! projections of a hand-built event log.
//!
//! Ways it can fail, each covered below:
//! - `rewrite_delta` is non-zero on a day with no new version, or compares
//!   the wrong two texts (it must be today's last text against the text the
//!   day started with, `1 − similar::TextDiff::ratio` over characters).
//! - `memory_novelty` is not 1.0 for a persona with no earlier memories, or
//!   does not drop to 0 when today's memories repeat earlier ones verbatim
//!   (seed memories, day 0, are part of the baseline).
//! - Today's distilled notes (summaries of old episodes) count as new.
//! - A persona that wrote nothing today counts as novel.
//! - `relational_shift` counts a view that did not change, misses a first
//!   view, counts the persona itself, or divides by the wrong number.

use std::sync::Arc;

use room_core::event::{Actor, By, ByKind, Provenance};
use room_core::id::{MemoryId, PersonaId, RoomId, SeqIdGen, SessionId};
use room_core::kinds::{
    BirthKind, EventKind, MemoryKind, MemoryWritten, Mutation, PersonaBorn, PersonaVersioned,
};
use room_core::time::{FakeClock, Timestamp};
use room_engine::vitality::{self, Vitality};
use room_store::Store;

const ROOM: &str = "room-vitality";

fn store() -> Store {
    let clock = Arc::new(FakeClock::new(
        Timestamp::parse_rfc3339("2026-11-05T00:00:00.000Z").unwrap(),
        1000,
    ));
    Store::open_in_memory(clock, Arc::new(SeqIdGen::new())).unwrap()
}

fn born(s: &mut Store, id: &str) {
    let body = EventKind::PersonaBorn(PersonaBorn {
        persona_id: PersonaId::new(id),
        name: id.to_owned(),
        birth_kind: BirthKind::Seed,
        parents: vec![],
        generation: 0,
        inherited_memory_ids: vec![],
        tools_allowed: vec![],
        model: None, // v2 Task 1
        model_origin: None,
        seeds: vec![], // v2 Task 2
        mix_fallback: None,
        origin: None,   // v2 Task 5
        genotype: None, // v2.2 Task 2
        expressed: None,
        inherited: None, // v2.2 Task 3
        mutation: None,
    });
    let e = s
        .new_event(Actor::system("seed"), body)
        .session(SessionId::new(ROOM));
    s.append(e).unwrap();
}

fn version(s: &mut Store, id: &str, v: u32, day: Option<u32>, text: &str) {
    let body = EventKind::PersonaVersioned(PersonaVersioned {
        persona_id: PersonaId::new(id),
        version: v,
        philosophy: text.to_owned(),
        provenance: Provenance {
            by: By {
                kind: ByKind::System,
                id: "test".into(),
                via: "test".into(),
            },
            reason: "test".into(),
            evidence: vec!["x".into()],
        },
        mutation: if v == 1 {
            Mutation::None
        } else {
            Mutation::SelfRewrite
        },
        prev_version: (v > 1).then(|| v - 1),
        diff: String::new(),
    });
    let mut e = s
        .new_event(Actor::system("test"), body)
        .session(SessionId::new(ROOM));
    if let Some(d) = day {
        e = e.day(d).round(1);
    }
    s.append(e).unwrap();
}

fn memory(s: &mut Store, id: &str, kind: MemoryKind, day: u32, text: &str, about: Option<&str>) {
    let mid = s.ids().next_id("mem");
    let body = EventKind::MemoryWritten(MemoryWritten {
        memory_id: MemoryId::new(mid),
        persona_id: PersonaId::new(id),
        kind,
        text: text.to_owned(),
        importance: 5,
        day,
        links: vec![],
        source_ids: vec![],
        evidence: vec![],
        about_persona_id: about.map(PersonaId::new),
        respect: None, // v1 Task 6
        warmth: None,
    });
    let e = s
        .new_event(Actor::system("test"), body)
        .session(SessionId::new(ROOM))
        .day(day)
        .round(1);
    s.append(e).unwrap();
}

fn ids(names: &[&str]) -> Vec<PersonaId> {
    names.iter().map(|n| PersonaId::new(*n)).collect()
}

fn compute(s: &Store, id: &str, day: u32, living: &[&str]) -> Vitality {
    vitality::compute(
        s,
        &RoomId::new(ROOM),
        &PersonaId::new(id),
        day,
        &ids(living),
    )
    .unwrap()
}

#[test]
fn rewrite_delta_zero_without_rewrite() {
    let mut s = store();
    born(&mut s, "a");
    born(&mut s, "b");
    version(&mut s, "a", 1, None, "I believe in slow, careful work.");
    version(&mut s, "b", 1, None, "I start things.");
    // Day 1: nobody rewrites.
    memory(&mut s, "a", MemoryKind::Episodic, 1, "first", None);
    assert_eq!(compute(&s, "a", 1, &["a", "b"]).rewrite_delta, 0.0);

    // Day 2: two rewrites; the delta compares the day's last text with the
    // text the day started with.
    let start = "I believe in slow, careful work.";
    version(&mut s, "a", 2, Some(2), "I believe in slow work.");
    let end = "I now believe in fast, rough drafts and loud mistakes.";
    version(&mut s, "a", 3, Some(2), end);
    let expected = 1.0 - f64::from(similar::TextDiff::from_chars(start, end).ratio());
    let got = compute(&s, "a", 2, &["a", "b"]).rewrite_delta;
    assert!((got - expected).abs() < 1e-12, "{got} vs {expected}");
    assert!(got > 0.05);
    // Day 3: no new version again.
    assert_eq!(compute(&s, "a", 3, &["a", "b"]).rewrite_delta, 0.0);
}

#[test]
fn novelty_one_without_prior_memories() {
    let mut s = store();
    born(&mut s, "a");
    version(&mut s, "a", 1, None, "text");
    memory(
        &mut s,
        "a",
        MemoryKind::Episodic,
        1,
        "I spoke first today.",
        None,
    );
    memory(&mut s, "a", MemoryKind::Reflection, 1, "Speed helps.", None);
    assert_eq!(compute(&s, "a", 1, &["a"]).memory_novelty, 1.0);
}

#[test]
fn novelty_low_when_repeating_seed_memories() {
    let mut s = store();
    born(&mut s, "a");
    version(&mut s, "a", 1, None, "text");
    let seeds = [
        "I translated a polite phrase too literally once.",
        "Two people stopped arguing when I named the word.",
        "I kept a list of words with no equivalent.",
    ];
    for t in seeds {
        memory(&mut s, "a", MemoryKind::Episodic, 0, t, None);
    }
    // Day 1 repeats them verbatim: nothing new.
    for t in seeds {
        memory(&mut s, "a", MemoryKind::Episodic, 1, t, None);
    }
    assert_eq!(compute(&s, "a", 1, &["a"]).memory_novelty, 0.0);

    // Day 2: two repeats and one memory sharing no word with any earlier
    // one: mean of (0, 0, 1).
    memory(&mut s, "a", MemoryKind::Episodic, 2, seeds[0], None);
    memory(&mut s, "a", MemoryKind::Episodic, 2, seeds[1], None);
    memory(
        &mut s,
        "a",
        MemoryKind::Reflection,
        2,
        "Zebras gallop",
        None,
    );
    // A distilled note written today summarises old episodes: not new.
    memory(
        &mut s,
        "a",
        MemoryKind::Distilled,
        2,
        "Unrelated summary wording",
        None,
    );
    let got = compute(&s, "a", 2, &["a"]).memory_novelty;
    assert!((got - 1.0 / 3.0).abs() < 1e-12, "{got}");
}

#[test]
fn novelty_zero_when_nothing_new_was_written() {
    let mut s = store();
    born(&mut s, "a");
    version(&mut s, "a", 1, None, "text");
    memory(&mut s, "a", MemoryKind::Episodic, 1, "something", None);
    assert_eq!(compute(&s, "a", 2, &["a"]).memory_novelty, 0.0);
}

#[test]
fn relational_shift_counts_changed_views() {
    let mut s = store();
    for p in ["a", "b", "c", "d"] {
        born(&mut s, p);
        version(&mut s, p, 1, None, "text");
    }
    let rel = MemoryKind::Relationship;
    // b: a changed view of a (day 1 → day 2).
    memory(&mut s, "b", rel, 1, "a is careful.", Some("a"));
    memory(&mut s, "b", rel, 2, "a is reckless now.", Some("a"));
    // c: a first view of a, today.
    memory(&mut s, "c", rel, 2, "a surprised me.", Some("a"));
    // d: the same view again.
    memory(&mut s, "d", rel, 1, "a is fine.", Some("a"));
    memory(&mut s, "d", rel, 2, "a is fine.", Some("a"));
    // a's own view of b does not count toward a.
    memory(&mut s, "a", rel, 2, "b is new to me.", Some("b"));
    let got = compute(&s, "a", 2, &["a", "b", "c", "d"]).relational_shift;
    assert!((got - 2.0 / 3.0).abs() < 1e-12, "{got}");
    // On day 3 nobody wrote about a.
    assert_eq!(
        compute(&s, "a", 3, &["a", "b", "c", "d"]).relational_shift,
        0.0
    );
    // Alone in the room: nobody to shift.
    assert_eq!(compute(&s, "a", 2, &["a"]).relational_shift, 0.0);
}

// v2.1 final fix I3: a whisper's memory (written for the recipient by
// `system/whispers`, linked to the `whisper.sent`) is not the recipient's
// own new memory: being whispered to does not shield it from stagnation.
#[test]
fn whisper_memories_are_not_novelty() {
    use room_core::kinds::WhisperSent;
    let mut s = store();
    for p in ["a", "b"] {
        born(&mut s, p);
        version(&mut s, p, 1, None, "text");
    }
    memory(&mut s, "a", MemoryKind::Episodic, 0, "I listened.", None);
    let none = compute(&s, "a", 2, &["a", "b"]).memory_novelty;
    assert_eq!(none, 0.0, "nothing written on day 2");

    // Day 2: b whispers to a; the only new memory of a is that whisper.
    let sent = s
        .new_event(
            Actor::persona("b", 1),
            EventKind::WhisperSent(WhisperSent {
                from: PersonaId::new("b"),
                to: PersonaId::new("a"),
                round: 1,
                text: "Zebras gallop at dawn, quietly.".into(),
            }),
        )
        .session(SessionId::new(ROOM))
        .day(2)
        .round(1);
    let sent = s.append(sent).unwrap();
    let mid = s.ids().next_id("mem");
    let body = EventKind::MemoryWritten(MemoryWritten {
        memory_id: MemoryId::new(mid),
        persona_id: PersonaId::new("a"),
        kind: MemoryKind::Episodic,
        text: "b whispered to me: Zebras gallop at dawn, quietly.".into(),
        importance: 6,
        day: 2,
        links: vec![sent.id.to_string()],
        source_ids: vec![],
        evidence: vec![],
        about_persona_id: None,
        respect: None,
        warmth: None,
    });
    let e = s
        .new_event(Actor::system("whispers"), body)
        .session(SessionId::new(ROOM))
        .day(2)
        .round(1);
    s.append(e).unwrap();
    assert_eq!(
        compute(&s, "a", 2, &["a", "b"]).memory_novelty,
        none,
        "a whisper received is not novelty"
    );
    // A memory of a's own still counts beside it.
    memory(&mut s, "a", MemoryKind::Reflection, 2, "Owls nap", None);
    assert_eq!(compute(&s, "a", 2, &["a", "b"]).memory_novelty, 1.0);
}
