//! The day loop (design §5.2; v0 Task 6).
//!
//! A day: `day.started`, then `rounds_per_day` rounds (read when the day
//! starts; a passed patch to it changes the next day's length), each in the
//! chair rule's order (re-read every round, so a passed patch applies from
//! the next round), closing votes after every turn; then the end-of-day
//! phases (plan Tasks 7–11 add them here) and `day.ended`. Open votes stay
//! open across the day boundary (ruling D10). A real clock then waits out `min_day_seconds`;
//! a fake one does not wait.
//!
//! The loop stops on the kill switch, a budget pause (which latches: no
//! router call after it), or a room with fewer than two living personas
//! (`room.collapsed`, an outcome, not an error).
//!
//! v0 Task 8: a day already started and not ended (the process stopped
//! mid-day; see `Engine::resume`) is continued, not restarted: no second
//! `day.started`, slots with a `turn.spoken` and finished reflections are
//! skipped, an interrupted slot is asked again, and `rounds_per_day` /
//! `chair` are read as they stood when the day / round first read them.
//!
//! v2.1 Task 2 (design v2.1 A5, O-R2): a round is the chair's order (its
//! challenge slot included), then the extra turns asked for during it
//! (`floor.asked`), granted in request order (`floor.granted`, at most one
//! per persona a round), then the Moderator's closing slot when the rule
//! makes it speak last ([`crate::chair::split_closing`]). Extra turns take
//! the slots after the order's own; the closing slot the one after them.
//! A resumed round reads the same asks and reuses the grants recorded.

use std::time::Duration;

use room_core::event::Actor;
use room_core::kinds::{DayEnded, DayStarted, EventKind, RoomCollapsed};
// v0 Task 8
use room_core::time::Timestamp;
use std::collections::BTreeSet;

use crate::chair::{ChairRule, Order};
use crate::engine::{Engine, EngineError};
use crate::rng::Rng;
use crate::turn::take_turn;
// v2.1 Task 2
use crate::chair::split_closing;
use crate::floor::{self, TurnKind};
use crate::turn::take_turn_as;
use crate::{rules, votes};
// v0 Task 7
use crate::reflect;
// v0 Task 9
use crate::distill;
// v0 Task 10
use crate::evolution;
// v0 Task 11
use crate::{human, report};

/// How a day (or a run of days) ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DayOutcome {
    Completed,
    /// A budget wall clamped a call, or (v0 Task 11) the intervention
    /// window is open; `room.paused` was recorded.
    Paused,
    /// The kill switch was pulled; `kill.pulled` was recorded.
    Killed,
    /// Fewer than two living personas; `room.collapsed` was recorded.
    Collapsed,
}

/// Fewer than this many living personas collapses the room.
pub const MIN_LIVING: usize = 2;

/// A turn's error as a day outcome, or the error itself.
fn stop(e: EngineError) -> Result<DayOutcome, EngineError> {
    match e {
        EngineError::Killed => Ok(DayOutcome::Killed),
        EngineError::Paused { .. } => Ok(DayOutcome::Paused),
        e => Err(e),
    }
}

/// `room.collapsed` when fewer than [`MIN_LIVING`] personas live.
fn collapsed(engine: &mut Engine) -> Result<bool, EngineError> {
    let living = engine.store.lock().living_personas(&engine.room_id)?.len();
    if living >= MIN_LIVING {
        return Ok(false);
    }
    let body = EventKind::RoomCollapsed(RoomCollapsed {
        living: u32::try_from(living).unwrap_or(u32::MAX),
        reason: format!("fewer than {MIN_LIVING} living personas"),
    });
    engine.append(engine.event_now(Actor::system("engine"), body))?;
    Ok(true)
}

