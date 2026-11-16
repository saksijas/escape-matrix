//! Mustafa's decisions on queued actions (design §5.1, §5.5; v0 Task 11):
//! `room approve|deny|reply <action>`.
//!
//! These are the only functions that change an action's state or answer
//! it. They take a [`Store`] and no persona, engine or actor: every event
//! is written by `Actor::operator()`, and the store refuses `action.approved
//! / denied`, `human.replied` and `from_human` memories from anyone else.
//! Nothing a persona can reach (the gateway, the turn, the tick) calls
//! them; only the CLI does (plan Task 12).
//!
//! `reply` records the text once as `human.replied { action_id, persona_id,
//! text, memory_id }` and lands it as the requester's `from_human` memory
//! (importance [`REPLY_IMPORTANCE`]), caused by the reply, in one
//! transaction. It does not also write `action.replied`: that would record
//! the same text twice (Task 1 review; the kind stays reserved for a reply
//! sent over the action's own channel, v1 email). A reply does not change
//! the action's state; an action may be answered at any state, more than
//! once, but not for a retired requester (nobody would read it).
//!
//! Reply reaches requester (2026-11-07): the memory alone was not enough
//! (retrieval could rank it out), so the reply is also shown once in the
//! requester's next called turn ([`crate::turn`], `human.shown`).
//!
//! Operator broadcast (2026-11-07): `say` records `operator.said { text }`
//! and one `from_human` memory per persona living then, caused by it, in
//! one transaction; each is shown once in that persona's next turn, like a
//! reply. A persona born later has no such memory, so never sees it.

use room_core::event::{Actor, Event};
use room_core::id::{ActionId, MemoryId, RoomId, SessionId, prefix};
use room_core::kinds::{EventKind, HumanReplied, MemoryKind, MemoryWritten, OperatorSaid};
use room_store::{Decision, Store};

use crate::engine::EngineError;

/// Importance of the operator's reply as the requester's memory.
pub const REPLY_IMPORTANCE: u8 = 9;

/// `room approve <action>`: `action.approved` (operator), caused by the
/// request. Refused unless the action is `awaiting_approval`.
pub fn approve(
    store: &mut Store,
    action_id: &ActionId,
    note: Option<String>,
) -> Result<Event, EngineError> {
    Ok(store.decide_action(action_id, Decision::Approve, note)?)
}

/// `room deny <action>`: `action.denied` (operator), caused by the request.
/// Refused unless the action is `awaiting_approval`.
pub fn deny(
    store: &mut Store,
    action_id: &ActionId,
    reason: Option<String>,
) -> Result<Event, EngineError> {
    Ok(store.decide_action(action_id, Decision::Deny, reason)?)
}

/// The day the room is on: the open day, the day after an ended one, or 1.
fn room_day(store: &Store, room: &RoomId) -> Result<u32, EngineError> {
    Ok(match store.last_day(room)? {
        None => 1,
        Some((d, true)) => d + 1,
        Some((d, false)) => d,
    })
}

/// `room reply <action> "<text>"`: `human.replied` then the requester's
/// `from_human` memory, both from the operator, in the room's current day.
/// Returns the memory id. Refused, writing nothing: no such action, blank
/// text, or a requester that is no longer living.
pub fn reply(store: &mut Store, action_id: &ActionId, text: &str) -> Result<MemoryId, EngineError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(EngineError::Action("a reply needs text".into()));
    }
    let Some(request) = store.action_request(action_id.as_str())? else {
        return Err(EngineError::Action(format!("no action {action_id}")));
    };
    let Some(session) = request.session_id.clone() else {
        return Err(EngineError::Action(format!(
            "action {action_id} belongs to no room"
        )));
    };
    let room = RoomId::new(session.clone());
    let persona = request.requested_by.clone();
    if store.living_persona(&room, &persona)?.is_none() {
        return Err(EngineError::Action(format!(
            "{persona} is retired; a reply to {action_id} would reach no one"
        )));
    }
    let day = room_day(store, &room)?;
    let memory_id = MemoryId::new(store.ids().next_id(prefix::MEMORY));
    let replied = store
        .new_event(
            Actor::operator(),
            EventKind::HumanReplied(HumanReplied {
                action_id: action_id.clone(),
                persona_id: persona.clone(),
                text: text.to_owned(),
                memory_id: memory_id.clone(),
            }),
        )
        .session(SessionId::new(session.clone()))
        .day(day)
        .caused_by(request.event_id.clone());
    let memory = store
        .new_event(
            Actor::operator(),
            EventKind::MemoryWritten(MemoryWritten {
                memory_id: memory_id.clone(),
                persona_id: persona,
                kind: MemoryKind::FromHuman,
                text: text.to_owned(),
                importance: REPLY_IMPORTANCE,
                day,
                links: vec![action_id.as_str().to_owned()],
                source_ids: vec![],
                evidence: vec![],
                about_persona_id: None,
                respect: None, // v1 Task 6
                warmth: None,
            }),
        )
        .session(SessionId::new(session))
        .day(day)
        .caused_by(replied.id.clone());
    store.append_all(vec![replied, memory])?;
    Ok(memory_id)
}

