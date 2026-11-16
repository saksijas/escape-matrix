//! v3 Task 7 (v3 design §3, §5; plan R11, R12, R13, R22): moving between
//! rooms, and rooms that end empty.
//!
//! - `ask_to_join {room, letter}` ([`ask_to_join`]) files a petition **in
//!   the target's log** (`petition.filed`, actor the mover's qualified id
//!   `<id>@<home>`, caused by its tool call); the home log has only the
//!   tool call and its result.
//! - the target admits it by a typed act (`admit {petition}`):
//!   [`admit_check`] at proposal and at close, [`admit`] records
//!   `petition.admitted {move_id}`.
//! - each room's day start runs [`settle`] first, in this order, each step
//!   idempotent by its key: (1) the target side lapses its open petitions
//!   (`today ≥ filed_day + PETITION_DAYS`, or the persona no longer lives
//!   at home); (2) the home side records `persona.departed` for every
//!   admitted petition of a living resident with no departure; (3)
//!   foundings ([`crate::founding::settle`], v3 Task 9: the engine's
//!   founding hook; Task 10 executes the pledged ones there); (4) the target
//!   side records the arrival batch
//!   of every departure to it with no arrival ([`arrive`]); (5) a room with
//!   nobody living ends `room.ended {reason: empty}`.
//! - [`refill`] (async, after the day start) is R13: one birth per departure
//!   of today, caused by it, while anyone lives (v4 Task 5, ruling V4: and
//!   only while the room holds fewer than its `population` rule).
//!
//! A room never writes into another room's log except the petition (which
//! changes the target: it is the target's to vote on); every other half is
//! read from the store by the room it changes, at its own day start, and
//! linked by `move_id`. So each room's log replays alone.

use std::collections::BTreeSet;

use room_core::event::{Actor, By, ByKind, Event, Provenance};
use room_core::id::{EventId, MemoryId, PersonaId, RoomId, SessionId, VoteId, prefix};
use room_core::json::Finite;
use room_core::kinds::{
    DepartReason, EventKind, MemoryEmbedded, MemoryWritten, Mutation, PersonaArrived,
    PersonaDeparted, PersonaSeated, PersonaVersioned, PetitionAdmitted, PetitionFiled,
    PetitionLapsed, StopReason, ToolOutcome,
};
use room_tools::tools::{ASK_TO_JOIN, LETTER_MAX_CHARS};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::prompt::{LetterLine, cap, one_line};
use crate::society::{DayStart, qualified};
use crate::votes::CallSite;

/// The actor of every system event this module records.
pub const ACTOR: &str = "moves";
/// A petition not admitted by the target's day `filed_day + PETITION_DAYS`
/// lapses at that day's start.
pub const PETITION_DAYS: u32 = 3;
/// `persona.seated.reason` of an arrival.
pub const SEATED_ARRIVED: &str = "arrived";

fn message(text: String) -> Value {
    json!({ "message": text })
}

fn failed(text: String) -> Result<(ToolOutcome, Value), EngineError> {
    Ok((ToolOutcome::Failed, message(text)))
}

fn room_of(e: &Event) -> Option<RoomId> {
    e.session_id.as_ref().map(|s| RoomId::new(s.as_str()))
}

/// One petition as the target's log has it.
#[derive(Debug, Clone)]
struct Petition {
    filed: PetitionFiled,
    /// The room it was filed with (whose log holds it).
    target: RoomId,
    seq: u64,
    admitted: Option<String>,
    lapsed: bool,
}

