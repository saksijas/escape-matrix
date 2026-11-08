//! v2.2 Task 5b (design v2.2 G18): scarce speaking time.
//!
//! A room with a trait library has the room rule `speak_beats` (seeded
//! from the knob, or once at a live room's v2.2 resume,
//! [`crate::rules::v2_2_speak_beats`]). On a day that started with the
//! rule in force, each living persona may speak in at most that many
//! beats:
//!
//! - a beat is used by a turn with words (`turn.spoken` with non-silent
//!   text and no pass); silence and pure tool use (a whisper, a vote) cost
//!   nothing;
//! - `give_floor {to}` ([`give`]) hands one of the giver's remaining beats
//!   of today to another living persona (`floor.given`): the giver loses
//!   one, the receiver gains one, usable today. A receiver gains at most
//!   [`RECEIVE_CAP`] a day; the giver must have one left after this beat's
//!   own words;
//! - a persona with none left is not called for the rest of the day
//!   ([`Ledger::voiced`]); when it runs out, `floor.spent` is recorded
//!   once ([`announce`]), which the transcript shows as
//!   `· <Name> has no voice left today`. v3 Task 3 (R8): with wealth on it
//!   is still called while it can pay the `beat` price
//!   ([`Ledger::voiced_or_buys`]) and `floor.spent` waits until it cannot;
//! - unused beats expire at the end of the day: every day starts again at
//!   `speak_beats`.
//!
//! Everything is derived from the log (the day's turns and `floor.*`
//! events, and the rule as it stood at `day.started`), so a resumed day
//! and a replay agree. A room without the rule (no library) is unchanged.

use std::collections::BTreeMap;

use room_core::event::Actor;
use room_core::id::PersonaId;
use room_core::kinds::{EventKind, FloorGiven, FloorSpent, PersonaToolsGranted, ToolOutcome};
use room_tools::tools::{FLOOR_TOOLS, GIVE_FLOOR};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::prompt::{cap, one_line};
use crate::votes::CallSite;

/// The room rule: speaking beats per persona per day.
pub const RULE: &str = "speak_beats";
/// The actor of `floor.spent` and of the `give_floor` grant.
pub const ACTOR: &str = "floor";
/// The most beats a persona may receive in one day.
pub const RECEIVE_CAP: u32 = 3;

/// One persona's allowance today.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Entry {
    /// Beats left (base − spoken − given + received).
    pub left: i64,
    pub received: u32,
    /// It ran out and `floor.spent` has not been recorded since.
    pending: bool,
}

/// Today's allowance of every persona that has acted under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ledger {
    /// `speak_beats` as it stood when the day started.
    pub base: u32,
    by: BTreeMap<PersonaId, Entry>,
}

impl Ledger {
    /// `persona`'s entry (a persona that has not spoken has `base` left).
    pub fn of(&self, persona: &PersonaId) -> Entry {
        self.by.get(persona).copied().unwrap_or(Entry {
            left: i64::from(self.base),
            ..Entry::default()
        })
    }

    /// Whether `persona` may still be called today.
    pub fn voiced(&self, persona: &PersonaId) -> bool {
        self.of(persona).left > 0
    }

    // v3 Task 3 (R8)
    /// Whether `persona` may still be called: it has a free beat, or it can
    /// pay `price` (the `economy` rule's `beat`; `None`: nothing is for
    /// sale) from `balance`. A price of 0 is free, so always.
    pub fn voiced_or_buys(&self, persona: &PersonaId, balance: i64, price: Option<u32>) -> bool {
        self.voiced(persona) || price.is_some_and(|p| balance >= i64::from(p))
    }

    fn entry(&mut self, persona: &PersonaId) -> &mut Entry {
        let base = i64::from(self.base);
        self.by.entry(persona.clone()).or_insert(Entry {
            left: base,
            ..Entry::default()
        })
    }

    fn spend(&mut self, persona: &PersonaId) {
        let e = self.entry(persona);
        e.left -= 1;
        if e.left <= 0 {
            e.pending = true;
        }
    }

    fn gain(&mut self, persona: &PersonaId) {
        let e = self.entry(persona);
        e.left += 1;
        e.received += 1;
        if e.left > 0 {
            e.pending = false;
        }
    }
}