// Operator broadcast (2026-11-07)
/// `room say --room-id <id> "<text>"`: `operator.said` then a `from_human`
/// memory (importance [`REPLY_IMPORTANCE`], the room's current day) for
/// every persona living now, all from the operator, in one transaction.
/// Safe beside a running `room run` (one append, like `reply`). Returns
/// the memory ids in seating order. Refused, writing nothing: blank text,
/// no such room, an ended room, or nobody living.
pub fn say(store: &mut Store, room: &RoomId, text: &str) -> Result<Vec<MemoryId>, EngineError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(EngineError::Action("a message needs text".into()));
    }
    if store.room_row(room)?.is_none() {
        return Err(EngineError::NoRoom(room.clone()));
    }
    if store.room_ended(room)? {
        return Err(EngineError::Action(format!(
            "{room} has ended; a message would reach no one"
        )));
    }
    let living = store.living_personas(room)?;
    if living.is_empty() {
        return Err(EngineError::Action(format!(
            "nobody lives in {room}; a message would reach no one"
        )));
    }
    let day = room_day(store, room)?;
    let session = SessionId::new(room.as_str());
    let said = store
        .new_event(
            Actor::operator(),
            EventKind::OperatorSaid(OperatorSaid {
                text: text.to_owned(),
            }),
        )
        .session(session.clone())
        .day(day);
    let mut batch = vec![];
    let mut ids = vec![];
    for p in living {
        let memory_id = MemoryId::new(store.ids().next_id(prefix::MEMORY));
        ids.push(memory_id.clone());
        batch.push(
            store
                .new_event(
                    Actor::operator(),
                    EventKind::MemoryWritten(MemoryWritten {
                        memory_id,
                        persona_id: p.persona_id,
                        kind: MemoryKind::FromHuman,
                        text: text.to_owned(),
                        importance: REPLY_IMPORTANCE,
                        day,
                        links: vec![said.id.to_string()],
                        source_ids: vec![],
                        evidence: vec![],
                        about_persona_id: None,
                        respect: None,
                        warmth: None,
                    }),
                )
                .session(session.clone())
                .day(day)
                .caused_by(said.id.clone()),
        );
    }
    batch.insert(0, said);
    store.append_all(batch)?;
    Ok(ids)
}

// v0 Task 12
/// `room nudge "<text>"`: the one starter nudge (design §5.1), for a room
/// set up with `room start --days 0` and not yet run. Same events as
/// `room start --nudge`: `human.nudged { text, memory_id }` then the
/// Moderator's `from_human` memory (importance
/// [`crate::engine::NUDGE_IMPORTANCE`], day 0, caused by the nudge), both
/// from the operator, in one transaction. Refused, writing nothing: blank
/// text, no such room, day 1 already started, or a nudge already recorded.
pub fn nudge(store: &mut Store, room: &RoomId, text: &str) -> Result<MemoryId, EngineError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(EngineError::Action("a nudge needs text".into()));
    }
    if store.room_row(room)?.is_none() {
        return Err(EngineError::NoRoom(room.clone()));
    }
    if store.last_day(room)?.is_some() {
        return Err(EngineError::Action(
            "the room has already started day 1; a nudge is only for before day 1".into(),
        ));
    }
    let nudged: bool = store
        .conn()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE session_id = ?1 AND kind = 'human.nudged')",
            [room.as_str()],
            |r| r.get(0),
        )
        .map_err(room_store::StoreError::from)?;
    if nudged {
        return Err(EngineError::Action(
            "the room already has its starter nudge; there is only one".into(),
        ));
    }
    let moderator = room_core::id::PersonaId::new(crate::personas::MODERATOR_ID);
    if store.living_persona(room, &moderator)?.is_none() {
        return Err(EngineError::UnknownPersona(moderator));
    }
    let session = SessionId::new(room.as_str());
    let memory_id = MemoryId::new(store.ids().next_id(prefix::MEMORY));
    let nudged = store
        .new_event(
            Actor::operator(),
            EventKind::HumanNudged(room_core::kinds::HumanNudged {
                text: text.to_owned(),
                memory_id: memory_id.clone(),
            }),
        )
        .session(session.clone());
    let memory = store
        .new_event(
            Actor::operator(),
            EventKind::MemoryWritten(MemoryWritten {
                memory_id: memory_id.clone(),
                persona_id: moderator,
                kind: MemoryKind::FromHuman,
                text: text.to_owned(),
                importance: crate::engine::NUDGE_IMPORTANCE,
                day: 0,
                links: vec![],
                source_ids: vec![],
                evidence: vec![],
                about_persona_id: None,
                respect: None, // v1 Task 6
                warmth: None,
            }),
        )
        .session(session)
        .caused_by(nudged.id.clone());
    store.append_all(vec![nudged, memory])?;
    Ok(memory_id)
}

