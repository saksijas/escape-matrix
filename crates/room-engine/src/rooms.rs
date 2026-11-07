//! v1 Task 3 (design v1 §5.1, D24, D34): several rooms in one process.
//!
//! `room run` first [`plan_rooms`]: every room the store holds continues
//! (an ended one is reported, never run), and missing rooms start, up to
//! `world.room_cap`, as `room_<n>` unless the operator names them. It then
//! builds one [`Engine`] per room over one store, one
//! [`room_llm::BudgetGate`] (from the outer room.toml), one router and one
//! kill switch ([`Engine::start_with_gate`], [`Engine::resume_with_gate`]),
//! and [`run_rooms`] runs each engine as its own tokio task.
//!
//! A room's task ends on its own: at the `--days` limit, when it collapses
//! (`room.ended` is recorded at once), when it is parked at a budget wall
//! no wait can free, or at the kill switch; the other rooms go on. A room
//! that fails (an error or a panic) records `room.paused "failed: …"` and
//! halts every other room at its next turn boundary (fix round 1, R12:
//! fail fast, so the supervisor restarts them all). [`run_rooms`] returns
//! once every room's task has ended, and [`verdict`] picks the process's
//! ending from the rooms' endings.
//!
//! Scheduling: the tasks share one thread (a `LocalSet`), so they
//! interleave at every `.await` (a provider call, a wait) and between
//! days (each task yields after each day). Every append goes through the
//! one store, so events keep one global `seq` order; with the mock
//! provider and the fake clock the interleaving is deterministic.

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::Arc;

use room_core::event::Actor;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{EventKind, RoomPaused, StopReason};
use room_store::Store;

use crate::day::{DayOutcome, Wait};
use crate::engine::{Engine, EngineError, FAILED_REASON_PREFIX, Halt};

/// What `room run` does with one room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// A new room in slot `index` (1-based); its rng seed is
    /// [`crate::personas::room_rng_seed`]`(base, index)`.
    Start { room: RoomId, index: u32 },
    /// A room the store holds: continued (`Resumer::Restart`).
    Continue(RoomId),
    /// A room that recorded `room.ended`: never run again.
    Ended { room: RoomId },
}

impl Plan {
    pub fn room(&self) -> &RoomId {
        match self {
            Plan::Start { room, .. } | Plan::Continue(room) | Plan::Ended { room } => room,
        }
    }
}

/// The rooms one `room run` runs, in order. Reads only.
///
/// - `named` empty: every room the store holds (in start order), then new
///   rooms until the plan holds `cap` rooms. A new room's slot is the
///   number of rooms before it plus one, and its id the first free
///   `room_<n>` with `n` ≥ its slot. An ended room keeps its slot (it
///   counts towards `cap`, as D4 counts it). A store holding more than
///   `cap` rooms (the cap was lowered) continues all of them and starts
///   none.
/// - `named` given: exactly those rooms (duplicates once), continuing the
///   ones the store holds and starting the others; refused with
///   [`EngineError::TooManyRooms`] when the new ones would take the store
///   past `cap`.
pub fn plan_rooms(store: &Store, cap: u32, named: &[RoomId]) -> Result<Vec<Plan>, EngineError> {
    plan_rooms_for(store, cap, named, false)
}

// v3 Task 6 (R14)
/// [`plan_rooms`], with `no_fill` (`[society] neighbours`): unnamed, a
/// store that already holds a room only continues it.
pub fn plan_rooms_for(
    store: &Store,
    cap: u32,
    named: &[RoomId],
    no_fill: bool,
) -> Result<Vec<Plan>, EngineError> {
    let held = store.room_ids()?;
    let cap_n = usize::try_from(cap).unwrap_or(usize::MAX);
    let existing = |room: &RoomId| -> Result<Plan, EngineError> {
        Ok(if store.room_ended(room)? {
            Plan::Ended { room: room.clone() }
        } else {
            Plan::Continue(room.clone())
        })
    };
    if !named.is_empty() {
        let mut seen = BTreeSet::new();
        let mut plan = vec![];
        let mut slot = held.len();
        for room in named {
            if !seen.insert(room.clone()) {
                continue;
            }
            if held.contains(room) {
                plan.push(existing(room)?);
            } else {
                slot += 1;
                plan.push(Plan::Start {
                    room: room.clone(),
                    index: u32::try_from(slot).unwrap_or(u32::MAX),
                });
            }
        }
        // v3 Task 6: a room that ended empty frees its slot.
        let used = store.slot_rooms()?;
        let new = slot - held.len();
        if used + new > cap_n.max(used) {
            return Err(EngineError::TooManyRooms {
                cap,
                held: used,
                new,
            });
        }
        return Ok(plan);
    }
    let mut plan = held.iter().map(existing).collect::<Result<Vec<_>, _>>()?;
    // v3 Task 6 (R14): a held store is only continued; the free slots are
    // for founding.
    if no_fill && !held.is_empty() {
        return Ok(plan);
    }
    let mut taken: BTreeSet<String> = held.iter().map(|r| r.as_str().to_owned()).collect();
    while plan.len() < cap_n {
        let slot = plan.len() + 1;
        let mut n = slot;
        while taken.contains(&format!("room_{n}")) {
            n += 1;
        }
        let id = format!("room_{n}");
        taken.insert(id.clone());
        plan.push(Plan::Start {
            room: RoomId::new(id),
            index: u32::try_from(slot).unwrap_or(u32::MAX),
        });
    }
    Ok(plan)
}

