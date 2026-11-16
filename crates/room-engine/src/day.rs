//! The day loop (design §5.2; v0 Task 6).
//!
//! A day: `day.started`, then up to `rounds_per_day` beats (read when the
//! day starts; a passed patch to it changes the next day's length; v2.1
//! Task 7: the rule keeps its name and counts beats), closing ready votes
//! after every beat; then the end-of-day phases and `day.ended`. Open votes
//! stay open across the day boundary (ruling D10). A real clock then waits
//! out `min_day_seconds`; a fake one does not wait.
//!
//! The loop stops on the kill switch, a budget pause (which latches: no
//! router call after it), or a room with fewer than two living personas
//! (`room.collapsed`, an outcome, not an error). v3 Task 7: or a room whose
//! day start left nobody living (`room.ended {reason: empty}`).
//!
//! v0 Task 8: a day already started and not ended (the process stopped
//! mid-day; see `Engine::resume`) is continued, not restarted: no second
//! `day.started`, personas already heard in a beat and finished
//! reflections are skipped, an interrupted call is asked again, and
//! `rounds_per_day` is read as it stood when the day first read it.
//!
//! v2.1 Task 7 (design v2.1 §7, A12–A16): free talk in beats
//! ([`crate::beat`]). No chair, no order, no challenge slot, no extra
//! turns: in each beat every living persona is asked once, in seat order
//! (`slot` = seat index, `round` = beat), each against the same pre-beat
//! snapshot. The day ends early after [`crate::beat::QUIET_BEATS`] fully
//! silent beats in a row (derived from the log, so a resumed day ends at
//! the same beat).

use std::time::Duration;

use room_core::event::Actor;
use room_core::kinds::{DayEnded, DayStarted, EventKind, RoomCollapsed};
// v0 Task 8
use room_core::time::Timestamp;

