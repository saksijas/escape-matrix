//! The intervention window (design §5.6; v0 Task 11).
//!
//! With `world.pause_every_days = k > 0`, after every k-th day the room
//! records `room.paused { reason: "intervention_window" }` (`system/engine`,
//! envelope day = the day that ended) and [`crate::engine::Engine::run`]
//! returns `Paused`. The pause's id is that event's id: every later event
//! about it is `caused_by` it. It ends one of two ways:
//! - `room resume` ([`crate::engine::Engine::resume`]) inside
//!   `pause_timeout_hours`: `room.resumed`, caused by the pause;
//! - the timeout passes with no answer: `human.silent { waited_hours }`
//!   (caused by the pause) then `room.resumed` (caused by the silence).
//!   Silence is data, not consent: the record says so, and nothing else
//!   changes. The timeout is read from the clock against the pause's `ts`
//!   whenever the room is asked to run or resume, so it needs no timer
//!   and survives a restart.
//!
//! The pause is recorded in the log, not in memory, so a crash between
//! `day.ended` and the pause still pauses: the gate runs again at the start
//! of the next day.

use room_core::config::OuterConfig;
use room_core::event::{Actor, Event};
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{EventKind, HumanSilent, RoomPaused, RoomResumed};
use room_store::{PauseRow, Store, StoreError, resumed_after};

use crate::engine::{Engine, EngineError};
use crate::search::HOUR_MS;

/// `room.paused.reason` of the intervention window.
pub const INTERVENTION_REASON: &str = "intervention_window";

/// The day whose end opens a window, if the engine (on the day after it)
/// is past one: `day − 1` when it is a multiple of `pause_every_days`.
fn due_day(engine: &Engine) -> Option<u32> {
    let k = engine.knobs.world.pause_every_days;
    let d = engine.day.checked_sub(1)?;
    (k > 0 && d > 0 && d % k == 0).then_some(d)
}

/// Whole hours waited when the pause has outlived `pause_timeout_hours`.
fn timed_out(engine: &Engine, pause: &PauseRow) -> Result<Option<u32>, EngineError> {
    timed_out_at(
        &engine.store.lock(),
        pause,
        engine.knobs.world.pause_timeout_hours,
    )
}

// v0 Task 12: an unreadable pause time is corruption (it used to read as
// "not timed out", which would hold the room forever).
pub(crate) fn timed_out_at(
    store: &Store,
    pause: &PauseRow,
    timeout_hours: u32,
) -> Result<Option<u32>, EngineError> {
    let started = room_core::time::Timestamp::parse_rfc3339(&pause.ts).map_err(|e| {
        StoreError::Corrupt(format!(
            "room.paused at an unreadable time {:?}: {e}",
            pause.ts
        ))
    })?;
    let waited = store.clock().now().unix_millis() - started.unix_millis();
    let limit = i64::from(timeout_hours) * HOUR_MS;
    Ok((waited >= limit).then(|| u32::try_from(waited / HOUR_MS).unwrap_or(u32::MAX)))
}

/// `human.silent` (`system/engine`) then `room.resumed` (`resumer`), one
/// transaction, written only if nothing resumed the room after the pause
/// meanwhile (fix round 1: checked inside the transaction, so a waiting
/// process and an operator `room resume` never both close one window).
/// `false` when someone else already did.
fn record_silence(
    engine: &mut Engine,
    pause: &PauseRow,
    waited_hours: u32,
    reason_prefix: &str,
    resumer: Actor,
    caps_in_force: Option<serde_json::Value>,
) -> Result<bool, EngineError> {
    let day = pause.day.unwrap_or(engine.day);
    let silent = engine
        .event(
            Actor::system("engine"),
            EventKind::HumanSilent(HumanSilent { waited_hours }),
        )
        .day(day)
        .caused_by(pause.event_id.clone());
    let reason = format!(
        "{reason_prefix}the intervention window after day {day} timed out after {waited_hours} h \
         with no answer; silence is data, not consent"
    );
    let resumed = engine
        .event_now(
            resumer,
            EventKind::RoomResumed(RoomResumed {
                reason,
                caps_in_force,
            }),
        )
        .caused_by(silent.id.clone());
    let room = engine.room_id.clone();
    let seq = pause.seq;
    let written = engine.store.lock().append_all_if(
        |c| Ok(!resumed_after(c, &room, seq)?),
        vec![silent, resumed],
    )?;
    Ok(written.is_some())
}