// v0 Task 12 fix round 1 (ruling D20)
/// `room resume` after `room stop-all`: the operator releases the kill
/// switch. Records `room.resumed { reason: "the operator released stop-all
/// …" }` from the operator first (in the room's current day), then removes
/// the kill file. Only this operator command and `room start` ever clear
/// it; nothing a persona or the room process can reach calls either.
/// Refused, writing nothing, when the switch is not pulled. (Reuses
/// `room.resumed` instead of a new kind: event kinds are exactly design
/// §5.8. Like any `room.resumed`, it also ends an intervention window that
/// was open when the switch was pulled.)
///
/// v1 Task 3 fix round 1 (R11): the kill file is one switch for every room,
/// so the release is one operator act recorded in `room` and in every other
/// room stop-all holds ([`release_stop_all_rooms`]). Returns `room`'s
/// release.
pub fn release_stop_all(
    store: &mut Store,
    room: &RoomId,
    kill: &room_tools::KillSwitch,
) -> Result<Event, EngineError> {
    let events = release_stop_all_rooms(store, kill, Some(room), None)?;
    events
        .into_iter()
        .rev()
        .find(|e| e.session_id.as_ref().map(|s| s.as_str()) == Some(room.as_str()))
        .ok_or_else(|| EngineError::Action("the release wrote nothing".into()))
}

// v1 Task 3 fix round 1 (R11)
/// How every operator release of stop-all begins (`room.resumed.reason`).
pub const RELEASE_REASON_PREFIX: &str = "the operator released stop-all";

/// The rooms stop-all holds: not ended, and their log has a `kill.pulled`
/// with no operator release after it. In start order.
pub fn rooms_held_by_stop_all(store: &Store) -> Result<Vec<RoomId>, EngineError> {
    let mut held = vec![];
    for room in store.room_ids()? {
        if store.room_ended(&room)? {
            continue;
        }
        let last = |sql: &str| -> Result<i64, EngineError> {
            Ok(store
                .conn()
                .query_row(sql, [room.as_str()], |r| r.get::<_, Option<i64>>(0))
                .map_err(room_store::StoreError::from)?
                .unwrap_or(0))
        };
        let pulled =
            last("SELECT MAX(seq) FROM events WHERE session_id = ?1 AND kind = 'kill.pulled'")?;
        let released = last(&format!(
            "SELECT MAX(seq) FROM events WHERE session_id = ?1 AND kind = 'room.resumed' \
             AND json_extract(json, '$.actor.kind') = 'operator' \
             AND json_extract(json, '$.payload.reason') LIKE '{RELEASE_REASON_PREFIX}%'"
        ))?;
        if pulled > released {
            held.push(room);
        }
    }
    Ok(held)
}

/// R11: releasing stop-all is one operator act. Records the release
/// (`room.resumed` from the operator, after a `human.silent` for a window
/// that timed out meanwhile, as [`release_stop_all`] always did) in every
/// room stop-all holds ([`rooms_held_by_stop_all`]) and in `also`, all in
/// one transaction, then removes the kill file. `via` names the command in
/// the reason when it is not `room resume` (e.g. `room start`). With no
/// room to record in (a DB without rooms), the file is only removed.
/// Refused, writing nothing, when the switch is not pulled.
pub fn release_stop_all_rooms(
    store: &mut Store,
    kill: &room_tools::KillSwitch,
    also: Option<&RoomId>,
    via: Option<&str>,
) -> Result<Vec<Event>, EngineError> {
    if !kill.is_pulled() {
        return Err(EngineError::Action("the kill switch is not pulled".into()));
    }
    let mut rooms = rooms_held_by_stop_all(store)?;
    if let Some(r) = also
        && !rooms.contains(r)
    {
        rooms.push(r.clone());
    }
    let mut batch = vec![];
    for room in &rooms {
        batch.extend(release_batch(store, room, kill, via)?);
    }
    let events = if batch.is_empty() {
        vec![]
    } else {
        store.append_all(batch)?
    };
    kill.clear_for_start().map_err(|e| {
        EngineError::Action(format!(
            "release recorded ({} event(s)), but the kill file {} could not be removed: {e}",
            events.len(),
            kill.path().display()
        ))
    })?;
    Ok(events
        .into_iter()
        .filter(|e| matches!(e.body, EventKind::RoomResumed(_)))
        .collect())
}