use crate::engine::{Engine, EngineError};
use crate::envoys::Seat; // v3 Task 8
use crate::turn::take_turn;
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
    // v3 Task 7 (R13)
    /// Nobody lives in the room after its day start settled (every resident
    /// departed); `room.ended {reason: empty}` was recorded.
    Emptied,
    // v4 Task 4
    /// The room merged into another at its day start; `room.ended
    /// {reason: merged}` was recorded.
    Merged,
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
    // v3 final fix wave (I3): a mover on its way here (departed, not yet
    // arrived) arrives at the next day start; the room is judged then.
    if crate::moves::arrivals_pending(engine)? {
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
    // v3 Task 7 (R13): with neighbours on, departures are settled and
    // refilled at the day start first; the beat loop's check then fires
    // only when nothing could be born.
    if !engine.society.neighbours && collapsed(engine)? {
        return Ok(DayOutcome::Collapsed);
    }
    // v2.2 Task 5b (G18): a room with the speaking allowance grants
    // `give_floor` to whoever lacks it (founders, newborns, a live room).
    crate::allowance::grant(engine)?;
    // v3 Task 2: the wealth tools, once per living resident.
    crate::society::grant(engine)?;
    let day = engine.day;
    engine.round = 1;
    // v0 Task 8: a day that was started and never ended (crash, kill,
    // pause) is continued, not started again: no second `day.started`,
    // personas heard in a beat and finished reflections are skipped, and
    // the rules are read as the interrupted day read them.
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
            // v2.1 Task 7: who was already heard in each beat.
            engine.store.lock().spoken_on(&engine.room_id, day)?,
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
            // v3 Task 2: seed, income, tax and loans due, right after
            // `day.started`. v3 Task 7: moves first; a room left empty ends.
            // v4 Task 4: or merged away.
            match crate::society::day_start(engine, &started.id)? {
                crate::society::DayStart::Go => {}
                crate::society::DayStart::Emptied => return Ok(DayOutcome::Emptied),
                crate::society::DayStart::Merged => return Ok(DayOutcome::Merged),
            }
            // v3 Task 7 (R13): each departure of today is refilled.
            if let Err(e) = crate::moves::refill(engine).await {
                return stop(e);
            }
            // v3 Task 10: a room founded by two gets its day-1 immigrant.
            if let Err(e) = crate::founding::day_one_immigrant(engine).await {
                return stop(e);
            }
            // v3.1 Task 2: the newcomer a passed invite brings.
            if let Err(e) = crate::newcomer::arrive(engine).await {
                return stop(e);
            }
            // v3.1 review fix (item 2): whoever the day start brought (a
            // refill, a founding immigrant, an invited newcomer) holds its
            // tools today, as the residents granted above do.
            crate::allowance::grant(engine)?;
            crate::society::grant(engine)?;
            // v2 Task 3 (D51, D52): genes recorded and switched before the
            // day's first call.
            crate::genes::reconcile(engine, Some(started.id.clone()))?;
            // News from outside: the day's headline, before round 1. A
            // failure is recorded and the day goes on; a kill stops it.
            if let Err(e) = crate::news::arrive(engine, Some(started.id.clone())).await {
                return stop(e);
            }
            (None, Some(started.ts), std::collections::BTreeSet::new())
        }
    };
    // v3 Task 2: a day that stopped between `day.started` and its first
    // turn records what the day start had not (each step skips its own).
    if let Some(seq) = started_seq
        && spoken.is_empty()
    {
        let cause = engine.store.lock().event_id_at(seq)?;
        // v3.1 Task 2: a newcomer born before a stop is paid before the
        // seed step could mint for it.
        crate::newcomer::pay_owed(engine)?;
        if let Some(cause) = cause {
            // v3 Task 7; v4 Task 4: or merged away.
            match crate::society::day_start(engine, &cause)? {
                crate::society::DayStart::Go => {}
                crate::society::DayStart::Emptied => return Ok(DayOutcome::Emptied),
                crate::society::DayStart::Merged => return Ok(DayOutcome::Merged),
            }
        }
        // v3 Task 7 (R13): a refill a stop cut short.
        if let Err(e) = crate::moves::refill(engine).await {
            return stop(e);
        }
        // v3 Task 10
        if let Err(e) = crate::founding::day_one_immigrant(engine).await {
            return stop(e);
        }
        // v3.1 Task 2
        if let Err(e) = crate::newcomer::arrive(engine).await {
            return stop(e);
        }
        // v3.1 review fix (item 2)
        crate::allowance::grant(engine)?;
        crate::society::grant(engine)?;
    }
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
    // back to the tick: its beats, reflection and distillation are done, and
    // the living set may already have changed (retirements, births), so the
    // seats must not be recomputed.
    let in_tick =
        started_seq.is_some() && engine.store.lock().tick_started(&engine.room_id, day)?;
    let beats = if in_tick { 0 } else { rounds };
    for beat in 1..=beats {
        engine.round = beat;
        if collapsed(engine)? {
            return Ok(DayOutcome::Collapsed);
        }
        // v2.1 Task 7 (A13): every living persona once, in seat order; a
        // resumed beat skips those already heard in it.
        let living: Vec<_> = engine
            .store
            .lock()
            .living_personas(&engine.room_id)?
            .into_iter()
            .map(|p| p.persona_id)
            .collect();
        // v2.2 Task 5b (G18): whoever ran out is announced (again after a
        // crash), and a beat with nobody left to call ends the day: it
        // would be silent, and so would every beat after it.
        crate::allowance::announce(engine)?;
        if let Some(ledger) = crate::allowance::ledger(engine)? {
            let begun = spoken.iter().any(|(b, _)| *b == beat);
            // v3 Task 3 (R8): a persona that can buy a beat is voiced.
            let price = crate::wealth::price(engine, room_core::kinds::SpendOn::Beat)?;
            let mut anyone = false;
            for p in &living {
                if crate::envoys::is_away(engine, p)? {
                    continue; // v3 Task 8 (R10)
                }
                let bal = if price.is_some() {
                    crate::wealth::try_balance(engine, p)?
                } else {
                    0
                };
                anyone |= ledger.voiced_or_buys(p, bal, price);
            }
            // v3 Task 8: a guest with a free beat keeps the beat going.
            for g in crate::envoys::guests_today(engine)? {
                anyone |= ledger.voiced(&g.id);
            }
            if !begun && !anyone {
                engine.round = beat.saturating_sub(1).max(1);
                break;
            }
        }
        for (seat, persona) in living.iter().enumerate() {
            if spoken.contains(&(beat, persona.clone())) {
                continue;
            }
            // v3 Task 8 (R10, Review Focus 1): away as an envoy, read at its
            // seat, so an arrival recorded mid-beat in its host counts.
            if crate::envoys::is_away(engine, persona)? {
                continue;
            }
            // v2.2 Task 5b (G18): no voice left, not called (read at its
            // seat, so a beat given earlier in this beat counts).
            if let Some(l) = crate::allowance::ledger(engine)? {
                // v3 Task 3 (R8): coins buy a beat beyond the free ones.
                let price = crate::wealth::price(engine, room_core::kinds::SpendOn::Beat)?;
                let bal = if price.is_some() {
                    crate::wealth::try_balance(engine, persona)?
                } else {
                    0
                };
                if !l.voiced_or_buys(persona, bal, price) {
                    continue;
                }
            }
            let seat = u32::try_from(seat).unwrap_or(u32::MAX);
            let resident = Seat::resident(engine, persona); // v3 Task 8
            if let Err(e) = take_turn(engine, &resident, seat).await {
                return stop(e);
            }
            crate::allowance::announce(engine)?; // v2.2 Task 5b
        }
        // v3 Task 8 (R9): then today's guests, in arrival order, each with
        // the host's free beats (a guest buys none abroad).
        for (i, guest) in crate::envoys::guests_today(engine)?.iter().enumerate() {
            if spoken.contains(&(beat, guest.id.clone())) {
                continue;
            }
            let at_home = engine
                .store
                .lock()
                .living_persona(&guest.home, &guest.home_id)?
                .is_some();
            if !at_home {
                continue;
            }
            if let Some(l) = crate::allowance::ledger(engine)?
                && !l.voiced(&guest.id)
            {
                continue;
            }
            let slot = u32::try_from(living.len() + i).unwrap_or(u32::MAX);
            if let Err(e) = take_turn(engine, guest, slot).await {
                return stop(e);
            }
        }
        // A15: votes close after the beat, never inside it.
        votes::close_ready(engine)?;
        // A15: two fully silent beats in a row end the day.
        if quiet_since(engine, day, beat)? {
            break;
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

// v2.1 Task 7 (design v2.1 A15)
/// Whether beat `beat` of `day` and the [`crate::beat::QUIET_BEATS`] − 1
/// before it were fully silent: nobody spoke (every turn a pass or no
/// words) and nobody acted (ruling O-R11: no tool call other than `pass`,
/// so a turn that only whispers, votes or searches is not silence).
/// Derived from the log, so a resumed day decides the same.
fn quiet_since(engine: &Engine, day: u32, beat: u32) -> Result<bool, EngineError> {
    let n = crate::beat::QUIET_BEATS;
    if beat < n {
        return Ok(false);
    }
    for b in (beat + 1 - n)..=beat {
        let turns = engine.store.lock().beat_turns(&engine.room_id, day, b)?;
        let heard = turns
            .iter()
            .any(|t| t.acted || (!t.passed && !crate::beat::is_silent_text(&t.text)));
        if turns.is_empty() || heard {
            return Ok(false);
        }
    }
    Ok(true)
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
