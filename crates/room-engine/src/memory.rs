//! Writing to a persona's memory stream (design §5.3; v0 Task 7).
//!
//! A memory is one `memory.written` event (projected to `memories`); it is
//! never updated or deleted. Its `day` is the engine's current day.
//!
//! v1 Task 5: embeddings ([`embed_day`], [`query_vector`]).

use room_core::event::Actor;
use room_core::id::{EventId, MemoryId, PersonaId, prefix};
use room_core::kinds::{EventKind, MemoryKind, MemoryWritten};

pub use room_store::Memory;

use crate::engine::{Engine, EngineError};
// v1 Task 5
use room_core::kinds::{CommonsEmbedded, MemoryEmbedded};
// v1 Task 5 fix round 1
use crate::prompt::{cap, one_line};
use room_core::kinds::EmbedDisabledForDay;
// v1 Task 6
use room_core::json::Finite;

// v1 Task 6
/// Bounds of a relationship memory's `respect` and `warmth` (design v1
/// §5.7), inclusive.
pub const FEELING_MIN: f64 = -1.0;
pub const FEELING_MAX: f64 = 1.0;

/// Importance bounds (design §5.3).
pub const IMPORTANCE_MIN: u8 = 1;
pub const IMPORTANCE_MAX: u8 = 10;

/// What a new memory says; the id and day are the engine's.
#[derive(Debug, Clone, PartialEq)]
pub struct NewMemory {
    pub persona_id: PersonaId,
    pub kind: MemoryKind,
    pub text: String,
    pub importance: u8,
    /// The other persona a `relationship` memory is about.
    pub about: Option<PersonaId>,
    /// The episodes a `distilled` memory summarises.
    pub source_ids: Vec<MemoryId>,
    /// Memory or event ids behind it (already checked by the caller).
    pub evidence: Vec<String>,
    // v0 Task 10
    /// Ids this memory was copied from (an inherited note links its
    /// original); empty for everything else.
    pub links: Vec<String>,
    // v1 Task 6 (design v1 §5.7, D32)
    /// A `relationship` memory's respect and warmth, each −1..1; `None`
    /// on every other memory (already checked by the caller; [`write`]
    /// refuses anything else).
    pub respect: Option<Finite>,
    pub warmth: Option<Finite>,
}

/// Appends `memory.written` (by `actor`, caused by `caused_by`, on the
/// engine's day and round) and returns the memory as stored. Refuses
/// ([`EngineError::Memory`], nothing written) empty text or an importance
/// outside 1–10. v1 Task 6: also respect or warmth outside −1..1, or on a
/// memory that is not a `relationship`.
pub fn write(
    engine: &mut Engine,
    actor: Actor,
    caused_by: Option<EventId>,
    m: NewMemory,
) -> Result<Memory, EngineError> {
    write_in(engine, actor, caused_by, m, None)
}

// v3 Task 8 (plan R9)
/// [`write`] into `home`'s log, on its latest started day: a guest's
/// memory, written by its host's engine (the cross-room rule: facts about
/// a persona's self go to its home log).
pub fn write_home(
    engine: &mut Engine,
    home: &room_core::id::RoomId,
    actor: Actor,
    caused_by: Option<EventId>,
    m: NewMemory,
) -> Result<Memory, EngineError> {
    write_in(engine, actor, caused_by, m, Some(home))
}

