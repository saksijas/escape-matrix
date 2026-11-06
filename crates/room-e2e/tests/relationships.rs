//! v1 Task 6 (design v1 §5.7, D32): relationship respect and warmth.
//!
//! Ways it can fail, each covered below:
//! - The numbers a persona writes in reflection are dropped on the way to
//!   the event, the `memories` row or the replay, or come back changed.
//! - The turn prompt's "others in the room" blurb shows the text but not
//!   the numbers, or shows numbers nobody wrote ("respect" with no value).
//! - The blurb shows the other persona's view instead of the speaker's
//!   own (views are asymmetric: A→B is A's memory, B→A is B's).
//! - `relational_shift` counts only a text change, so a persona whose
//!   warmth changed while its words stayed reads as relationally stagnant;
//!   or it counts an unchanged view (same text, no numbers).
//! - A child inherits a parent's relationship memory (and with it the
//!   parent's grudge) instead of only the two "I am the child of" stubs.
//! - A number outside −1..1, a number that is not a number, or numbers on a
//!   memory that is not a relationship are written instead of being
//!   refused like any other malformed reflection (one retry, then
//!   `reflection.failed`); the inclusive bounds −1 and 1 are refused.
//! - Live projections differ from their replay.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{BirthKind, EventKind, MemoryKind, MemoryWritten, ToolOutcome};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_llm::MockTransport;

const ROOM: &str = "room-relationships";
const INNO_VIEW: &str = "The moderator weighs every word before the room may move.";
const MODR_VIEW: &str = "Innovator moves before the room has thought.";
const VD_VIEW: &str = "Innovator speaks first, every time.";

fn start(h: &Harness, room: &str, cfg: &OuterConfig, mock: Arc<MockTransport>) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, mock, kill.clone(), None);
    Engine::start(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(room),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

fn cfg() -> OuterConfig {
    room_e2e::mock_config("[world]\npopulation = 3\nrounds_per_day = 1\n")
}

fn events(h: &Harness, room: &str) -> Vec<Event> {
    h.store.session_events(&SessionId::new(room)).unwrap()
}

fn written(ev: &[Event]) -> Vec<MemoryWritten> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::MemoryWritten(m) => Some(m.clone()),
            _ => None,
        })
        .collect()
}

fn nums(m: &MemoryWritten) -> (Option<f64>, Option<f64>) {
    (m.respect.map(|r| r.get()), m.warmth.map(|w| w.get()))
}

/// The user message of `persona`'s turn prompt on `day`.
fn turn_prompt(ev: &[Event], persona: &str, day: u32) -> String {
    ev.iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r)
                if e.day == Some(day) && e.actor.id == persona && e.turn_id.is_some() =>
            {
                r.body["messages"][1]["content"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no day-{day} turn prompt for {persona}"))
}

/// Two days: day 1 everyone writes a view; day 2 the innovator keeps its
/// words about the moderator but changes its warmth, and video-desk
/// repeats its view (no numbers) word for word.
async fn two_days(h: &Harness) -> Vec<Event> {
    let cfg = cfg();
    let mut engine = start(h, ROOM, &cfg, Arc::new(h.mock("relationships")));
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    events(h, ROOM)
}

#[tokio::test]
async fn respect_and_warmth_round_trip_and_reach_the_prompt() {
    let h = Harness::new("relationships");
    let ev = two_days(&h).await;
    let room = RoomId::new(ROOM);

    // The event carries what the persona wrote.
    let w = written(&ev);
    let inno: Vec<&MemoryWritten> = w
        .iter()
        .filter(|m| m.persona_id.as_str() == "innovator" && m.kind == MemoryKind::Relationship)
        .collect();
    assert_eq!(inno.len(), 2);
    assert_eq!(inno[0].text, INNO_VIEW);
    assert_eq!(nums(inno[0]), (Some(0.8), Some(-0.5)));
    assert_eq!(nums(inno[1]), (Some(0.8), Some(0.2)));
    // A view without numbers stays without them, and its JSON has no key.
    let vd: Vec<&MemoryWritten> = w
        .iter()
        .filter(|m| m.persona_id.as_str() == "video-desk" && m.kind == MemoryKind::Relationship)
        .collect();
    assert_eq!(nums(vd[0]), (None, None));
    let line = |m: &MemoryWritten| {
        let e = ev
            .iter()
            .find(|e| matches!(&e.body, EventKind::MemoryWritten(x) if x.memory_id == m.memory_id))
            .unwrap();
        serde_json::to_string(e).unwrap()
    };
    assert!(line(inno[0]).contains(r#""respect":0.8,"warmth":-0.5"#));
    let plain = line(vd[0]);
    assert!(
        !plain.contains("respect") && !plain.contains("warmth"),
        "{plain}"
    );

    // The memories row carries them too.
    let rows = h
        .store
        .relationships_about(
            &room,
            &PersonaId::new("innovator"),
            &PersonaId::new("moderator"),
        )
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].respect, rows[0].warmth), (Some(0.8), Some(0.2)));
    assert_eq!((rows[1].respect, rows[1].warmth), (Some(0.8), Some(-0.5)));

    // Day 2's blurb shows the latest text and both numbers (day 1's view);
    // a view without numbers shows none.
    let p = turn_prompt(&ev, "innovator", 2);
    assert!(
        p.contains(&format!(
            "- moderator: Moderator. You remember: {INNO_VIEW} (respect 0.80, warmth -0.50)"
        )),
        "{p}"
    );
    // Retrieval shows them too, on the retrieved relationship memory.
    assert!(
        p.contains(&format!(
            "(relationship, day 1) {INNO_VIEW} (respect 0.80, warmth -0.50)"
        )),
        "{p}"
    );
    let p = turn_prompt(&ev, "video-desk", 2);
    let blurb = p
        .lines()
        .find(|l| l.starts_with("- innovator: "))
        .unwrap_or_else(|| panic!("{p}"));
    assert!(blurb.ends_with(VD_VIEW), "{blurb}");

    h.assert_artifact(&room);
    h.assert_replay_equal();
}