/// One room's release events (not yet appended).
fn release_batch(
    store: &Store,
    room: &RoomId,
    kill: &room_tools::KillSwitch,
    via: Option<&str>,
) -> Result<Vec<room_core::event::NewEvent>, EngineError> {
    let day = room_day(store, room)?;
    let session = SessionId::new(room.as_str());
    let mut reason = format!(
        "{RELEASE_REASON_PREFIX}: the kill file {} is removed and the room continues",
        kill.path().display()
    );
    if let Some(via) = via {
        reason = format!("{reason} ({via})");
    }
    // v0 Task 14 (carried from Task 12's review): this `room.resumed` ends
    // an intervention window that was open when stop-all was pulled; past
    // its timeout the silence is recorded first, so it is not lost.
    let mut batch = vec![];
    let mut cause = None;
    if let Some(p) = store
        .last_pause(room, crate::human::INTERVENTION_REASON)?
        .filter(|p| !p.resumed)
    {
        let Some(row) = store.room_row(room)? else {
            return Err(EngineError::NoRoom(room.clone()));
        };
        let cfg: room_core::config::OuterConfig =
            serde_json::from_value(row.config).map_err(|e| EngineError::Snapshot(e.to_string()))?;
        if let Some(waited_hours) =
            crate::human::timed_out_at(store, &p, cfg.knobs.world.pause_timeout_hours)?
        {
            let pause_day = p.day.unwrap_or(day);
            let silent = store
                .new_event(
                    Actor::system("engine"),
                    EventKind::HumanSilent(room_core::kinds::HumanSilent { waited_hours }),
                )
                .session(session.clone())
                .day(pause_day)
                .caused_by(p.event_id.clone());
            cause = Some(silent.id.clone());
            batch.push(silent);
            reason = format!(
                "{reason}; the intervention window after day {pause_day} timed out after \
                 {waited_hours} h with no answer; silence is data, not consent"
            );
        }
    }
    let mut resumed = store
        .new_event(
            Actor::operator(),
            EventKind::RoomResumed(room_core::kinds::RoomResumed {
                reason,
                caps_in_force: None,
            }),
        )
        .session(session)
        .day(day);
    if let Some(c) = cause {
        resumed = resumed.caused_by(c);
    }
    batch.push(resumed);
    Ok(batch)
}

// retire-room
/// `room retire`: the operator ends one room for good. Appends
/// `room.ended {reason: retired, days, note}` (operator) to that room's log
/// and nothing else; the room never runs again and frees its `room_cap`
/// slot. `days` is the room's days ended, as `Engine::record_ended` counts.
/// One append; the CLI holds the room lock around it (a running `room run`
/// could otherwise still append to the room). Refused, writing nothing: no
/// such room, a room that has already ended, a blank reason, and (v4 final
/// review) a room with an agreed merge not carried out yet or one whose
/// execution has started ([`crate::merge::retire_refusal`]).
pub fn retire(
    store: &mut Store,
    room: &RoomId,
    reason: &str,
) -> Result<room_core::event::Event, EngineError> {
    if store.room_row(room)?.is_none() {
        return Err(EngineError::NoRoom(room.clone()));
    }
    if store.room_ended(room)? {
        return Err(EngineError::Action(format!("{room} has already ended")));
    }
    // v4 final review: not while a merge of this room is agreed or under way.
    if let Some(refusal) = crate::merge::retire_refusal(store, room)? {
        return Err(EngineError::Action(refusal));
    }
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(EngineError::Action(
            "retiring a room needs a --reason".into(),
        ));
    }
    let days = match store.last_day(room)? {
        None => 0,
        Some((d, true)) => d,
        Some((d, false)) => d - 1,
    };
    let new = store
        .new_event(
            Actor::operator(),
            EventKind::RoomEnded(room_core::kinds::RoomEnded {
                reason: room_core::kinds::StopReason::Retired,
                days,
                note: Some(reason.to_owned()),
            }),
        )
        .session(SessionId::new(room.as_str()));
    Ok(store.append(new)?)
}