/// Runs the engine's current day; on `Completed` the engine is on the next
/// day, round 1.
pub async fn run_day(engine: &mut Engine) -> Result<DayOutcome, EngineError> {
    if let Err(e) = engine.check_walls() {
        return stop(e);
    }
    // v0 Task 11: an intervention window still open (or due and not yet
    // recorded, after a crash) holds the room.
    if human::gate(engine)? {
        return Ok(DayOutcome::Paused);
    }
    if collapsed(engine)? {
        return Ok(DayOutcome::Collapsed);
    }
    let day = engine.day;
    engine.round = 1;
    // v0 Task 8: a day that was started and never ended (crash, kill,
    // pause) is continued, not started again: no second `day.started`,
    // spoken slots and finished reflections are skipped, and the rules are
    // read as the interrupted day read them.
    let fetched = engine.store.lock().open_day(&engine.room_id, day)?;
    let (started_seq, started_ts, spoken) = match fetched {
        Some(open) => (
            Some(open.started_seq),
            // v0 Task 12: an unreadable `day.started` time is corruption, not
            // a reason to skip the `min_day_seconds` floor.
            Some(Timestamp::parse_rfc3339(&open.started_ts).map_err(|e| {
                room_store::StoreError::Corrupt(format!(
                    "day {day} started at an unreadable time {:?}: {e}",
                    open.started_ts
                ))
            })?),
            engine.store.lock().spoken_slots(&engine.room_id, day)?,
        ),
        None => {
            let started = engine.append(
                engine
                    .event(
                        Actor::system("engine"),
                        EventKind::DayStarted(DayStarted { day }),
                    )
                    .day(day),
            )?;
            // v2 Task 3 (D51, D52): genes recorded and switched before the
            // day's first call.
            crate::genes::reconcile(engine, Some(started.id.clone()))?;
            // News from outside: the day's headline, before round 1. A
            // failure is recorded and the day goes on; a kill stops it.
            if let Err(e) = crate::news::arrive(engine, Some(started.id.clone())).await {
                return stop(e);
            }
            (None, Some(started.ts), BTreeSet::new())
        }
    };
    // News from outside: a day that stopped between `day.started` and its
    // news (crash, kill) asks again before its first turn, never later.
    if started_seq.is_some() && spoken.is_empty() {
        if let Err(e) = crate::news::arrive(engine, None).await {
            return stop(e);
        }
    }
    let rounds: u32 = rules::get_before(
        &engine.store.lock(),
        &engine.room_id,
        "rounds_per_day",
        started_seq,
    )?;
    // v0 Task 10: a day that stopped inside its evolution tick goes straight
    // back to the tick: its rounds, reflection and distillation are done, and
    // the living set may already have changed (retirements, births), so the
    // round order must not be recomputed.
    let in_tick =
        started_seq.is_some() && engine.store.lock().tick_started(&engine.room_id, day)?;
    let rounds = if in_tick { 0 } else { rounds };
    for round in 1..=rounds {
        engine.round = round;
        if collapsed(engine)? {
            return Ok(DayOutcome::Collapsed);
        }
        // v0 Task 8: a resumed round reads the chair rule as it stood at
        // its first turn (patches apply from the next round).
        let round_seq = match started_seq {
            Some(_) => engine
                .store
                .lock()
                .round_first_seq(&engine.room_id, day, round)?,
            None => None,
        };
        let chair: ChairRule =
            rules::get_before(&engine.store.lock(), &engine.room_id, "chair", round_seq)?;
        let living: Vec<_> = engine
            .store
            .lock()
            .living_personas(&engine.room_id)?
            .into_iter()
            .map(|p| p.persona_id)
            .collect();
        let mut rng = Rng::for_draw(
            engine.rng_seed,
            &["challenge", &day.to_string(), &round.to_string()],
        );
        let order = Order::compute(&chair, &living, round, &mut rng);
        // v2.1 Task 2 (A5): the order's own slots, then the extra turns
        // granted in request order, then a last-speaking Moderator.
        let (order, closing) = split_closing(&chair, order);
        for (slot, s) in order.iter().enumerate() {
            let slot = u32::try_from(slot).unwrap_or(u32::MAX);
            // v0 Task 8: spoken before a restart.
            if spoken.contains(&(round, slot)) {
                continue;
            }
            if let Err(e) = take_turn(engine, &s.persona_id, slot, s.challenge.as_ref()).await {
                return stop(e);
            }
            votes::close_ready(engine)?;
        }
        // v2.1 Task 2: every ask of the round was made by now (an extra or
        // closing turn cannot ask), so the asks read here are final, and a
        // resumed round reads the same ones and the grants already made.
        let asks = engine
            .store
            .lock()
            .floor_asks(&engine.room_id, day, round)?;
        let first_extra = order.len();
        for (i, ask) in asks.iter().enumerate() {
            let slot = u32::try_from(first_extra + i).unwrap_or(u32::MAX);
            if spoken.contains(&(round, slot)) {
                continue;
            }
            if let Err(e) = engine.check_walls() {
                return stop(e);
            }
            let granted = floor::grant(engine, ask, slot)?;
            let kind = TurnKind::Extra { granted };
            if let Err(e) = take_turn_as(engine, &ask.persona_id, slot, None, &kind).await {
                return stop(e);
            }
            votes::close_ready(engine)?;
        }
        if let Some(s) = closing {
            let slot = u32::try_from(first_extra + asks.len()).unwrap_or(u32::MAX);
            if !spoken.contains(&(round, slot)) {
                let kind = TurnKind::Closing;
                if let Err(e) =
                    take_turn_as(engine, &s.persona_id, slot, s.challenge.as_ref(), &kind).await
                {
                    return stop(e);
                }
                votes::close_ready(engine)?;
            }
        }
    }

    // v0 Task 10: the end-of-day calls carry the day's last round.
    if in_tick {
        engine.round = engine
            .store
            .lock()
            .last_round_on(&engine.room_id, day)?
            .unwrap_or(1);
    }
    // End-of-day phases (plan Tasks 7–11) go here. Votes stay open (D10).
    // v0 Task 7: 1. reflection (design §5.2), on the day's last round.
    if !in_tick {
        if let Err(e) = reflect::run_reflection(engine).await {
            return stop(e);
        }
    }
    // v0 Task 9: 2. distillation (design §5.2), after reflection.
    if !in_tick {
        if let Err(e) = distill::run(engine).await {
            return stop(e);
        }
    }
    // v1 Task 7 (design v1 §5.4 D29, §9 D35): 2a. the drift auditor's
    // weekly pass, after distillation and before the embed batch and the
    // tick (so today's births inherit no note it quarantines). A clamp or
    // a failed call never stops the day.
    // Keep this after reflection: D37's "told once, on day q.day + 1"
    // (Store::quarantine_notices) relies on today's reflections being done.
    if !in_tick {
        if let Err(e) = crate::audit::run(engine).await {
            return stop(e);
        }
    }
    // v1 Task 5 (design v1 §5.3, D28): 2b. one batched embed call for the
    // day's memories and notes (plus a bounded backlog, R15). A clamp or a
    // provider failure never stops the day.
    if !in_tick {
        if let Err(e) = crate::memory::embed_day(engine).await {
            return stop(e);
        }
    }
    // v0 Task 10: 3. the evolution tick (design §5.4).
    if let Err(e) = evolution::tick(engine).await {
        return stop(e);
    }
    // Chronicler: 3a. the day's plain-language story, after the tick (so
    // its births and retirements are in it) and before the report that
    // opens with it. A clamp or a failed call never stops the day.
    if let Err(e) = crate::chronicle::run(engine).await {
        return stop(e);
    }
    // v0 Task 11: 4. the report (design §5.2, §5.6), code only.
    let report_path = report::write_day(engine, day)?;
    // v0 Task 7: `day.ended` carries the last round in its envelope.
    engine.append(
        engine
            .event(
                Actor::system("engine"),
                EventKind::DayEnded(DayEnded { day, report_path }),
            )
            .day(day)
            .round(engine.round),
    )?;
    if let Some(ts) = started_ts {
        pace(engine, ts).await;
    }
    engine.day = day + 1;
    engine.round = 1;
    // v0 Task 11: the intervention window opens after every
    // `pause_every_days`-th day.
    if human::gate(engine)? {
        return Ok(DayOutcome::Paused);
    }
    Ok(DayOutcome::Completed)
}