fn write_in(
    engine: &mut Engine,
    actor: Actor,
    caused_by: Option<EventId>,
    m: NewMemory,
    home: Option<&room_core::id::RoomId>, // v3 Task 8
) -> Result<Memory, EngineError> {
    if m.text.trim().is_empty() {
        return Err(EngineError::Memory("a memory needs text".into()));
    }
    if !(IMPORTANCE_MIN..=IMPORTANCE_MAX).contains(&m.importance) {
        return Err(EngineError::Memory(format!(
            "importance {} is outside {IMPORTANCE_MIN}–{IMPORTANCE_MAX}",
            m.importance
        )));
    }
    // v1 Task 6
    for (name, x) in [("respect", m.respect), ("warmth", m.warmth)] {
        let Some(x) = x else { continue };
        if m.kind != MemoryKind::Relationship {
            return Err(EngineError::Memory(format!(
                "{name} belongs to a relationship memory only"
            )));
        }
        if !(FEELING_MIN..=FEELING_MAX).contains(&x.get()) {
            return Err(EngineError::Memory(format!(
                "{name} {} is outside {FEELING_MIN}..{FEELING_MAX}",
                x.get()
            )));
        }
    }
    let memory = Memory {
        memory_id: MemoryId::new(engine.ids().next_id(prefix::MEMORY)),
        persona_id: m.persona_id,
        kind: m.kind,
        text: m.text,
        importance: m.importance,
        // v3 Task 8: a guest's memory carries its home's day.
        day: match home {
            Some(h) => engine.store.lock().last_started_day(h)?,
            None => engine.day,
        },
        links: m.links,
        source_ids: m.source_ids,
        evidence: m.evidence,
        about_persona_id: m.about,
        respect: m.respect.map(Finite::get), // v1 Task 6
        warmth: m.warmth.map(Finite::get),
    };
    let body = EventKind::MemoryWritten(MemoryWritten {
        memory_id: memory.memory_id.clone(),
        persona_id: memory.persona_id.clone(),
        kind: memory.kind,
        text: memory.text.clone(),
        importance: memory.importance,
        day: memory.day,
        links: memory.links.clone(),
        source_ids: memory.source_ids.clone(),
        evidence: memory.evidence.clone(),
        about_persona_id: memory.about_persona_id.clone(),
        respect: m.respect, // v1 Task 6
        warmth: m.warmth,
    });
    let mut event = match home {
        Some(h) => crate::envoys::home_event(engine, h, actor, body)?, // v3 Task 8
        None => engine.event_now(actor, body),
    };
    if let Some(cause) = caused_by {
        event = event.caused_by(cause);
    }
    engine.append(event)?;
    Ok(memory)
}

// v1 Task 5 (design v1 §5.3, D28; §5.2, R13; §9 D33, R15)
//
// Embedding. Nothing is embedded when the write happens: the day's new
// memories and commons notes go in one batched call at the end of the day
// (after reflection and distillation, [`embed_day`]), together with at most
// [`BACKFILL_PER_DAY`] older items that have no vector yet (an upgraded v0
// room's, or ones whose embed failed or was clamped), oldest first, so a
// backlog drains over days and never as one big call. A turn embeds its
// retrieval query once ([`query_vector`]). Every call goes through the
// router and the budget gate; a clamp or a provider failure only leaves the
// items on word overlap.

/// Older unembedded memories and notes one room's end-of-day batch may
/// carry beside the day's own (R15).
pub const BACKFILL_PER_DAY: usize = 64;
/// The actor of `memory.embedded` / `commons.embedded` and of embed calls.
pub const EMBED_ACTOR: &str = "memory";

/// One item of an embed batch.
enum Item {
    Memory(MemoryId),
    Note(String),
}

/// What became of an embed call the day must not wait on.
///
/// v1 Task 5 fix round 1 (R16): a provider or transport failure (after the
/// router's retries) or a malformed reply latches embedding off for the
/// rest of the room's sim day, recorded once as `embed.disabled_for_day`
/// (the error scrubbed of keys, on one line), so one outage costs the day
/// at most one retry window, not one per turn. A budget clamp does not
/// latch: it is recorded as `budget.clamped` and the next call is checked
/// against the caps again.
fn soft(engine: &mut Engine, e: room_llm::RouterError) -> Result<(), EngineError> {
    match e {
        room_llm::RouterError::Killed => {
            engine.mark_killed();
            Err(EngineError::Killed)
        }
        room_llm::RouterError::Store(e) => Err(e.into()),
        // Final whole-branch review M4: a halt is not an embed outage.
        room_llm::RouterError::Halted => Err(engine.halted_by_router()),
        room_llm::RouterError::Clamped { .. } => Ok(()),
        e => {
            let reason = cap(&one_line(&engine.router.scrub_secrets(&e.to_string())));
            let day = engine.day;
            let event = engine.event_now(
                Actor::system(EMBED_ACTOR),
                EventKind::EmbedDisabledForDay(EmbedDisabledForDay { day, reason }),
            );
            engine.append(event)?;
            Ok(())
        }
    }
}

