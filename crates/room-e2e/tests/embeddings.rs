//! v1 Task 5 (design v1 §5.3, D28; §5.2; §9 D33): meaning-based retrieval.
//! Memories and commons notes get embeddings in one batched call per room
//! at the end of the day; every turn embeds its query once; relevance is
//! cosine when both vectors exist and v0's word overlap otherwise.
//!
//! Ways it can fail, each covered below:
//! - An embed call skips the budget gate (no `budget.reserved` before it,
//!   no `budget.settled` after), is unpriced, or is not recorded with its
//!   full request (every input text) and response (every vector).
//! - The end-of-day batch is more than one call, misses a memory or note
//!   written that day, or embeds anything twice.
//! - R15/D33: an upgraded room's unembedded memories are embedded in one
//!   big backfill call, or never; more than [`BACKFILL_PER_DAY`] older
//!   items join one day's batch.
//! - `memory.embedded` / `commons.embedded` vectors differ (by one ulp)
//!   from what the provider sent, or the projection does not replay byte
//!   for byte.
//! - A turn makes more than one query embed call, makes one when nothing
//!   it could rank has a vector, or makes it after its chat call.
//! - Ranking ignores the vectors: a paraphrase with no shared word must
//!   outrank a memory that shares a word but means something else.
//! - R13: an older commons note of the room is not recalled, is recalled
//!   outside an untrusted block or without its author, is recorded as a
//!   memory access, or becomes anyone's memory.
//! - A clamped embed call pauses or parks the room, or blocks the day; its
//!   memories must stay on word overlap and be embedded later.
//! - No embeddings configured: any embed call or vector event (v0).

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, Event};
use room_core::id::{MemoryId, PersonaId, RoomId, SessionId};
use room_core::kinds::{EventKind, MemoryKind, MemoryWritten, ModelPurpose};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::memory::BACKFILL_PER_DAY;
use room_engine::personas::{MODERATOR_ID, load_seeds};
use room_engine::prompt::{UNTRUSTED_END, UNTRUSTED_START};
use room_llm::{MockTransport, Router};
use serde_json::Value;

const ROOM: &str = "room-embeddings";
/// The mock embedding model's price (USD per million input tokens).
const EMBED_PRICE: f64 = 0.02;
/// Old memories an "upgraded" room starts with (more than one day's cap).
const OLD: usize = 70;

fn cfg() -> OuterConfig {
    room_e2e::mock_config(
        "[world]\npopulation = 2\nrounds_per_day = 6\n[persona]\nmutation_rate = 0.0\n",
    )
}

fn start(h: &Harness, cfg: &OuterConfig, router: Router) -> Engine {
    let kill = h.kill_switch();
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

fn embedded_router(h: &Harness, cfg: &OuterConfig, mock: Arc<MockTransport>, price: f64) -> Router {
    room_e2e::mock_router_embedded(cfg, mock, h.kill_switch(), price)
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

/// The non-moderator persona seated in the room.
fn member(engine: &Engine) -> PersonaId {
    engine
        .store
        .lock()
        .living_personas(&engine.room_id)
        .unwrap()
        .into_iter()
        .map(|p| p.persona_id)
        .find(|p| p.as_str() != MODERATOR_ID)
        .unwrap()
}

/// `OLD` memories as an upgraded v0 room has them: written, never
/// embedded. Reflections, so distillation leaves them alone.
fn seed_old_memories(engine: &mut Engine) -> Vec<(MemoryId, String)> {
    let who = member(engine);
    let mut out = vec![];
    for i in 0..OLD {
        let id = MemoryId::new(format!("mem_old_{i:03}"));
        let text = format!("Old thought number {i} about the room.");
        let body = EventKind::MemoryWritten(MemoryWritten {
            memory_id: id.clone(),
            persona_id: who.clone(),
            kind: MemoryKind::Reflection,
            text: text.clone(),
            importance: 4,
            day: 0,
            links: vec![],
            source_ids: vec![],
            evidence: vec![],
            about_persona_id: None,
            respect: None, // v1 Task 6
            warmth: None,
        });
        let e = engine.event_now(Actor::persona(who.as_str(), 1), body);
        engine.append(e).unwrap();
        out.push((id, text));
    }
    out
}

/// Every embedding `model.request` with its input texts.
fn embed_requests(ev: &[Event]) -> Vec<(&Event, Vec<String>)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) if r.purpose == ModelPurpose::Embedding => Some((
                e,
                r.body["input"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|t| t.as_str().unwrap().to_owned())
                    .collect(),
            )),
            _ => None,
        })
        .collect()
}