/// `min_day_seconds` is a floor on a real clock; a fake clock never waits.
async fn pace(engine: &Engine, started: room_core::time::Timestamp) {
    let clock = engine.clock();
    if !clock.is_real_time() {
        return;
    }
    let floor_ms = i64::try_from(engine.knobs.world.min_day_seconds)
        .unwrap_or(i64::MAX)
        .saturating_mul(1000);
    let elapsed = clock.now().unix_millis() - started.unix_millis();
    if let Ok(wait) = u64::try_from(floor_ms - elapsed) {
        tokio::time::sleep(Duration::from_millis(wait)).await;
    }
}

impl Engine {
    /// Runs days until `max_days` have completed (`Some(n)`), or until a
    /// day does not complete (kill, pause, collapse). `None` runs until one
    /// of those. Returns the last day's outcome.
    pub async fn run(&mut self, max_days: Option<u32>) -> Result<DayOutcome, EngineError> {
        let mut done = 0;
        loop {
            if max_days.is_some_and(|n| done >= n) {
                return Ok(DayOutcome::Completed);
            }
            let outcome = run_day(self).await?;
            if outcome != DayOutcome::Completed {
                return Ok(outcome);
            }
            done += 1;
        }
    }
}

// v0 Task 14 (ruling D22)
/// What [`Engine::run_attended`] waits on when it calls `wait`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// An intervention window (the CLI polls every
    /// [`human::POLL_SECONDS`]).
    Window,
    /// A budget pause on a rolling cap window (the CLI polls every
    /// [`BUDGET_POLL_SECONDS`]).
    Budget,
}

