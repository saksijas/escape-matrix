//! Lexical retrieval over the memory stream (design §5.3; v0 Task 7).
//!
//! Ways it can fail, each covered below:
//! - The score is not `0.3·recency + 0.2·importance/10 + 0.5·jaccard`,
//!   recency is not `0.5^((day − last access day, else created day)/3)`,
//!   or the order is not by score.
//! - Recency is read from an updated memory row instead of the latest
//!   `memory_access` row (the row is never updated; access is a row).
//! - A `relationship` memory's importance does not decay by `trust_decay`
//!   per day with no turn by the persona it is about, decays from the
//!   wrong day, or the decay is written back.
//! - Tokens are not lowercase, split on non-alphanumerics, with words
//!   shorter than three letters dropped.
//! - More than `k` memories come back, another persona's memories come
//!   back, or an empty store errors.
//! - Retrieval writes anything (it only reads; the turn records access).

use std::collections::BTreeSet;
use std::sync::Arc;

use room_core::event::Actor;
use room_core::id::{MemoryId, PersonaId, RoomId, SeqIdGen, SessionId, TurnId};
use room_core::json::Finite;
use room_core::kinds::{
    BirthKind, EventKind, MemoryAccessed, MemoryKind, MemoryWritten, PersonaBorn, TurnSpoken,
};
use room_core::time::{FakeClock, Timestamp};
use room_engine::retrieval::{K, retrieve, tokens};
use room_store::Store;

const ROOM: &str = "room-retrieval";