/// `speak_beats` as it stood when `day` started; `None`: no allowance that
/// day (no library, or the rule came after the day started).
pub fn base(engine: &Engine, day: u32) -> Result<Option<u32>, EngineError> {
    let store = engine.store.lock();
    let Some(seq) = store.day_started_seq(&engine.room_id, day)? else {
        return Ok(None);
    };
    Ok(store
        .rule_before(&engine.room_id, RULE, seq)?
        .and_then(|(_, v)| v.as_u64())
        .and_then(|n| u32::try_from(n).ok()))
}

/// The engine's current day's ledger, from the log; `None` without an
/// allowance today.
pub fn ledger(engine: &Engine) -> Result<Option<Ledger>, EngineError> {
    let day = engine.day;
    let Some(base) = base(engine, day)? else {
        return Ok(None);
    };
    let (turns, floor) = {
        let store = engine.store.lock();
        (
            store.heard_on_before(&engine.room_id, day, i64::MAX)?,
            store.floor_events(&engine.room_id, Some(day))?,
        )
    };
    // Both in log order, merged by seq.
    enum Step {
        Spoke(PersonaId),
        Given(PersonaId, PersonaId),
        Spent(PersonaId),
    }
    let mut steps: Vec<(i64, Step)> = turns
        .into_iter()
        .filter(|t| !t.passed && !crate::beat::is_silent_text(&t.text))
        .map(|t| (t.seq, Step::Spoke(t.persona_id)))
        .collect();
    for e in floor {
        let seq = i64::try_from(e.seq).unwrap_or(i64::MAX);
        match e.body {
            EventKind::FloorGiven(g) => steps.push((seq, Step::Given(g.from, g.to))),
            EventKind::FloorSpent(s) => steps.push((seq, Step::Spent(s.persona_id))),
            _ => {}
        }
    }
    steps.sort_by_key(|(seq, _)| *seq);
    let mut ledger = Ledger {
        base,
        by: BTreeMap::new(),
    };
    for (_, step) in steps {
        match step {
            Step::Spoke(p) => ledger.spend(&p),
            Step::Given(from, to) => {
                ledger.spend(&from);
                ledger.gain(&to);
            }
            Step::Spent(p) => ledger.entry(&p).pending = false,
        }
    }
    Ok(Some(ledger))
}

/// `floor.spent` for every living persona that ran out and has not been
/// announced since, in seat order. Idempotent: a resumed day announces
/// what an interrupted one did not.
pub fn announce(engine: &mut Engine) -> Result<(), EngineError> {
    let Some(ledger) = ledger(engine)? else {
        return Ok(());
    };
    let living = engine.store.lock().living_personas(&engine.room_id)?;
    // v3 Task 3 (R8): a persona that can buy a beat has not run out.
    let price = crate::wealth::price(engine, room_core::kinds::SpendOn::Beat)?;
    for p in living {
        if !ledger.of(&p.persona_id).pending {
            continue;
        }
        if price.is_some()
            && ledger.voiced_or_buys(
                &p.persona_id,
                crate::wealth::try_balance(engine, &p.persona_id)?,
                price,
            )
        {
            continue;
        }
        let body = EventKind::FloorSpent(FloorSpent {
            persona_id: p.persona_id,
            day: engine.day,
        });
        engine.append(engine.event_now(Actor::system(ACTOR), body))?;
    }
    Ok(())
}

/// In a room with the rule: every living persona that lacks a
/// [`FLOOR_TOOLS`] tool is granted it once (`persona.tools_granted`, as
/// v2.1's room tools are). Writes nothing otherwise.
pub fn grant(engine: &mut Engine) -> Result<(), EngineError> {
    if engine
        .store
        .lock()
        .current_rule(&engine.room_id, RULE)?
        .is_none()
    {
        return Ok(());
    }
    let living = engine.store.lock().living_personas(&engine.room_id)?;
    for p in living {
        let tools: Vec<String> = FLOOR_TOOLS
            .iter()
            .filter(|t| !p.tools_allowed.iter().any(|o| o == *t))
            .map(|t| (*t).to_owned())
            .collect();
        if tools.is_empty() {
            continue;
        }
        let body = EventKind::PersonaToolsGranted(PersonaToolsGranted {
            persona_id: p.persona_id,
            tools,
        });
        engine.append(engine.event_now(Actor::system(crate::grants::ACTOR), body))?;
    }
    Ok(())
}