/// How one room's task ended.
pub struct RoomEnd {
    pub room_id: RoomId,
    /// The engine, back from its task (the CLI reads its day, its wall);
    /// `None` when the task panicked.
    pub engine: Option<Engine>,
    /// `Completed`: its `--days` limit; `Collapsed`: `room.ended` was
    /// recorded; `Killed`: stop-all; `Paused`: parked at a wall no wait can
    /// free ([`Engine::parked`]), or halted because another room failed
    /// ([`Engine::is_halted`]); `Err`: it failed (fix round 1, R12:
    /// `room.paused "failed: …"` is recorded and every other room halts).
    pub outcome: Result<DayOutcome, EngineError>,
}

/// One room's ending, as [`verdict`] weighs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The `--days` limit: the room is alive.
    Completed,
    /// Collapsed in this run, or ended before it: final.
    Collapsed,
    /// Stop-all.
    Killed,
    /// Parked at a budget wall no wait can free; the operator raises the
    /// cap and runs `room resume`.
    Parked,
    /// An error (a provider outage past the retry window, the store, …),
    /// or a panic.
    Failed,
    // v1 Task 3 fix round 1 (R12)
    /// Stopped at a turn boundary because another room failed.
    Halted,
    // v3 Task 7 (R13)
    /// Ended empty (`room.ended {reason: empty}`): final, and its slot is
    /// free. [`verdict`] weighs it as `Collapsed`.
    Emptied,
}

impl RoomEnd {
    pub fn stop(&self) -> Stop {
        match &self.outcome {
            Err(_) => Stop::Failed,
            Ok(_) if self.engine.as_ref().is_some_and(Engine::is_halted) => Stop::Halted,
            Ok(DayOutcome::Completed) => Stop::Completed,
            Ok(DayOutcome::Collapsed) => Stop::Collapsed,
            Ok(DayOutcome::Emptied) => Stop::Emptied, // v3 Task 7
            Ok(DayOutcome::Killed) => Stop::Killed,
            Ok(DayOutcome::Paused) => Stop::Parked,
        }
    }
}

/// The process's ending over its rooms' endings (`None`: no room). The
/// first rule that holds wins:
///
/// 1. any room `Killed` → `Killed`: stop-all holds every room down, and
///    nothing may restart around it;
/// 2. any room `Failed` (or `Halted` by one) → `Failed`: a restart may
///    fix it (and continues every room where it stopped);
/// 3. every room `Collapsed` (or, v3 Task 7, `Emptied`) → `Collapsed`:
///    nothing is left to run;
/// 4. any room `Parked` → `Parked`: no restart frees it, the operator must
///    raise the cap (the rooms not parked are collapsed or at `--days`);
/// 5. otherwise `Completed`: the `--days` limit (a collapsed room beside it
///    is final, the others are alive).
pub fn verdict(stops: impl IntoIterator<Item = Stop>) -> Option<Stop> {
    let stops: Vec<Stop> = stops.into_iter().collect();
    if stops.is_empty() {
        return None;
    }
    let any = |s: Stop| stops.contains(&s);
    Some(if any(Stop::Killed) {
        Stop::Killed
    } else if any(Stop::Failed) || any(Stop::Halted) {
        Stop::Failed
    } else if stops
        .iter()
        .all(|s| matches!(s, Stop::Collapsed | Stop::Emptied))
    {
        // v3 Task 7: an emptied room is final too.
        Stop::Collapsed
    } else if any(Stop::Parked) {
        Stop::Parked
    } else {
        Stop::Completed
    })
}