/// How often the running process re-checks a full rolling cap window
/// (real clock; tests advance a fake one).
pub const BUDGET_POLL_SECONDS: u64 = 60;

/// The serde name of a budget enum (`day_soft`, `usd`).
fn name<T: serde::Serialize>(v: &T) -> String {
    crate::turn::enum_name(v)
}

/// The window a rolling cap is counted over, for the record.
fn window_of(scope: room_core::kinds::BudgetScope) -> &'static str {
    use room_core::kinds::BudgetScope as S;
    match scope {
        S::Week => "rolling 7 days",
        S::Day | S::DaySoft | S::RoomDay => "rolling 24 h", // v1 Task 2: RoomDay
        _ => "session",
    }
}

// v0 Task 12 (ruling D18)
impl Engine {
    /// [`Engine::run`] for the long-running process: an intervention window
    /// does not end the run. While one holds the room the process calls
    /// `wait(Wait::Window)` (the CLI sleeps [`human::POLL_SECONDS`] of real
    /// time; tests advance a fake clock) and then re-reads the log: the
    /// kill switch (`kill.pulled`, `Killed`), an operator `room resume`
    /// recorded by another process ([`human::end_window`]: the run goes
    /// on), or the timeout (`human.silent` at the first poll past the
    /// deadline, then the run goes on). A poll writes nothing otherwise.
    ///
    /// v0 Task 14 (ruling D22): a budget pause on a rolling window (day
    /// soft cap, day cap, week cap) is waited out too: `wait(Wait::Budget)`
    /// (the CLI sleeps [`BUDGET_POLL_SECONDS`]), then the kill switch, then
    /// [`room_llm::BudgetGate::cap_room`] for the clamped call's estimate (a
    /// read). Once it fits, `room.resumed` (`system/engine`, caused by the
    /// pause, naming the cap and its window) and the run goes on; the
    /// retried call is checked against the caps again as always, so no call
    /// goes out while over a cap. A pause no wait can free (an estimate
    /// over the cap by itself; v1 Task 2: the room is parked,
    /// [`Engine::parked`]) returns `Paused` at once.
    ///
    /// `max_days = Some(n)` stops after the engine's day passes its
    /// `n`-th day from now (a window opened by the last day is left open,
    /// not waited out); `None` runs until kill, an unfreeable budget pause
    /// or collapse.
    pub async fn run_attended<W, F>(
        &mut self,
        max_days: Option<u32>,
        mut wait: W,
    ) -> Result<DayOutcome, EngineError>
    where
        W: FnMut(Wait) -> F,
        F: std::future::Future<Output = ()>,
    {
        let last = max_days.map(|n| self.day.saturating_add(n).saturating_sub(1));
        let done = |e: &Engine| last.is_some_and(|l| e.day > l);
        loop {
            if done(self) {
                return Ok(DayOutcome::Completed);
            }
            match run_day(self).await? {
                DayOutcome::Completed => {}
                DayOutcome::Paused if !self.is_paused() => {
                    if done(self) {
                        return Ok(DayOutcome::Completed);
                    }
                    loop {
                        wait(Wait::Window).await;
                        // v1 Task 3 fix round 1 (R12): and the halt.
                        if let Err(e) = self.check_kill().and_then(|()| self.check_halt()) {
                            return stop(e);
                        }
                        if !human::gate(self)? {
                            break;
                        }
                    }
                }
                // v0 Task 14 (ruling D22)
                DayOutcome::Paused if self.budget_hold().is_some() => {
                    if !self.budget_can_free()? {
                        return Ok(DayOutcome::Paused);
                    }
                    loop {
                        wait(Wait::Budget).await;
                        // v1 Task 3 fix round 1 (R12): and the halt.
                        if let Err(e) = self.check_kill().and_then(|()| self.check_halt()) {
                            return stop(e);
                        }
                        match self.budget_room()? {
                            room_llm::CapRoom::Fits => {
                                self.release_budget_pause()?;
                                break;
                            }
                            room_llm::CapRoom::Wait { .. } => {}
                            room_llm::CapRoom::Never { .. } => return Ok(DayOutcome::Paused),
                        }
                    }
                }
                other => return Ok(other),
            }
        }
    }