/// The turn prompt's line about the allowance, `None` without one today.
/// It says how many beats a day, how many are left, and (only when the
/// persona holds it) what `give_floor` does.
pub fn prompt_line(
    engine: &Engine,
    persona: &PersonaId,
    tools: &[String],
) -> Result<Option<String>, EngineError> {
    let Some(ledger) = ledger(engine)? else {
        return Ok(None);
    };
    let left = ledger.of(persona).left.max(0);
    let mut line = format!(
        "You may speak in up to {} beats a day ({left} left today). Silence costs nothing.",
        ledger.base
    );
    if tools.iter().any(|t| t == GIVE_FLOOR) {
        line.push_str(" give_floor hands one of yours to someone else.");
    }
    Ok(Some(line))
}

fn message(text: String) -> Value {
    json!({ "message": text })
}

/// A deferred `give_floor`: the `tool.result` outcome and value.
/// `speaking_now`: this turn says something, so it uses a beat of its own.
pub(crate) fn give(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
    speaking_now: bool,
) -> Result<(ToolOutcome, Value), EngineError> {
    let to = args
        .get("to")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let Some(ledger) = ledger(engine)? else {
        return Ok((
            ToolOutcome::Failed,
            message(
                "There is no speaking allowance in the room today, so there is nothing to give; \
                 nothing was given."
                    .to_owned(),
            ),
        ));
    };
    if to.is_empty() {
        return Ok((
            ToolOutcome::Failed,
            message(format!(
                "give_floor needs `to`, a persona's id; nothing was given. Call it like {}.",
                room_tools::tools::example(GIVE_FLOOR)
            )),
        ));
    }
    if to == site.persona.as_str() {
        return Ok((
            ToolOutcome::Failed,
            message("You cannot give the floor to yourself; nothing was given.".to_owned()),
        ));
    }
    let target = PersonaId::new(to.clone());
    let living = engine.store.lock().living_personas(&engine.room_id)?;
    let Some(receiver) = living.iter().find(|p| p.persona_id == target) else {
        let others: Vec<String> = living
            .iter()
            .filter(|p| p.persona_id != *site.persona)
            .map(|p| p.persona_id.to_string())
            .collect();
        return Ok((
            ToolOutcome::Failed,
            message(format!(
                "There is no one in the room with the id {}, so nothing was given. You can give \
                 the floor to: {}.",
                one_line(&cap(&to)),
                if others.is_empty() {
                    "no one".to_owned()
                } else {
                    others.join(", ")
                }
            )),
        ));
    };
    let receiver_name = receiver.name.clone();
    // v3 Task 8 (R10): an envoy away cannot be handed a beat.
    if crate::envoys::is_away(engine, &target)? {
        return Ok((
            ToolOutcome::Failed,
            message(format!(
                "{} is away as an envoy, so nothing was given.",
                one_line(&cap(&receiver_name))
            )),
        ));
    }
    let mine = ledger.of(site.persona).left - i64::from(speaking_now);
    if mine < 1 {
        return Ok((
            ToolOutcome::Clamped,
            message(
                "You have no beat left today to give (what you say this beat uses one), so \
                 nothing was given."
                    .to_owned(),
            ),
        ));
    }
    if ledger.of(&target).received >= RECEIVE_CAP {
        return Ok((
            ToolOutcome::Clamped,
            message(format!(
                "{} has already been given {RECEIVE_CAP} beats today, the most anyone can \
                 receive in a day, so nothing was given. You keep yours.",
                one_line(&cap(&receiver_name))
            )),
        ));
    }
    engine.append(
        engine
            .event_now(
                site.actor.clone(),
                EventKind::FloorGiven(FloorGiven {
                    from: site.persona.clone(),
                    to: target.clone(),
                    day: engine.day,
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone()),
    )?;
    Ok((
        ToolOutcome::Ok,
        message(format!(
            "You gave one of your beats today to {} ({target}). You have {} left today.",
            one_line(&cap(&receiver_name)),
            mine - 1
        )),
    ))
}