/// The gate before and after every day. `true` = the room is paused: a
/// window opened now (`room.paused` recorded) or is still open. A window
/// past its timeout is closed as silence and the room goes on.
pub(crate) fn gate(engine: &mut Engine) -> Result<bool, EngineError> {
    let Some(day) = due_day(engine) else {
        return Ok(false);
    };
    let fetched = engine
        .store
        .lock()
        .last_pause(&engine.room_id, INTERVENTION_REASON)?;
    match fetched {
        Some(p) if p.day == Some(day) => {
            if p.resumed {
                return Ok(false);
            }
            match timed_out(engine, &p)? {
                Some(hours) => {
                    // Written, or someone resumed it meanwhile: either way
                    // the window is closed.
                    record_silence(engine, &p, hours, "", Actor::system("engine"), None)?;
                    Ok(false)
                }
                None => Ok(true),
            }
        }
        _ => {
            let paused = engine
                .event(
                    Actor::system("engine"),
                    EventKind::RoomPaused(RoomPaused {
                        reason: INTERVENTION_REASON.to_owned(),
                    }),
                )
                .day(day);
            engine.append(paused)?;
            Ok(true)
        }
    }
}

/// `room resume` with an open window: `room.resumed { reason }` caused by
/// the pause, or, past the timeout, the silence first. `false` when no
/// window is open (the caller records its own `room.resumed`).
pub(crate) fn resume_window(
    engine: &mut Engine,
    reason: &str,
    caps_in_force: Option<serde_json::Value>,
) -> Result<bool, EngineError> {
    let Some(p) = engine
        .store
        .lock()
        .last_pause(&engine.room_id, INTERVENTION_REASON)?
        .filter(|p| !p.resumed)
    else {
        return Ok(false);
    };
    // Fix round 1: the operator resumes; the silence stays the system's.
    if let Some(hours) = timed_out(engine, &p)? {
        return record_silence(
            engine,
            &p,
            hours,
            &format!("{reason}; "),
            Actor::operator(),
            caps_in_force,
        );
    }
    let day = p.day.unwrap_or(engine.day);
    let body = EventKind::RoomResumed(RoomResumed {
        reason: format!("{reason}; the operator ended the intervention window after day {day}"),
        caps_in_force,
    });
    let resumed = engine
        .event_now(Actor::operator(), body)
        .caused_by(p.event_id);
    let room = engine.room_id.clone();
    let written = engine
        .store
        .lock()
        .append_all_if(|c| Ok(!resumed_after(c, &room, p.seq)?), vec![resumed])?;
    Ok(written.is_some())
}

// v0 Task 12 (ruling D18): the long-running process waits through a window.

/// How often the running `room` process re-reads the log while an
/// intervention window holds the room (real clock; tests poll a fake one).
pub const POLL_SECONDS: u64 = 2;

/// `room resume` while another process runs the room and waits in an open
/// window (D18): one `room.resumed` caused by the pause, the operator's
/// answer, recorded from this connection alone; the waiting process sees
/// it on its next poll and goes on. Past the room's `pause_timeout_hours`
/// the silence is recorded first, as the waiting process would have done.
/// Refused ([`EngineError::NoWindow`]), writing nothing, when no window is
/// open.
pub fn end_window(store: &mut Store, room: &RoomId) -> Result<Event, EngineError> {
    let Some(row) = store.room_row(room)? else {
        return Err(EngineError::NoRoom(room.clone()));
    };
    let cfg: OuterConfig =
        serde_json::from_value(row.config).map_err(|e| EngineError::Snapshot(e.to_string()))?;
    let Some(p) = store
        .last_pause(room, INTERVENTION_REASON)?
        .filter(|p| !p.resumed)
    else {
        return Err(EngineError::NoWindow(room.clone()));
    };
    let day = p.day.unwrap_or(1);
    let session = SessionId::new(room.as_str());
    // The room is on the day after the one whose end opened the window.
    let next = day + 1;
    let reason = "resumed by the operator while the room process waited";
    let mut batch = vec![];
    let cause = match timed_out_at(store, &p, cfg.knobs.world.pause_timeout_hours)? {
        Some(waited_hours) => {
            let silent = store
                .new_event(
                    Actor::system("engine"),
                    EventKind::HumanSilent(HumanSilent { waited_hours }),
                )
                .session(session.clone())
                .day(day)
                .caused_by(p.event_id.clone());
            let id = silent.id.clone();
            batch.push(silent);
            (
                id,
                format!(
                    "{reason}; the intervention window after day {day} timed out after \
                     {waited_hours} h with no answer; silence is data, not consent"
                ),
            )
        }
        None => (
            p.event_id.clone(),
            format!("{reason}; the operator ended the intervention window after day {day}"),
        ),
    };
    // Fix round 1: the operator's act, by the operator; written only if
    // the waiting process did not close the window in the same instant.
    let resumed = store
        .new_event(
            Actor::operator(),
            EventKind::RoomResumed(RoomResumed {
                reason: cause.1,
                caps_in_force: None,
            }),
        )
        .session(session)
        .day(next)
        .caused_by(cause.0);
    batch.push(resumed);
    let seq = p.seq;
    let written = store.append_all_if(|c| Ok(!resumed_after(c, room, seq)?), batch)?;
    match written.and_then(|mut w| w.pop()) {
        Some(e) => Ok(e),
        None => Err(EngineError::NoWindow(room.clone())),
    }
}