    // v0 Task 14 (ruling D22)
    /// Whether waiting can free the latched budget pause (checked once
    /// before the first wait): `false` when no wait can.
    fn budget_can_free(&self) -> Result<bool, EngineError> {
        Ok(!matches!(
            self.budget_room()?,
            room_llm::CapRoom::Never { .. }
        ))
    }

    /// [`room_llm::BudgetGate::cap_room`] for the held call's estimate. Reads only.
    /// Final review C1: public so the CLI can name the cap and its numbers
    /// when no wait frees it ([`room_llm::CapRoom::describe`]).
    pub fn budget_room(&self) -> Result<room_llm::CapRoom, EngineError> {
        let Some(h) = self.budget_hold() else {
            return Ok(room_llm::CapRoom::Fits);
        };
        // v1 Task 2: the shared gate, for this room.
        Ok(self.gate.cap_room(&self.room_id, h.est_usd)?)
    }

    /// `room.resumed` for a budget pause whose window has room again, then
    /// the latch is cleared.
    fn release_budget_pause(&mut self) -> Result<(), EngineError> {
        let Some(h) = self.budget_hold().cloned() else {
            return Ok(());
        };
        let reason = format!(
            "budget pause released: the {} {} cap's {} window has room again for the \
             clamped call's estimate (${:.4}); calls are checked against every cap as before",
            name(&h.scope),
            name(&h.counter),
            window_of(h.scope),
            h.est_usd
        );
        let body = EventKind::RoomResumed(room_core::kinds::RoomResumed {
            reason,
            caps_in_force: None,
        });
        self.append(
            self.event_now(Actor::system("engine"), body)
                .caused_by(h.pause_event.clone()),
        )?;
        self.clear_budget_pause();
        Ok(())
    }
}