/// Runs every engine as its own tokio task on this thread (a `LocalSet`;
/// engines are not `Send`) until each has ended; returns their endings in
/// the engines' order. `max_days` limits each room's days from now
/// (ruling D19); `None` runs until stop-all, a park or collapse.
///
/// `wait(room, what)` is each room's [`Engine::run_attended`] wait (the CLI
/// sleeps real time; tests advance the fake clock). A collapsed room's
/// `room.ended` is recorded as soon as it collapses.
///
/// Fix round 1 (R12, fail fast): when a room's task fails (an error, or a
/// panic), `room.paused {reason: "failed: <error>"}` is recorded in its log
/// (keys scrubbed, when the store is usable) and every other room stops at
/// its next turn boundary or wait ([`Engine::check_halt`]), so the process
/// ends and its supervisor restarts every room.
pub async fn run_rooms<W, F>(
    mut engines: Vec<Engine>,
    max_days: Option<u32>,
    wait: W,
) -> Vec<RoomEnd>
where
    W: Fn(&RoomId, Wait) -> F + Clone + 'static,
    F: Future<Output = ()> + 'static,
{
    let halt: Halt = Arc::new(std::sync::OnceLock::new());
    for e in &mut engines {
        e.set_halt(halt.clone());
        // Final whole-branch review M4: retry waits observe it too.
        e.router.watch_halt(halt.clone());
    }
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async move {
            let tasks: Vec<_> = engines
                .into_iter()
                .map(|e| {
                    let keep = (e.room_id.clone(), e.store.clone(), e.router.clone());
                    let task =
                        tokio::task::spawn_local(drive(e, max_days, wait.clone(), halt.clone()));
                    (keep, task)
                })
                .collect();
            let mut ends = vec![];
            for ((room_id, store, router), t) in tasks {
                match t.await {
                    Ok(end) => ends.push(end),
                    Err(e) => {
                        let msg = if e.is_panic() {
                            panic_text(e.into_panic())
                        } else {
                            format!("task cancelled: {e}")
                        };
                        let _ = halt.set(room_id.clone());
                        let err = EngineError::Panicked(msg);
                        let reason = failed_reason(&router, &err);
                        let body = EventKind::RoomPaused(RoomPaused { reason });
                        // Best effort: the failure is recorded when the
                        // store still takes an append.
                        let _ = {
                            let mut s = store.lock();
                            let ev = s
                                .new_event(Actor::system("engine"), body)
                                .session(SessionId::new(room_id.as_str()));
                            s.append(ev)
                        };
                        ends.push(RoomEnd {
                            room_id,
                            engine: None,
                            outcome: Err(err),
                        });
                    }
                }
            }
            ends
        })
        .await
}

/// The text of a panic payload.
fn panic_text(p: Box<dyn std::any::Any + Send>) -> String {
    match p.downcast::<String>() {
        Ok(s) => *s,
        Err(p) => match p.downcast::<&'static str>() {
            Ok(s) => (*s).to_owned(),
            Err(_) => "a panic without a message".to_owned(),
        },
    }
}

/// The longest error text a `room.paused "failed: …"` keeps.
pub const FAILED_TEXT_MAX: usize = 1000;

/// `failed: <error>` with every provider key the router holds redacted,
/// on one line, at most [`FAILED_TEXT_MAX`] characters of error text.
fn failed_reason(router: &room_llm::Router, err: &EngineError) -> String {
    let text = router.scrub_secrets(&err.to_string());
    let line: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(FAILED_TEXT_MAX)
        .collect();
    format!(
        "{FAILED_REASON_PREFIX} {line}; every other room of the process stops and a restart \
         continues them all"
    )
}

/// Halts the process's other rooms if the room's task unwinds (a panic).
struct HaltOnPanic {
    halt: Halt,
    room: RoomId,
}

impl Drop for HaltOnPanic {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = self.halt.set(self.room.clone());
        }
    }
}

/// One room's task: a day at a time (yielding between days so the other
/// rooms get their turn), until its limit or a day that does not complete.
async fn drive<W, F>(mut engine: Engine, max_days: Option<u32>, wait: W, halt: Halt) -> RoomEnd
where
    W: Fn(&RoomId, Wait) -> F + Clone + 'static,
    F: Future<Output = ()> + 'static,
{
    let room_id = engine.room_id.clone();
    let _guard = HaltOnPanic {
        halt: halt.clone(),
        room: room_id.clone(),
    };
    let outcome = async {
        let mut left = max_days;
        loop {
            if left == Some(0) {
                return Ok(DayOutcome::Completed);
            }
            let (w, room) = (wait.clone(), room_id.clone());
            match engine.run_attended(Some(1), move |x| w(&room, x)).await? {
                DayOutcome::Completed => {
                    left = left.map(|n| n - 1);
                    yield_turn().await;
                }
                // v3 Task 7: `room.ended {reason: empty}` is already recorded.
                DayOutcome::Emptied => return Ok(DayOutcome::Emptied),
                DayOutcome::Collapsed => {
                    // Ruling D14: final, recorded at once.
                    engine.record_ended(StopReason::Collapsed)?;
                    return Ok(DayOutcome::Collapsed);
                }
                other => return Ok(other),
            }
        }
    }
    .await;
    if let Err(e) = &outcome {
        // R12: halt the others first, then record why (best effort).
        let _ = halt.set(room_id.clone());
        let reason = failed_reason(&engine.router, e);
        let body = EventKind::RoomPaused(RoomPaused { reason });
        let _ = engine.append(engine.event_now(Actor::system("engine"), body));
    }
    RoomEnd {
        room_id,
        engine: Some(engine),
        outcome,
    }
}

/// Hands the thread to the other rooms once: the task wakes itself and
/// goes to the back of the `LocalSet`'s queue, so rooms take whole days in
/// turn. (`tokio::task::yield_now` defers the wake to the driver, which
/// lets a room run two days before a waiting one gets its turn.)
fn yield_turn() -> impl Future<Output = ()> {
    let mut yielded = false;
    std::future::poll_fn(move |cx| {
        if yielded {
            return std::task::Poll::Ready(());
        }
        yielded = true;
        cx.waker().wake_by_ref();
        std::task::Poll::Pending
    })
}