fn vectors_of(raw: &str) -> Vec<Vec<f32>> {
    let v: Value = serde_json::from_str(raw).unwrap();
    v["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            d["embedding"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_f64().unwrap() as f32)
                .collect()
        })
        .collect()
}

/// `(id, vector)` of every `memory.embedded` and `commons.embedded`, in
/// log order, with the event's `caused_by`.
fn vector_events(ev: &[Event]) -> Vec<(String, Vec<f32>, Option<String>, u64)> {
    ev.iter()
        .filter_map(|e| {
            let cause = e.caused_by.as_ref().map(|c| c.as_str().to_owned());
            match &e.body {
                EventKind::MemoryEmbedded(m) => Some((
                    m.memory_id.as_str().to_owned(),
                    m.vector.as_slice().to_vec(),
                    cause,
                    e.seq,
                )),
                EventKind::CommonsEmbedded(n) => Some((
                    n.note_id.clone(),
                    n.vector.as_slice().to_vec(),
                    cause,
                    e.seq,
                )),
                _ => None,
            }
        })
        .collect()
}

fn texts_written_on(ev: &[Event], day: u32) -> Vec<String> {
    let mut out: Vec<String> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::MemoryWritten(m) if m.day == day && e.day == Some(day) => {
                Some(m.text.clone())
            }
            _ => None,
        })
        .collect();
    out.extend(ev.iter().filter_map(|e| match &e.body {
        EventKind::CommonsNoted(n) if e.day == Some(day) => Some(n.text.clone()),
        _ => None,
    }));
    out
}