fn store() -> Store {
    let mut store = Store::open_in_memory(
        Arc::new(FakeClock::new(
            Timestamp::parse_rfc3339("2026-11-05T19:00:00Z").unwrap(),
            1000,
        )),
        Arc::new(SeqIdGen::new()),
    )
    .unwrap();
    for id in ["a", "b", "c"] {
        let born = EventKind::PersonaBorn(PersonaBorn {
            persona_id: PersonaId::new(id),
            name: id.to_uppercase(),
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
        let e = store
            .new_event(Actor::system("seed"), born)
            .session(SessionId::new(ROOM));
        store.append(e).unwrap();
    }
    store
}

#[allow(clippy::too_many_arguments)]
fn remember(
    store: &mut Store,
    id: &str,
    persona: &str,
    kind: MemoryKind,
    text: &str,
    importance: u8,
    day: u32,
    about: Option<&str>,
) {
    let body = EventKind::MemoryWritten(MemoryWritten {
        memory_id: MemoryId::new(id),
        persona_id: PersonaId::new(persona),
        kind,
        text: text.into(),
        importance,
        day,
        links: vec![],
        source_ids: vec![],
        evidence: vec![],
        about_persona_id: about.map(PersonaId::new),
        respect: None, // v1 Task 6
        warmth: None,
    });
    let e = store
        .new_event(Actor::persona(persona, 1), body)
        .session(SessionId::new(ROOM))
        .day(day);
    store.append(e).unwrap();
}

fn access(store: &mut Store, id: &str, persona: &str, day: u32) {
    let body = EventKind::MemoryAccessed(MemoryAccessed {
        memory_id: MemoryId::new(id),
        persona_id: PersonaId::new(persona),
        score: Finite::new(0.5).unwrap(),
    });
    let e = store
        .new_event(Actor::system("engine"), body)
        .session(SessionId::new(ROOM))
        .day(day)
        .round(1);
    store.append(e).unwrap();
}

fn speak(store: &mut Store, persona: &str, day: u32, turn: &str) {
    let body = EventKind::TurnSpoken(TurnSpoken {
        persona_id: PersonaId::new(persona),
        version: 1,
        slot: 0,
        text: "hello".into(),
        tool_call_ids: vec![],
        injected_memory_ids: vec![],
    });
    let e = store
        .new_event(Actor::persona(persona, 1), body)
        .session(SessionId::new(ROOM))
        .turn(TurnId::new(turn))
        .day(day)
        .round(1);
    store.append(e).unwrap();
}

fn set(words: &[&str]) -> BTreeSet<String> {
    words.iter().map(|w| (*w).to_owned()).collect()
}

#[test]
fn tokens_are_lowercase_alphanumeric_three_plus() {
    assert_eq!(
        tokens("Speed, in THE garden! b2b x-ray 42nd"),
        set(&["speed", "the", "garden", "b2b", "ray", "42nd"])
    );
    assert!(tokens("").is_empty());
    assert!(tokens("a an of to").is_empty());
}

#[test]
fn score_formula_matches_design() {
    let mut s = store();
    remember(
        &mut s,
        "mem_1",
        "a",
        MemoryKind::Episodic,
        "The garden grows slowly",
        6,
        1,
        None,
    );
    remember(
        &mut s,
        "mem_2",
        "a",
        MemoryKind::Reflection,
        "Speed beats polish in the garden",
        9,
        2,
        None,
    );
    remember(
        &mut s,
        "mem_3",
        "a",
        MemoryKind::Relationship,
        "B keeps arguing about speed",
        8,
        1,
        Some("b"),
    );
    // Another persona's memory never comes back.
    remember(
        &mut s,
        "mem_4",
        "c",
        MemoryKind::Episodic,
        "speed the garden",
        10,
        4,
        None,
    );
    access(&mut s, "mem_2", "a", 2);
    access(&mut s, "mem_2", "a", 3);
    speak(&mut s, "b", 2, "turn_b");
    let before = s.last_seq().unwrap();

    // Query tokens: {speed, the, garden} ("in" is too short).
    let got = retrieve(
        &s,
        &RoomId::new(ROOM),
        &PersonaId::new("a"),
        "Speed in the garden",
        4,
        0.1,
        K,
    )
    .unwrap();
    assert_eq!(s.last_seq().unwrap(), before, "retrieval writes nothing");

    let ids: Vec<&str> = got.iter().map(|m| m.memory.memory_id.as_str()).collect();
    assert_eq!(ids, ["mem_2", "mem_1", "mem_3"]);

    // mem_2: last access day 3 → recency 0.5^(1/3); jaccard 3/5.
    let s2 = 0.3 * 0.5f64.powf(1.0 / 3.0) + 0.2 * 9.0 / 10.0 + 0.5 * (3.0 / 5.0);
    // mem_1: never accessed, created day 1 → recency 0.5^(3/3); jaccard 2/5.
    let s1 = 0.3 * 0.5 + 0.2 * 6.0 / 10.0 + 0.5 * (2.0 / 5.0);
    // mem_3: relationship about b, who last spoke on day 2 → importance
    // 8·0.9^(4−2); recency 0.5 (created day 1); jaccard {speed}/6 tokens.
    let s3 = 0.3 * 0.5 + 0.2 * (8.0 * 0.9f64.powi(2)) / 10.0 + 0.5 * (1.0 / 6.0);
    for (m, want) in got.iter().zip([s2, s1, s3]) {
        assert!(
            (m.score - want).abs() < 1e-9,
            "{}: {} vs {want}",
            m.memory.memory_id,
            m.score
        );
    }
    assert_eq!(got[2].memory.importance, 8, "the row keeps its importance");
}

#[test]
fn relationship_importance_decays() {
    let mut s = store();
    remember(
        &mut s,
        "mem_r",
        "a",
        MemoryKind::Relationship,
        "B is kind",
        10,
        1,
        Some("b"),
    );
    let a = PersonaId::new("a");
    // Same day: no decay. Empty query: jaccard 0.
    let day1 = retrieve(&s, &RoomId::new(ROOM), &a, "", 1, 0.1, K).unwrap();
    assert!((day1[0].score - (0.3 * 1.0 + 0.2 * 1.0)).abs() < 1e-9);

    // Four days with no turn by b: importance 10·0.9^4.
    let day5 = retrieve(&s, &RoomId::new(ROOM), &a, "", 5, 0.1, K).unwrap();
    let recency = 0.5f64.powf(4.0 / 3.0);
    let want = 0.3 * recency + 0.2 * (10.0 * 0.9f64.powi(4)) / 10.0;
    assert!((day5[0].score - want).abs() < 1e-9, "{}", day5[0].score);

    // trust_decay 0 → no decay.
    let flat = retrieve(&s, &RoomId::new(ROOM), &a, "", 5, 0.0, K).unwrap();
    assert!((flat[0].score - (0.3 * recency + 0.2)).abs() < 1e-9);

    // b speaks on day 5 → no decay on day 5; a turn by someone else does
    // not count.
    speak(&mut s, "c", 5, "turn_c");
    let still = retrieve(&s, &RoomId::new(ROOM), &a, "", 5, 0.1, K).unwrap();
    assert!((still[0].score - want).abs() < 1e-9);
    speak(&mut s, "b", 5, "turn_b");
    let fresh = retrieve(&s, &RoomId::new(ROOM), &a, "", 5, 0.1, K).unwrap();
    assert!((fresh[0].score - (0.3 * recency + 0.2)).abs() < 1e-9);

    // Episodic memories never decay by trust.
    remember(&mut s, "mem_e", "a", MemoryKind::Episodic, "x", 10, 1, None);
    let got = retrieve(&s, &RoomId::new(ROOM), &a, "", 5, 0.9, K).unwrap();
    let e = got
        .iter()
        .find(|m| m.memory.memory_id.as_str() == "mem_e")
        .unwrap();
    assert!((e.score - (0.3 * recency + 0.2)).abs() < 1e-9);
}

#[test]
fn top_k_and_empty_store() {
    let mut s = store();
    let a = PersonaId::new("a");
    assert!(
        retrieve(&s, &RoomId::new(ROOM), &a, "anything", 1, 0.1, K)
            .unwrap()
            .is_empty()
    );
    for i in 0..12u8 {
        remember(
            &mut s,
            &format!("mem_{i:02}"),
            "a",
            MemoryKind::Episodic,
            "same words",
            i % 10 + 1,
            1,
            None,
        );
    }
    let got = retrieve(&s, &RoomId::new(ROOM), &a, "same words", 1, 0.1, K).unwrap();
    assert_eq!(K, 8);
    assert_eq!(got.len(), 8);
    assert!(got.windows(2).all(|w| w[0].score >= w[1].score));
    // Ties break by memory id, so the order is deterministic.
    let tens: Vec<&str> = got
        .iter()
        .filter(|m| m.memory.importance == 10)
        .map(|m| m.memory.memory_id.as_str())
        .collect();
    assert_eq!(tens, ["mem_09"]);
    assert_eq!(got[0].memory.memory_id.as_str(), "mem_09");
}

// v1 Task 5 (design v1 §5.3, D28): meaning-based relevance.
//
// Ways it can fail, each covered below:
// - Cosine is not used when both the query and the memory have a vector
//   of the same model, or is not mapped into 0..1 (negative similarity
//   must not lower a score below an unrelated memory's 0).
// - A memory without a vector (an upgraded v0 memory, or one whose embed
//   failed or was clamped), a vector of another model, or a missing query
//   vector does not fall back to exactly v0's word-overlap Jaccard.
// - Vectors change which memories come back for a reason other than
//   meaning: a paraphrase with no words in common must outrank a memory
//   that shares a word but means something else.
// - Reading vectors writes anything.

use room_core::json::{Embedding, Vector};
use room_core::kinds::MemoryEmbedded;
use room_engine::retrieval::{Query, W_OVERLAP, jaccard, relevance, score_memories};

const MODEL: &str = "mock-embed";

fn embed(store: &mut Store, id: &str, model: &str, v: &[f32]) {
    let body = EventKind::MemoryEmbedded(MemoryEmbedded {
        memory_id: MemoryId::new(id),
        model: model.into(),
        vector: Vector::new(v.to_vec()).unwrap(),
    });
    let e = store
        .new_event(Actor::system("memory"), body)
        .session(SessionId::new(ROOM))
        .day(1)
        .round(1);
    store.append(e).unwrap();
}

fn vec_of(v: &[f32]) -> Embedding {
    Embedding::new(MODEL, v.to_vec()).unwrap()
}

fn cos(a: &[f32], b: &[f32]) -> f64 {
    let dot: f64 = a
        .iter()
        .zip(b)
        .map(|(x, y)| f64::from(*x) * f64::from(*y))
        .sum();
    let na: f64 = a.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>().sqrt();
    let nb: f64 = b.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>().sqrt();
    dot / (na * nb)
}

#[test]
fn cosine_used_when_vectors_exist() {
    let q = [1.0f32, 0.0, 0.0, 0.0];
    let near = [0.8f32, 0.6, 0.0, 0.0];
    let against = [-1.0f32, 0.0, 0.0, 0.0];
    // relevance: cosine of the two vectors, whatever the words say.
    let r = relevance(
        Some(&vec_of(&q)),
        Some(&vec_of(&near)),
        "no shared words",
        "entirely different",
    );
    assert!((r - cos(&q, &near)).abs() < 1e-12, "{r}");
    assert!((r - 0.8).abs() < 1e-6);
    // Mapped into 0..1: an opposite vector is as relevant as nothing.
    let r = relevance(Some(&vec_of(&q)), Some(&vec_of(&against)), "same", "same");
    assert_eq!(r, 0.0);
    let r = relevance(Some(&vec_of(&q)), Some(&vec_of(&q)), "a", "b");
    assert!((r - 1.0).abs() < 1e-12);

    // In retrieval: an embedded memory scores with cosine.
    let mut s = store();
    remember(
        &mut s,
        "mem_1",
        "a",
        MemoryKind::Episodic,
        "The garden grows slowly",
        6,
        1,
        None,
    );
    embed(&mut s, "mem_1", MODEL, &near);
    let before = s.last_seq().unwrap();
    let got = score_memories(
        &s,
        &RoomId::new(ROOM),
        &PersonaId::new("a"),
        &Query {
            text: "nothing alike",
            vector: Some(&vec_of(&q)),
        },
        1,
        0.1,
    )
    .unwrap();
    assert_eq!(s.last_seq().unwrap(), before, "retrieval writes nothing");
    let want = 0.3 * 1.0 + 0.2 * 6.0 / 10.0 + W_OVERLAP * cos(&q, &near);
    assert!(
        (got[0].score - want).abs() < 1e-9,
        "{} vs {want}",
        got[0].score
    );
}

#[test]
fn jaccard_fallback_without_vectors() {
    let q = vec_of(&[1.0, 0.0, 0.0, 0.0]);
    let m = vec_of(&[0.0, 1.0, 0.0, 0.0]);
    let other_model = Embedding::new("other-embed", vec![1.0, 0.0, 0.0, 0.0]).unwrap();
    let short = vec_of(&[1.0, 0.0]);
    let (qt, mt) = ("speed in the garden", "the garden grows");
    let lexical = jaccard(&tokens(qt), &tokens(mt));
    assert!((lexical - 2.0 / 4.0).abs() < 1e-12);
    assert_eq!(
        relevance(None, Some(&m), qt, mt),
        lexical,
        "no query vector"
    );
    assert_eq!(
        relevance(Some(&q), None, qt, mt),
        lexical,
        "no memory vector"
    );
    assert_eq!(relevance(None, None, qt, mt), lexical);
    assert_eq!(
        relevance(Some(&q), Some(&other_model), qt, mt),
        lexical,
        "a vector of another model is not comparable"
    );
    assert_eq!(
        relevance(Some(&q), Some(&short), qt, mt),
        lexical,
        "a vector of other dimensions is not comparable"
    );

    // Upgraded v0 memories (no `memory.embedded`): with a query vector,
    // scores are exactly v0's; one embedded memory beside them uses cosine.
    let mut s = store();
    remember(
        &mut s,
        "mem_1",
        "a",
        MemoryKind::Episodic,
        "The garden grows slowly",
        6,
        1,
        None,
    );
    remember(
        &mut s,
        "mem_2",
        "a",
        MemoryKind::Reflection,
        "Speed beats polish in the garden",
        9,
        2,
        None,
    );
    remember(
        &mut s,
        "mem_3",
        "a",
        MemoryKind::Episodic,
        "speed garden",
        5,
        2,
        None,
    );
    embed(&mut s, "mem_3", MODEL, &[0.0, 1.0, 0.0, 0.0]);
    embed(&mut s, "mem_1", "other-embed", &[1.0, 0.0, 0.0, 0.0]);
    let room = RoomId::new(ROOM);
    let a = PersonaId::new("a");
    let v0 = retrieve(&s, &room, &a, "Speed in the garden", 4, 0.1, K).unwrap();
    let got = score_memories(
        &s,
        &room,
        &a,
        &Query {
            text: "Speed in the garden",
            vector: Some(&q),
        },
        4,
        0.1,
    )
    .unwrap();
    for id in ["mem_1", "mem_2"] {
        let old = v0
            .iter()
            .find(|m| m.memory.memory_id.as_str() == id)
            .unwrap();
        let new = got
            .iter()
            .find(|m| m.memory.memory_id.as_str() == id)
            .unwrap();
        assert_eq!(old.score, new.score, "{id} keeps its v0 score");
    }
    // mem_3: orthogonal vector → relevance 0, although its words overlap.
    let m3 = got
        .iter()
        .find(|m| m.memory.memory_id.as_str() == "mem_3")
        .unwrap();
    let recency = 0.5f64.powf(2.0 / 3.0);
    assert!(
        (m3.score - (0.3 * recency + 0.2 * 0.5)).abs() < 1e-9,
        "{}",
        m3.score
    );
    // Without a query vector everything is v0.
    let none = score_memories(
        &s,
        &room,
        &a,
        &Query {
            text: "Speed in the garden",
            vector: None,
        },
        4,
        0.1,
    )
    .unwrap();
    assert_eq!(none, v0);
}

#[test]
fn paraphrase_ranks_above_unrelated() {
    let mut s = store();
    // The paraphrase shares no word with the query; the unrelated memory
    // shares one ("ships") but means something else.
    remember(
        &mut s,
        "mem_p",
        "a",
        MemoryKind::Episodic,
        "The tide drags vessels out to open water",
        5,
        1,
        None,
    );
    remember(
        &mut s,
        "mem_u",
        "a",
        MemoryKind::Episodic,
        "Accounting ships invoices every Friday",
        5,
        1,
        None,
    );
    let query = "ocean currents carry ships away";
    let room = RoomId::new(ROOM);
    let a = PersonaId::new("a");
    // Word overlap alone ranks the wrong one first.
    let lexical = retrieve(&s, &room, &a, query, 1, 0.1, K).unwrap();
    assert_eq!(lexical[0].memory.memory_id.as_str(), "mem_u");

    embed(&mut s, "mem_p", MODEL, &[0.9, 0.3, 0.1, 0.0]);
    embed(&mut s, "mem_u", MODEL, &[0.1, 0.0, 0.2, 0.95]);
    let q = vec_of(&[1.0, 0.2, 0.0, 0.0]);
    let got = score_memories(
        &s,
        &room,
        &a,
        &Query {
            text: query,
            vector: Some(&q),
        },
        1,
        0.1,
    )
    .unwrap();
    let ids: Vec<&str> = got.iter().map(|m| m.memory.memory_id.as_str()).collect();
    assert_eq!(ids, ["mem_p", "mem_u"]);
    assert!(got[0].score > got[1].score + 0.2);
}