/// The embeddings model when embedding is on for the engine's room today:
/// configured and priced, and not latched off for this sim day (R16).
fn model_today(engine: &Engine) -> Result<Option<String>, EngineError> {
    let Some(model) = engine.router.embeddings_model().map(str::to_owned) else {
        return Ok(None);
    };
    if engine
        .store
        .lock()
        .embed_disabled_on(&engine.room_id, engine.day)?
    {
        return Ok(None);
    }
    Ok(Some(model))
}

/// The end-of-day embed batch of the engine's room: the day's memories
/// (log order), the day's notes, then up to [`BACKFILL_PER_DAY`] older
/// memories and notes without a vector, oldest first. One call, then one
/// `memory.embedded` / `commons.embedded` per item, caused by the
/// response. Does nothing when embedding is off or nothing is pending.
pub async fn embed_day(engine: &mut Engine) -> Result<(), EngineError> {
    let Some(model) = model_today(engine)? else {
        return Ok(());
    };
    let day = engine.day;
    let (memories, notes) = {
        let store = engine.store.lock();
        (
            store.unembedded_memories(&engine.room_id, &model)?,
            store.unembedded_notes(&engine.room_id, &model)?,
        )
    };
    let mut items: Vec<(Item, String)> = vec![];
    let mut older: Vec<(Item, String)> = vec![];
    for m in memories {
        let item = (Item::Memory(m.memory_id), m.text);
        if m.day == day {
            items.push(item);
        } else {
            older.push(item);
        }
    }
    let mut older_notes = vec![];
    for n in notes {
        let item = (Item::Note(n.note_id), n.text);
        if n.day == day {
            items.push(item);
        } else {
            older_notes.push(item);
        }
    }
    older.extend(older_notes);
    items.extend(older.into_iter().take(BACKFILL_PER_DAY));
    if items.is_empty() {
        return Ok(());
    }
    engine.check_walls()?;
    let texts: Vec<String> = items.iter().map(|(_, t)| t.clone()).collect();
    let ctx = room_llm::CallContext {
        actor: Actor::system(EMBED_ACTOR),
        session_id: Some(engine.session_id()),
        group_id: None,
        turn_id: None,
        caused_by: None,
        persona: None,
        day,
        round: engine.round,
        slot: 0,
        kind: room_llm::CallKind::Reflect,
    };
    let router = engine.router.clone();
    let outcome = match router.embed(&engine.gate, &ctx, &texts).await {
        Ok(o) => o,
        Err(e) => return soft(engine, e),
    };
    for ((item, _), embedding) in items.into_iter().zip(&outcome.embeddings) {
        let vector = room_core::json::Vector::from(embedding);
        let body = match item {
            Item::Memory(memory_id) => EventKind::MemoryEmbedded(MemoryEmbedded {
                memory_id,
                model: embedding.model().to_owned(),
                vector,
            }),
            Item::Note(note_id) => EventKind::CommonsEmbedded(CommonsEmbedded {
                note_id,
                model: embedding.model().to_owned(),
                vector,
            }),
        };
        let event = engine
            .event_now(Actor::system(EMBED_ACTOR), body)
            .caused_by(outcome.response_event.clone());
        engine.append(event)?;
    }
    Ok(())
}

/// The vector of a turn's retrieval `query`, from one embed call through
/// the gate (`ctx` is the turn's). `None`, with no call, when embedding is
/// off, the query is blank, or nothing the persona could recall
/// (its memories, its room's notes) has a vector of the model yet;
/// `None` too when the call is clamped or fails (the turn then ranks by
/// word overlap).
pub(crate) async fn query_vector(
    engine: &mut Engine,
    ctx: &room_llm::CallContext,
    self_room: &room_core::id::RoomId, // v3 Task 8: a guest's home
    persona: &PersonaId,
    query: &str,
) -> Result<Option<room_core::json::Embedding>, EngineError> {
    let Some(model) = model_today(engine)? else {
        return Ok(None);
    };
    if query.trim().is_empty() {
        return Ok(None);
    }
    let any = {
        let store = engine.store.lock();
        !store.memory_vectors(self_room, persona, &model)?.is_empty()
            || !store.note_vectors(&engine.room_id, &model)?.is_empty()
    };
    if !any {
        return Ok(None);
    }
    let router = engine.router.clone();
    match router.embed(&engine.gate, ctx, &[query.to_owned()]).await {
        Ok(mut o) => Ok(o.embeddings.pop()),
        Err(e) => soft(engine, e).map(|()| None),
    }
}