#[tokio::test]
async fn views_are_asymmetric() {
    let h = Harness::new("relationships_asymmetric");
    let ev = two_days(&h).await;
    let inno = turn_prompt(&ev, "innovator", 2);
    let modr = turn_prompt(&ev, "moderator", 2);
    let blurb = |p: &str, about: &str| {
        p.lines()
            .find(|l| l.starts_with(&format!("- {about}: ")))
            .unwrap_or_else(|| panic!("{p}"))
            .to_owned()
    };
    // A→B is A's own memory; B→A is B's.
    let a_b = blurb(&inno, "moderator");
    let b_a = blurb(&modr, "innovator");
    assert!(a_b.contains(INNO_VIEW) && a_b.contains("(respect 0.80, warmth -0.50)"));
    assert!(b_a.contains(MODR_VIEW) && b_a.contains("(respect -0.30, warmth 0.90)"));
    assert!(!a_b.contains(MODR_VIEW) && !a_b.contains("-0.30"));
    assert!(!b_a.contains(INNO_VIEW) && !b_a.contains("-0.50"));
    // Video-desk's view of the innovator is its own (text, no numbers),
    // not the moderator's.
    let c_a = blurb(&turn_prompt(&ev, "video-desk", 2), "innovator");
    assert!(c_a.contains(VD_VIEW) && !c_a.contains("respect"), "{c_a}");
    h.assert_replay_equal();
}

#[tokio::test]
async fn number_change_counts_as_relational_shift() {
    let h = Harness::new("relationships_shift");
    two_days(&h).await;
    let room = RoomId::new(ROOM);
    let shift = |p: &str, day| {
        h.store
            .vitality_on(&room, &PersonaId::new(p), day)
            .unwrap()
            .unwrap()
            .relational_shift
    };
    // `relational_shift` of X counts the others whose view of X changed.
    // Day 2: the innovator's words about the moderator are the same, its
    // warmth went from -0.5 to 0.2: one of the moderator's two others
    // shifted (video-desk holds no view of it).
    assert_eq!(shift("moderator", 2), 0.5);
    // The innovator: video-desk repeated its view word for word, with no
    // numbers, and the moderator wrote none today.
    assert_eq!(shift("innovator", 2), 0.0);
    h.assert_replay_equal();
}

const BIRTH_ROOM: &str = "room-relationships-birth";