/// Every petition filed with `target` (every room's, when `None`), in log
/// order, with what became of it.
fn petitions(engine: &Engine, target: Option<&RoomId>) -> Result<Vec<Petition>, EngineError> {
    let events = engine.store.lock().society_events(
        &["petition.filed", "petition.admitted", "petition.lapsed"],
        target,
    )?;
    let mut out: Vec<Petition> = vec![];
    for e in events {
        let Some(room) = room_of(&e) else { continue };
        match e.body {
            EventKind::PetitionFiled(filed) => out.push(Petition {
                filed,
                target: room,
                seq: e.seq,
                admitted: None,
                lapsed: false,
            }),
            EventKind::PetitionAdmitted(a) => {
                if let Some(p) = out
                    .iter_mut()
                    .find(|p| p.target == room && p.filed.petition_id == a.petition_id)
                {
                    p.admitted = Some(a.move_id);
                }
            }
            EventKind::PetitionLapsed(l) => {
                if let Some(p) = out
                    .iter_mut()
                    .find(|p| p.target == room && p.filed.petition_id == l.petition_id)
                {
                    p.lapsed = true;
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// A deferred `ask_to_join`: the `tool.result` outcome and value.
pub(crate) fn ask_to_join(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    if !engine.society.neighbours {
        return failed(format!(
            "There are no other rooms here, so {ASK_TO_JOIN} did nothing."
        ));
    }
    let done = "nothing was sent";
    let target = args
        .get("room")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let letter = args
        .get("letter")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    // v4 Task 6 (design §8, V7): a guest asks only its host, and its
    // petition is filed as from home: its home id and home room.
    let guest = crate::envoys::guest_seat(engine, site.persona)?;
    if guest.is_some() && target != engine.room_id.as_str() {
        return failed(format!(
            "As a guest you can ask only {}, where you are; {done}.",
            engine.room_id
        ));
    }
    let (home, persona) = match &guest {
        Some(s) => (s.home.clone(), s.home_id.clone()),
        None => (engine.room_id.clone(), site.persona.clone()),
    };
    let living = engine.store.lock().living_room_ids()?;
    let others: Vec<String> = living
        .iter()
        .filter(|r| **r != engine.room_id)
        .map(ToString::to_string)
        .collect();
    if target == home.as_str() {
        // v4 Task 6: home, not the room a guest is in
        return failed(format!(
            "You live in {target}; {ASK_TO_JOIN} asks another room, so {done}."
        ));
    }
    let target = RoomId::new(target);
    if !living.contains(&target) {
        let rooms = if others.is_empty() {
            "there is no other room".to_owned()
        } else {
            format!("the other rooms are {}", others.join(", "))
        };
        return failed(format!(
            "There is no room {} to ask ({rooms}), so {done}.",
            one_line(&cap(target.as_str()))
        ));
    }
    let chars = letter.chars().count();
    if !(1..=LETTER_MAX_CHARS).contains(&chars) {
        return failed(format!(
            "The letter must be 1 to {LETTER_MAX_CHARS} characters, not {chars}, so {done}."
        ));
    }
    // v3 Task 8 (Task 7 follow-up a): a petition to a room that has ended
    // is closed (no departure can follow it).
    let open = petitions(engine, None)?.into_iter().find(|p| {
        p.filed.from_room == home // v4 Task 6
            && p.filed.persona == persona
            && !p.lapsed
            && living.contains(&p.target)
    });
    if let Some(p) = open {
        let what = if p.admitted.is_some() && guest.is_some() {
            // v4 Task 6
            format!(
                "{} admitted you (petition {}); you leave {home} at its next day start after \
                 you are home",
                p.target, p.filed.petition_id
            )
        } else if p.admitted.is_some() {
            format!(
                "{} admitted you (petition {}); you leave this room at its next day start",
                p.target, p.filed.petition_id
            )
        } else {
            format!(
                "your petition {} to {} is still open; you can ask again once it lapses",
                p.filed.petition_id, p.target
            )
        };
        return failed(format!("{}, so {done}.", cap_first(&what)));
    }
    // v4 Task 6: a guest's self lives at home.
    let Some(me) = engine.store.lock().living_persona(&home, &persona)? else {
        return Err(EngineError::UnknownPersona(site.persona.clone()));
    };
    // v3 Task 8 (Task 7 follow-up b): a petition filed before the
    // target's day 1 counts from its day 1.
    let day = engine.store.lock().last_started_day(&target)?.max(1);
    let petition_id = engine.ids().next_id(prefix::PETITION);
    let actor = Actor {
        kind: site.actor.kind,
        id: qualified(&home, &persona).to_string(), // v4 Task 6
        core_version: site.actor.core_version,
    };
    let body = EventKind::PetitionFiled(PetitionFiled {
        petition_id: petition_id.clone(),
        persona: persona.clone(), // v4 Task 6
        name: me.name,
        from_room: home.clone(),
        letter,
        day,
    });
    // Recorded in the target's log: it is the target's to vote on.
    let new = engine
        .store
        .lock()
        .new_event(actor, body)
        .session(SessionId::new(target.as_str()))
        .caused_by(site.called.clone());
    engine.append(new)?;
    // v4 Task 6 (design §12): a guest leaves home once it is back there.
    let message = if guest.is_some() {
        format!(
            "Your letter went to {target} as petition {petition_id}. If {target} admits it \
             within {PETITION_DAYS} of its days, you leave {home} at its next day start after \
             you are home, with your philosophy, memories and coins."
        )
    } else {
        format!(
            "Your letter went to {target} as petition {petition_id}. If {target} admits it \
             within {PETITION_DAYS} of its days, you leave this room at its next day start; \
             otherwise it lapses."
        )
    };
    Ok((
        ToolOutcome::Ok,
        json!({
            "message": message, // v4 Task 6
            "petition_id": petition_id,
        }),
    ))
}

fn cap_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Whether `petition` can be admitted by this room now (at proposal and
/// again at close): `Ok(Err(reason))` is a plain refusal.
pub(crate) fn admit_check(
    engine: &Engine,
    petition: &str,
) -> Result<Result<(), String>, EngineError> {
    let found = petitions(engine, Some(&engine.room_id))?
        .into_iter()
        .find(|p| p.filed.petition_id == petition.trim());
    Ok(match found {
        None => Err(format!(
            "There is no petition {} to this room",
            one_line(&cap(petition))
        )),
        Some(p) if p.lapsed => Err("the petition lapsed".to_owned()),
        Some(p) if p.admitted.is_some() => Err("the petition was already admitted".to_owned()),
        Some(_) => Ok(()),
    })
}

/// A passed `admit`: `petition.admitted {move_id}`, caused by `cause` (its
/// `act.passed`).
pub(crate) fn admit(
    engine: &mut Engine,
    vote_id: &VoteId,
    petition: &str,
    cause: &EventId,
) -> Result<(), EngineError> {
    let body = EventKind::PetitionAdmitted(PetitionAdmitted {
        petition_id: petition.trim().to_owned(),
        vote_id: vote_id.clone(),
        move_id: engine.ids().next_id(prefix::MOVE),
    });
    engine.append(
        engine
            .event_now(Actor::system(ACTOR), body)
            .caused_by(cause.clone()),
    )?;
    Ok(())
}

/// The departures (`persona.departed` events) of every room, or `room`'s.
fn departures(engine: &Engine, room: Option<&RoomId>) -> Result<Vec<Event>, EngineError> {
    Ok(engine
        .store
        .lock()
        .society_events(&["persona.departed"], room)?)
}

/// The day start's cross-room settlement (see the module docs). Runs first
/// in [`crate::society::day_start`]; does nothing with neighbours off.
pub fn settle(engine: &mut Engine, cause: &EventId) -> Result<DayStart, EngineError> {
    if !engine.society.neighbours {
        return Ok(DayStart::Go);
    }
    // v3 Task 8: envoys first (returns, lapses, today's arrival).
    crate::envoys::settle(engine, cause)?;
    crate::ties::settle(engine, cause)?; // v4 Task 2
    crate::merge::settle(engine, cause)?; // v4 Task 4: offers lapse
    let me = engine.room_id.clone();
    let today = engine.day;
    // 1. Target side: lapses.
    for p in petitions(engine, Some(&me))? {
        if p.lapsed || p.admitted.is_some() {
            continue;
        }
        let at_home = engine
            .store
            .lock()
            .living_persona(&p.filed.from_room, &p.filed.persona)?
            .is_some();
        let reason = if today >= p.filed.day + PETITION_DAYS {
            format!("not admitted within {PETITION_DAYS} days")
        } else if !at_home {
            format!(
                "{} no longer lives in {}",
                p.filed.persona, p.filed.from_room
            )
        } else {
            continue;
        };
        let body = EventKind::PetitionLapsed(PetitionLapsed {
            petition_id: p.filed.petition_id.clone(),
            reason,
        });
        engine.append(
            engine
                .event_now(Actor::system(ACTOR), body)
                .caused_by(cause.clone()),
        )?;
    }
    // 2. Home side: departures of my admitted residents.
    let gone: BTreeSet<String> = departures(engine, Some(&me))?
        .into_iter()
        .filter_map(|e| match e.body {
            EventKind::PersonaDeparted(d) => Some(d.move_id),
            _ => None,
        })
        .collect();
    let living_rooms = engine.store.lock().living_room_ids()?;
    for p in petitions(engine, None)? {
        let Some(move_id) = &p.admitted else { continue };
        if p.filed.from_room != me || gone.contains(move_id) || !living_rooms.contains(&p.target) {
            continue;
        }
        if engine
            .store
            .lock()
            .living_persona(&me, &p.filed.persona)?
            .is_none()
        {
            continue;
        }
        // v3 Task 8 fix round 1 (R10): an envoy away leaves once it is home.
        if crate::envoys::is_away(engine, &p.filed.persona)? {
            continue;
        }
        let coins = crate::wealth::try_balance(engine, &p.filed.persona)?.max(0);
        let body = EventKind::PersonaDeparted(PersonaDeparted {
            persona_id: p.filed.persona.clone(),
            to: p.target.clone(),
            reason: DepartReason::Moved,
            move_id: move_id.clone(),
            coins: u32::try_from(coins).unwrap_or(u32::MAX),
            day: today,
        });
        engine.append(
            engine
                .event_now(Actor::system(ACTOR), body)
                .caused_by(cause.clone()),
        )?;
    }
    // 2b. v3 final fix wave (I3): a mover whose target ended before its
    // arrival comes back home, keyed by the same `move_id`.
    returns(engine, cause)?;
    // v4 Task 4 (design §4): the absorbed side of an agreed merge, after
    // the envoys and the admitted departures; a room it ends records
    // nothing more (no foundings, no arrivals).
    if let Some(ended) = crate::merge::execute(engine)? {
        return Ok(ended);
    }
    // 3. Foundings (v3 Task 9: the hook; Task 10 executes the pledged ones).
    crate::founding::settle(engine, cause)?; // v3 Task 9
    // 4. Target side: arrivals of every departure to me.
    let arrived = arrived_moves(engine, &me)?;
    for d in departures(engine, None)? {
        let EventKind::PersonaDeparted(dep) = &d.body else {
            continue;
        };
        if dep.to != me || arrived.contains(&dep.move_id) {
            continue;
        }
        arrive(engine, &d, cause)?;
    }
    crate::merge::receive(engine, cause)?; // v4 Task 4: the host side
    // 5. Nobody left: the room ends and frees its slot.
    if engine.store.lock().living_personas(&me)?.is_empty() {
        engine.record_ended(StopReason::Empty)?;
        return Ok(DayStart::Emptied);
    }
    Ok(DayStart::Go)
}

// v3 final fix wave (I3)
/// Whether a departure to this room has not arrived yet (its target half
/// is this room's next day start). Such a room does not collapse.
pub(crate) fn arrivals_pending(engine: &Engine) -> Result<bool, EngineError> {
    if !engine.society.neighbours {
        return Ok(false);
    }
    let me = &engine.room_id;
    let arrived = arrived_moves(engine, me)?;
    Ok(departures(engine, None)?.iter().any(|d| {
        matches!(&d.body, EventKind::PersonaDeparted(dep)
            if dep.to == *me && !arrived.contains(&dep.move_id))
    }))
}

/// The `move_id` of every `persona.arrived` in `room`.
fn arrived_moves(engine: &Engine, room: &RoomId) -> Result<BTreeSet<String>, EngineError> {
    Ok(engine
        .store
        .lock()
        .society_events(&["persona.arrived"], Some(room))?
        .into_iter()
        .filter_map(|e| match e.body {
            EventKind::PersonaArrived(a) => Some(a.move_id),
            _ => None,
        })
        .collect())
}

// v3 final fix wave (I3)
/// Step 2b of [`settle`], the home side: every departure of this room whose
/// target has ended (`room.ended`) with no arrival there comes back here,
/// as an arrival batch with `reason: returned`, `from_room` this room and
/// the same `move_id` (the R11 id: suffixed, since this room held it). The
/// coins it left with come back with it. Idempotent by `move_id`.
fn returns(engine: &mut Engine, cause: &EventId) -> Result<(), EngineError> {
    let me = engine.room_id.clone();
    let back = arrived_moves(engine, &me)?;
    for d in departures(engine, Some(&me))? {
        let EventKind::PersonaDeparted(dep) = &d.body else {
            continue;
        };
        if back.contains(&dep.move_id) {
            continue;
        }
        let ended = !engine
            .store
            .lock()
            .society_events(&["room.ended"], Some(&dep.to))?
            .is_empty();
        if !ended || arrived_moves(engine, &dep.to)?.contains(&dep.move_id) {
            continue;
        }
        let (_, mut events) = arrival_events(engine, &d, cause)?;
        if let Some(EventKind::PersonaArrived(a)) = events.first_mut().map(|e| &mut e.body) {
            a.reason = DepartReason::Returned;
        }
        engine.store.lock().append_all(events)?;
    }
    Ok(())
}

/// `id`, or `id` qualified with `room` when it is not already qualified:
/// a persona of another room as this room writes it.
pub(crate) fn foreign(room: &RoomId, here: &RoomId, id: &PersonaId) -> PersonaId {
    // v3 Task 8 (Task 7 follow-up c): an id qualified with the room the
    // persona arrives in names a resident here: plain.
    if let Some((plain, at)) = id.as_str().rsplit_once('@') {
        if at == here.as_str() {
            return PersonaId::new(plain);
        }
        return id.clone();
    }
    // v3 final fix wave (I3): a mover returning home is not foreign there.
    if room == here {
        return id.clone();
    }
    qualified(room, id)
}

/// The id a mover takes here (R11): its own if this room never held it,
/// else `<id>.<n>` with the smallest `n ≥ 2` this room never held.
fn arrival_id(engine: &Engine, id: &PersonaId) -> Result<PersonaId, EngineError> {
    let store = engine.store.lock();
    if !store.ever_held(&engine.room_id, id)? {
        return Ok(id.clone());
    }
    let mut n = 2u32;
    loop {
        let candidate = PersonaId::new(format!("{id}.{n}"));
        if !store.ever_held(&engine.room_id, &candidate)? {
            return Ok(candidate);
        }
        n += 1;
    }
}

/// The arrival batch of `departure` (a `persona.departed` of another room,
/// to this one), written in one transaction: `persona.arrived` (R11 id;
/// R12: what the mover carries) → its v1 (the philosophy it left with) →
/// `persona.seated {reason: arrived}` → a copy of every non-quarantined
/// memory and of each one's embedding, all caused by the arrival.
pub fn arrive(
    engine: &mut Engine,
    departure: &Event,
    cause: &EventId,
) -> Result<PersonaId, EngineError> {
    let (id, events) = arrival_events(engine, departure, cause)?;
    engine.store.lock().append_all(events)?;
    Ok(id)
}

// v3 Task 9 fix round 1: split from `arrive`, so a founded room's start is
// one transaction.
/// The arrival batch [`arrive`] appends, unappended, and the id it seats.
pub(crate) fn arrival_events(
    engine: &Engine,
    departure: &Event,
    cause: &EventId,
) -> Result<(PersonaId, Vec<room_core::event::NewEvent>), EngineError> {
    let EventKind::PersonaDeparted(d) = &departure.body else {
        return Err(EngineError::Cast(format!(
            "{} is not a departure",
            departure.id
        )));
    };
    let Some(from) = room_of(departure) else {
        return Err(EngineError::Cast(format!(
            "departure {} has no room",
            departure.id
        )));
    };
    let id = arrival_id(engine, &d.persona_id)?;
    let (row, version, genes, tools, memories, embedded) = {
        let store = engine.store.lock();
        let row = store.persona_row(&from, &d.persona_id)?;
        let version = store.current_version(&from, &d.persona_id)?;
        let (Some(row), Some(version)) = (row, version) else {
            return Err(EngineError::UnknownPersona(d.persona_id.clone()));
        };
        let genes = store.persona_genotype(&from, &d.persona_id)?;
        // Its effective tools: born with, then granted, each once.
        let mut tools = row.tools_allowed.clone();
        for (who, granted) in store.tools_granted(&from)? {
            if who != d.persona_id {
                continue;
            }
            for t in granted {
                if !tools.contains(&t) {
                    tools.push(t);
                }
            }
        }
        let quarantined = store.quarantined(&from)?;
        let memories: Vec<_> = store
            .memories_for(&from, &d.persona_id)?
            .into_iter()
            .filter(|m| !quarantined.contains(&m.memory_id))
            .collect();
        let ids: BTreeSet<&MemoryId> = memories.iter().map(|m| &m.memory_id).collect();
        let embedded: Vec<MemoryEmbedded> = store
            .society_events(&["memory.embedded"], Some(&from))?
            .into_iter()
            .filter_map(|e| match e.body {
                EventKind::MemoryEmbedded(m) if ids.contains(&m.memory_id) => Some(m),
                _ => None,
            })
            .collect();
        (row, version, genes, tools, memories, embedded)
    };
    let actor = || Actor::system(ACTOR);
    let (genotype, expressed) = match genes {
        Some(g) => (Some(g.genotype), Some(g.expressed)),
        None => (None, None),
    };
    let arrived = engine
        .event_now(
            actor(),
            EventKind::PersonaArrived(PersonaArrived {
                move_id: d.move_id.clone(),
                persona_id: id.clone(),
                from_room: from.clone(),
                from_persona_id: d.persona_id.clone(),
                name: row.name.clone(),
                birth_kind: row.birth_kind,
                // Its parents live (or lived) in another room.
                parents: row
                    .parents
                    .iter()
                    .map(|p| foreign(&from, &engine.room_id, p))
                    .collect(),
                generation: row.generation,
                tools_allowed: tools,
                model: row.model.clone(),
                model_origin: row.model_origin.clone(),
                genotype,
                expressed,
                coins: d.coins,
                reason: d.reason,
            }),
        )
        .caused_by(cause.clone());
    let by_arrival = arrived.id.clone();
    let mut events = vec![arrived];
    events.push(
        engine
            .event_now(
                actor(),
                EventKind::PersonaVersioned(PersonaVersioned {
                    persona_id: id.clone(),
                    version: 1,
                    philosophy: version.philosophy.clone(),
                    provenance: Provenance {
                        by: By {
                            kind: ByKind::System,
                            id: ACTOR.to_owned(),
                            via: "arrival".to_owned(),
                        },
                        reason: format!("arrived from {from}"),
                        evidence: vec![
                            d.move_id.clone(),
                            format!("{from}/{} v{}", d.persona_id, version.version),
                        ],
                    },
                    mutation: Mutation::None,
                    prev_version: None,
                    diff: String::new(),
                }),
            )
            .caused_by(by_arrival.clone()),
    );
    events.push(
        engine
            .event_now(
                Actor::system("chair"),
                EventKind::PersonaSeated(PersonaSeated {
                    persona_id: id.clone(),
                    version: 1,
                    reason: SEATED_ARRIVED.to_owned(),
                }),
            )
            .caused_by(by_arrival.clone()),
    );
    let finite = |x: Option<f64>| x.and_then(|v| Finite::new(v).ok());
    for m in &memories {
        let copy = MemoryId::new(engine.ids().next_id(prefix::MEMORY));
        events.push(
            engine
                .event_now(
                    actor(),
                    EventKind::MemoryWritten(MemoryWritten {
                        memory_id: copy.clone(),
                        persona_id: id.clone(),
                        kind: m.kind,
                        text: m.text.clone(),
                        importance: m.importance,
                        day: engine.day,
                        links: vec![m.memory_id.to_string()],
                        source_ids: vec![],
                        evidence: vec![],
                        about_persona_id: m
                            .about_persona_id
                            .as_ref()
                            .map(|a| foreign(&from, &engine.room_id, a)),
                        respect: finite(m.respect),
                        warmth: finite(m.warmth),
                    }),
                )
                .caused_by(by_arrival.clone()),
        );
        for v in embedded.iter().filter(|v| v.memory_id == m.memory_id) {
            events.push(
                engine
                    .event_now(
                        actor(),
                        EventKind::MemoryEmbedded(MemoryEmbedded {
                            memory_id: copy.clone(),
                            model: v.model.clone(),
                            vector: v.vector.clone(),
                        }),
                    )
                    .caused_by(by_arrival.clone()),
            );
        }
    }
    Ok((id, events))
}

/// R13: one birth per departure of today with no birth caused by it yet,
/// caused by the departure, while anyone lives here and (v4 Task 5, V4)
/// fewer than the `population` rule live (a child needs two
/// parents and falls through to a clone or an immigrant). A departure no
/// birth could replace is not tried again.
pub async fn refill(engine: &mut Engine) -> Result<(), EngineError> {
    if !engine.society.neighbours {
        return Ok(());
    }
    let me = engine.room_id.clone();
    let today: Vec<EventId> = departures(engine, Some(&me))?
        .into_iter()
        // v4 Task 4: a merged room ends; its departures are not refilled.
        .filter(|e| {
            matches!(&e.body, EventKind::PersonaDeparted(d)
                if d.day == engine.day && d.reason != DepartReason::Merged)
        })
        .map(|e| e.id)
        .collect();
    if today.is_empty() {
        return Ok(());
    }
    let replaced: BTreeSet<EventId> = engine
        .store
        .lock()
        .society_events(&["persona.born"], Some(&me))?
        .into_iter()
        .filter_map(|e| e.caused_by)
        .collect();
    for cause in today {
        if replaced.contains(&cause) {
            continue;
        }
        let living = engine.store.lock().living_personas(&me)?.len();
        if living == 0 {
            return Ok(());
        }
        // v4 Task 5 (ruling V4): births only while living < `population`.
        let population: u32 = crate::rules::get(&engine.store.lock(), &me, "population")?;
        if living >= usize::try_from(population).unwrap_or(usize::MAX) {
            return Ok(());
        }
        crate::birth::one(engine, Some(cause)).await?;
    }
    Ok(())
}

/// The letters of petitions to this room `persona` has not been shown:
/// filed after the start of its last beat before `before` (or, before it
/// has had one, after it was seated), and before `before`.
pub(crate) fn letter_lines(
    engine: &Engine,
    persona: &PersonaId,
    before: i64,
) -> Result<Vec<LetterLine>, EngineError> {
    if !engine.society.neighbours {
        return Ok(vec![]);
    }
    let from = {
        let store = engine.store.lock();
        match store.last_beat_of(&engine.room_id, persona, before)? {
            Some((d, r)) => store.round_first_seq(&engine.room_id, d, r)?,
            None => store.persona_seq(&engine.room_id, persona)?,
        }
        .unwrap_or(before)
    };
    Ok(petitions(engine, Some(&engine.room_id))?
        .into_iter()
        .filter(|p| {
            let seq = i64::try_from(p.seq).unwrap_or(i64::MAX);
            seq >= from && seq < before
        })
        .map(|p| LetterLine {
            petition_id: p.filed.petition_id,
            name: p.filed.name,
            from_room: p.filed.from_room,
            letter: p.filed.letter,
        })
        .collect())
}

// v3 Task 8 (Task 7 follow-up c). Ways `foreign` can fail: a plain id of
// the home not qualified (it would name a host resident); an id already
// qualified with a third room qualified twice; an id qualified with the
// room the persona arrives in left qualified (it names a resident here).
#[cfg(test)]
mod tests {
    use super::foreign;
    use room_core::id::{PersonaId, RoomId};

    #[test]
    fn foreign_qualifies_only_what_is_foreign_here() {
        let (from, here) = (RoomId::new("room_1"), RoomId::new("room_2"));
        let f = |id: &str| foreign(&from, &here, &PersonaId::new(id)).to_string();
        assert_eq!(f("skeptic"), "skeptic@room_1");
        assert_eq!(f("cfo@room_3"), "cfo@room_3");
        assert_eq!(f("cfo@room_2"), "cfo");
    }
}