#[tokio::test]
async fn embed_calls_are_capped_and_recorded() {
    let h = Harness::new("embeddings");
    let cfg = cfg();
    let mock = Arc::new(h.mock("embeddings"));
    let mut engine = start(&h, &cfg, embedded_router(&h, &cfg, mock, EMBED_PRICE));
    let old = seed_old_memories(&mut engine);
    for _ in 1..=3 {
        assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    }
    assert!(engine.parked().is_none());
    let ev = events(&h);
    let calls = embed_requests(&ev);

    // Day 1: nothing has a vector yet, so no turn embeds its query; the
    // day ends with one batch: the day's memories and notes, then the 64
    // oldest unembedded memories (R15), never all 70 at once.
    let day_batches: Vec<&(&Event, Vec<String>)> =
        calls.iter().filter(|(e, _)| e.turn_id.is_none()).collect();
    let query_calls: Vec<&(&Event, Vec<String>)> =
        calls.iter().filter(|(e, _)| e.turn_id.is_some()).collect();
    assert_eq!(day_batches.len(), 3, "one batch per day");
    assert!(query_calls.iter().all(|(e, _)| e.day != Some(1)));
    let today1 = texts_written_on(&ev, 1);
    let old_texts: Vec<String> = old.iter().map(|(_, t)| t.clone()).collect();
    let mut want1 = today1.clone();
    want1.extend(old_texts[..BACKFILL_PER_DAY].iter().cloned());
    assert_eq!(BACKFILL_PER_DAY, 64);
    assert_eq!(day_batches[0].1, want1);
    assert_eq!(day_batches[0].0.day, Some(1));
    // Day 2: its own, then the 6 old ones left. Day 3: only its own.
    let mut want2 = texts_written_on(&ev, 2);
    want2.extend(old_texts[BACKFILL_PER_DAY..].iter().cloned());
    assert_eq!(day_batches[1].1, want2);
    assert_eq!(day_batches[2].1, texts_written_on(&ev, 3));

    // Each batch is gated and recorded: reserved before the request, the
    // response priced and settled; every input gets its vector event,
    // bit-exact, caused by the response; nothing is embedded twice.
    let vectors = vector_events(&ev);
    let mut seen: Vec<&str> = vectors.iter().map(|v| v.0.as_str()).collect();
    seen.sort_unstable();
    let before = seen.len();
    seen.dedup();
    assert_eq!(seen.len(), before, "nothing embedded twice");
    for (req, inputs) in &calls {
        let reserved = ev
            .iter()
            .rev()
            .find(|e| e.seq < req.seq && matches!(e.body, EventKind::BudgetReserved(_)))
            .unwrap();
        assert_eq!(reserved.seq + 1, req.seq, "reserved right before the call");
        let resp = ev
            .iter()
            .find(|e| e.caused_by.as_ref() == Some(&req.id))
            .unwrap();
        let EventKind::ModelResponse(r) = &resp.body else {
            panic!("the request's response")
        };
        let cost = resp.cost.as_ref().expect("priced");
        assert!(cost.usd.get() > 0.0);
        assert!(
            ev.iter()
                .any(|e| e.seq > resp.seq && matches!(e.body, EventKind::BudgetSettled(_))),
            "settled"
        );
        let sent = vectors_of(&r.raw);
        assert_eq!(sent.len(), inputs.len());
        if req.turn_id.is_none() {
            let mine: Vec<_> = vectors
                .iter()
                .filter(|v| v.2.as_deref() == Some(resp.id.as_str()))
                .collect();
            assert_eq!(mine.len(), inputs.len());
            for (v, s) in mine.iter().zip(&sent) {
                assert_eq!(&v.1, s, "{} keeps the provider's vector exactly", v.0);
                assert!(v.3 > resp.seq);
            }
        }
    }
    // The old memories all have vectors after day 2, notes too.
    for (id, _) in &old {
        assert!(vectors.iter().any(|v| v.0 == id.as_str()), "{id} embedded");
    }
    let notes = ev
        .iter()
        .filter(|e| matches!(e.body, EventKind::CommonsNoted(_)))
        .count();
    assert!(
        notes > 10,
        "{notes} notes: more than the commons block shows"
    );
    assert_eq!(
        ev.iter()
            .filter(|e| matches!(e.body, EventKind::CommonsEmbedded(_)))
            .count(),
        notes
    );

    // Days 2 and 3: one query embed per turn, inside the turn, before its
    // chat call, of the last three turns plus the day summary.
    let turns: Vec<&Event> = ev
        .iter()
        .filter(|e| matches!(e.body, EventKind::TurnRequested(_)) && e.day != Some(1))
        .collect();
    assert_eq!(query_calls.len(), turns.len(), "one query embed per turn");
    for t in turns {
        let mine: Vec<_> = query_calls
            .iter()
            .filter(|(e, _)| e.turn_id == t.turn_id)
            .collect();
        assert_eq!(mine.len(), 1);
        let (q, inputs) = mine[0];
        assert_eq!(inputs.len(), 1);
        assert_eq!(q.caused_by.as_ref(), Some(&t.id));
        let chat = ev
            .iter()
            .find(|e| {
                e.turn_id == t.turn_id
                    && matches!(&e.body, EventKind::ModelRequest(r) if r.purpose == ModelPurpose::Chat)
            })
            .unwrap();
        assert!(q.seq < chat.seq, "query embedded before the chat call");
    }

    // Meaning: on day 2, the persona after "ocean currents carry ships
    // away" recalls "The tide drags vessels…" (no shared word) above
    // "Accounting ships invoices…" (shares "ships").
    let tide: Vec<String> = mem_ids(&ev, "The tide drags");
    let accounting: Vec<String> = mem_ids(&ev, "Accounting ships");
    let slot1 = ev
        .iter()
        .find(|e| {
            e.day == Some(2)
                && matches!(&e.body, EventKind::TurnRequested(t) if t.slot == 1 && !t.challenge)
        })
        .unwrap();
    let accessed: Vec<String> = ev
        .iter()
        .filter(|e| e.turn_id == slot1.turn_id)
        .filter_map(|e| match &e.body {
            EventKind::MemoryAccessed(a) => Some(a.memory_id.as_str().to_owned()),
            _ => None,
        })
        .collect();
    let pos = |ids: &[String]| accessed.iter().position(|a| ids.contains(a));
    assert!(
        pos(&tide).unwrap() < pos(&accounting).unwrap(),
        "paraphrase first: {accessed:?}"
    );

    // R13: older notes (beyond the latest 10) are recalled in an untrusted
    // block labelled with their author, and never as memory accesses.
    let user = prompt_of(&ev, slot1);
    let marker = format!("{UNTRUSTED_START} source=\"commons\" id=\"recalled\">>>");
    let start = user
        .find(&marker)
        .unwrap_or_else(|| panic!("a recalled-notes block: {accessed:?}\n{user}"));
    let block = &user[start..start + user[start..].find(UNTRUSTED_END).unwrap()];
    assert!(block.contains("The harbour empties when the water goes out."));
    assert!(block.contains(&format!("] {MODERATOR_ID} (day 1, round 1): The harbour")));
    let note_ids: Vec<String> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::CommonsNoted(n) => Some(n.note_id.clone()),
            _ => None,
        })
        .collect();
    assert!(ev.iter().all(|e| match &e.body {
        EventKind::MemoryAccessed(a) => !note_ids.contains(&a.memory_id.as_str().to_owned()),
        EventKind::MemoryWritten(m) => !note_ids.contains(&m.memory_id.as_str().to_owned()),
        _ => true,
    }));
    let in_memories: u32 = h
        .store
        .query_json(
            "SELECT COUNT(*) AS n FROM memories m JOIN commons c ON c.note_id = m.memory_id",
            &[],
            &[],
        )
        .unwrap()[0]["n"]
        .as_u64()
        .unwrap() as u32;
    assert_eq!(in_memories, 0);

    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