#[tokio::test]
async fn child_inherits_no_grudge() {
    let h = Harness::new("relationships_birth");
    let cfg = room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 1\n\
         [persona]\nstagnation_days = 2\nmutation_rate = 0.0\nmemory_retention_days = 1\n\
         [social]\nseed_memories = \"rich\"\n",
    );
    let mut engine = start(
        &h,
        BIRTH_ROOM,
        &cfg,
        Arc::new(h.mock("relationships_birth")),
    );
    assert_eq!(engine.run(Some(3)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h, BIRTH_ROOM);
    let child = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::PersonaBorn(b) if b.birth_kind == BirthKind::Child => Some(b.clone()),
            _ => None,
        })
        .expect("a child is born on day 2");
    let mut parents: Vec<&str> = child.parents.iter().map(PersonaId::as_str).collect();
    parents.sort_unstable();
    assert_eq!(parents, ["innovator", "video-desk"]);

    // Both parents hold a grudge against the moderator, with numbers.
    let w = written(&ev);
    for p in &parents {
        assert!(w.iter().any(|m| m.persona_id.as_str() == *p
            && m.kind == MemoryKind::Relationship
            && m.about_persona_id.as_ref().map(PersonaId::as_str) == Some("moderator")
            && m.respect.is_some()
            && m.warmth.is_some_and(|x| x.get() < 0.0)));
    }

    // The child's relationship memories written at birth are exactly the
    // two stubs, one per parent, with no numbers.
    let born_day = 2;
    let stubs: Vec<&MemoryWritten> = w
        .iter()
        .filter(|m| m.persona_id == child.persona_id && m.kind == MemoryKind::Relationship)
        .filter(|m| m.day == born_day)
        .collect();
    assert_eq!(stubs.len(), 2);
    let mut about: Vec<&str> = stubs
        .iter()
        .map(|m| m.about_persona_id.as_ref().unwrap().as_str())
        .collect();
    about.sort_unstable();
    assert_eq!(about, ["innovator", "video-desk"]);
    for s in &stubs {
        assert!(s.text.starts_with("I am the child of "), "{}", s.text);
        assert_eq!(nums(s), (None, None));
    }
    // Nothing the child was born with is about the moderator, carries a
    // number or copies a parent's relationship text (its own day-3
    // reflection comes from the shared fixture, so it is left out).
    let parent_views: Vec<&str> = w
        .iter()
        .filter(|m| parents.contains(&m.persona_id.as_str()) && m.kind == MemoryKind::Relationship)
        .map(|m| m.text.as_str())
        .collect();
    let at_birth: Vec<&MemoryWritten> = w
        .iter()
        .filter(|m| m.persona_id == child.persona_id && m.day == born_day)
        .collect();
    assert!(!at_birth.is_empty());
    for m in at_birth {
        assert_eq!(nums(m), (None, None));
        assert_ne!(
            m.about_persona_id.as_ref().map(PersonaId::as_str),
            Some("moderator")
        );
        assert!(!parent_views.contains(&m.text.as_str()), "{}", m.text);
    }
    // The child's first prompt: nothing between it and the moderator yet.
    let p = turn_prompt(&ev, child.persona_id.as_str(), 3);
    assert!(
        p.contains("- moderator: Moderator; nothing between you yet."),
        "{p}"
    );
    assert!(!p.contains("respect"), "{p}");
    h.assert_replay_equal();
}

#[tokio::test]
async fn out_of_range_numbers_rejected() {
    let h = Harness::new("relationships_out_of_range");
    let cfg = cfg();
    let mut engine = start(&h, ROOM, &cfg, Arc::new(h.mock("relationships")));
    // Fixture day 3: the innovator writes respect 1.5, then warmth -1.01;
    // the moderator puts warmth on an episodic memory, then writes the
    // bounds -1 and 1; video-desk writes respect "high", then no numbers.
    engine.day = 3;
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h, ROOM);

    let failed: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ReflectionFailed(f) => Some(f.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].persona_id.as_str(), "innovator");
    assert!(failed[0].reason.contains("warmth"), "{}", failed[0].reason);
    let w = written(&ev);
    assert!(!w.iter().any(|m| m.persona_id.as_str() == "innovator"));

    // Each first attempt was malformed and said why; the retry was told.
    let reasons: Vec<(String, ToolOutcome, String)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == "reflect" => {
                let who = ev
                    .iter()
                    .find(|c| Some(&c.id) == e.caused_by.as_ref())
                    .map(|c| c.actor.id.clone())
                    .unwrap();
                Some((who, r.outcome, r.result["message"].to_string()))
            }
            _ => None,
        })
        .collect();
    let of = |p: &str| -> Vec<(ToolOutcome, String)> {
        reasons
            .iter()
            .filter(|(w, _, _)| w == p)
            .map(|(_, o, m)| (*o, m.clone()))
            .collect()
    };
    let inno = of("innovator");
    assert_eq!(inno.len(), 2);
    assert_eq!(inno[0].0, ToolOutcome::Malformed);
    assert!(
        inno[0].1.contains("respect") && inno[0].1.contains("-1 to 1"),
        "{}",
        inno[0].1
    );
    assert_eq!(inno[1].0, ToolOutcome::Malformed);
    let modr = of("moderator");
    assert_eq!(
        modr.iter().map(|(o, _)| *o).collect::<Vec<_>>(),
        [ToolOutcome::Malformed, ToolOutcome::Ok]
    );
    assert!(modr[0].1.contains("relationship"), "{}", modr[0].1);
    let vd = of("video-desk");
    assert_eq!(
        vd.iter().map(|(o, _)| *o).collect::<Vec<_>>(),
        [ToolOutcome::Malformed, ToolOutcome::Ok]
    );
    assert!(vd[0].1.contains("respect"), "{}", vd[0].1);

    // The inclusive bounds are kept as written.
    let bounds: Vec<_> = w
        .iter()
        .filter(|m| m.persona_id.as_str() == "moderator" && m.kind == MemoryKind::Relationship)
        .map(nums)
        .collect();
    assert_eq!(bounds, [(Some(-1.0), Some(1.0))]);
    // Nothing that is not a relationship carries a number.
    assert!(
        w.iter()
            .filter(|m| m.kind != MemoryKind::Relationship)
            .all(|m| nums(m) == (None, None))
    );
    h.assert_replay_equal();
}