fn mem_ids(ev: &[Event], prefix: &str) -> Vec<String> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::MemoryWritten(m) if m.text.starts_with(prefix) => {
                Some(m.memory_id.as_str().to_owned())
            }
            _ => None,
        })
        .collect()
}

fn prompt_of(ev: &[Event], turn: &Event) -> String {
    ev.iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r)
                if e.turn_id == turn.turn_id && r.purpose == ModelPurpose::Chat =>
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
        .unwrap()
}

#[tokio::test]
async fn a_clamped_embed_never_blocks_the_day() {
    let h = Harness::new("embeddings_clamped");
    let cfg = cfg();
    let mock = Arc::new(h.mock("embeddings"));
    // So dear that one batch is over every cap by itself: a permanent
    // clamp for the embed call only; chat calls stay cheap.
    let mut engine = start(&h, &cfg, embedded_router(&h, &cfg, mock, 1.0e9));
    seed_old_memories(&mut engine);
    for _ in 1..=2 {
        assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    }
    assert!(engine.parked().is_none(), "the room is not parked");
    let ev = events(&h);
    assert!(embed_requests(&ev).is_empty(), "nothing sent");
    assert!(
        vector_events(&ev).is_empty(),
        "everything stays on word overlap"
    );
    let clamps = ev
        .iter()
        .filter(|e| matches!(e.body, EventKind::BudgetClamped(_)))
        .count();
    assert_eq!(clamps, 2, "one clamped batch per day, recorded");
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::RoomPaused(_)))
    );
    assert_eq!(
        ev.iter()
            .filter(|e| matches!(e.body, EventKind::DayEnded(_)))
            .count(),
        2
    );
    // Retrieval still ran on word overlap.
    assert!(
        ev.iter()
            .any(|e| matches!(e.body, EventKind::MemoryAccessed(_)))
    );
    h.assert_replay_equal();
}

#[tokio::test]
async fn no_embeddings_configured_makes_no_embed_calls() {
    let h = Harness::new("embeddings_off");
    let cfg = cfg();
    let mock = Arc::new(h.mock("embeddings"));
    let router = room_e2e::mock_router(&cfg, mock, h.kill_switch(), None);
    let mut engine = start(&h, &cfg, router);
    seed_old_memories(&mut engine);
    for _ in 1..=2 {
        assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    }
    let ev = events(&h);
    assert!(embed_requests(&ev).is_empty());
    assert!(vector_events(&ev).is_empty());
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::BudgetClamped(_)))
    );
    h.assert_replay_equal();
}

// v1 Task 5 fix round 1 (R16): a failing embeddings provider. Ways it can
// fail:
// - Every turn's query embed retries the whole transient window (a day
//   lost to an optional enhancement): after one failed call (its retries
//   counted as one) the room embeds nothing more that sim day.
// - The latch is not recorded, is recorded more than once, or quotes a key.
// - The latch outlives the day: the next day must embed again, and pick up
//   the items the failed day left on word overlap.
// - The failure pauses the room or stops turns or reflection.
#[tokio::test]
async fn a_failing_embeddings_provider_is_off_for_the_rest_of_the_day() {
    let h = Harness::new("embeddings_outage");
    let cfg = cfg();
    let mock = Arc::new(h.mock("embeddings_outage"));
    let mut engine = start(&h, &cfg, embedded_router(&h, &cfg, mock, EMBED_PRICE));
    for _ in 1..=3 {
        assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    }
    assert!(engine.parked().is_none());
    let ev = events(&h);
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::RoomPaused(_)))
    );
    let calls = embed_requests(&ev);
    // One logical call = one (turn, cause) context; its retries share it.
    let logical = |day: u32| {
        let mut ctxs: Vec<(Option<String>, Option<String>)> = calls
            .iter()
            .filter(|(e, _)| e.day == Some(day))
            .map(|(e, _)| {
                (
                    e.turn_id.as_ref().map(|t| t.as_str().to_owned()),
                    e.caused_by.as_ref().map(|c| c.as_str().to_owned()),
                )
            })
            .collect();
        ctxs.dedup();
        ctxs.len()
    };
    let failed: Vec<&Event> = ev
        .iter()
        .filter(|e| {
            e.day == Some(2)
                && matches!(&e.body, EventKind::ModelResponse(r)
                    if r.status == Some(503))
        })
        .collect();
    assert!(failed.len() > 1, "the one call was retried");
    assert_eq!(logical(2), 1, "at most one failed embed call on day 2");
    let latches: Vec<&Event> = ev
        .iter()
        .filter(|e| matches!(e.body, EventKind::EmbedDisabledForDay(_)))
        .collect();
    assert_eq!(latches.len(), 1, "recorded once");
    let EventKind::EmbedDisabledForDay(l) = &latches[0].body else {
        unreachable!()
    };
    assert_eq!(l.day, 2);
    assert_eq!(latches[0].day, Some(2));
    assert!(l.reason.contains("503"), "{}", l.reason);
    // The day still had all its turns and reflections.
    let per_day = |day: u32, f: fn(&EventKind) -> bool| {
        ev.iter()
            .filter(|e| e.day == Some(day) && f(&e.body))
            .count()
    };
    let spoken = |k: &EventKind| matches!(k, EventKind::TurnSpoken(_));
    let written = |k: &EventKind| matches!(k, EventKind::MemoryWritten(_));
    assert_eq!(per_day(2, spoken), per_day(1, spoken));
    assert_eq!(per_day(2, written), per_day(1, written));
    // Day 2 embedded nothing; day 3 embeds again: a query per turn and a
    // batch that also carries day 2's memories and notes.
    let vectors_on = |day: u32| {
        ev.iter()
            .filter(|e| {
                e.day == Some(day)
                    && matches!(
                        e.body,
                        EventKind::MemoryEmbedded(_) | EventKind::CommonsEmbedded(_)
                    )
            })
            .count()
    };
    assert_eq!(vectors_on(2), 0);
    assert_eq!(
        logical(3),
        per_day(3, |k| matches!(k, EventKind::TurnRequested(_))) + 1
    );
    let day3_batch = calls
        .iter()
        .find(|(e, _)| e.day == Some(3) && e.turn_id.is_none())
        .unwrap();
    let mut want = texts_written_on(&ev, 3);
    want.extend(texts_written_on(&ev, 2));
    assert_eq!(day3_batch.1.len(), want.len());
    assert_eq!(vectors_on(3), want.len());
    h.assert_replay_equal();
}
