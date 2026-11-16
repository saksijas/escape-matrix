//! v3.1 Task 2 (Mustafa 2026-11-08): a room votes in a newcomer.
//!
//! A passed `invite_newcomer` act ([`crate::acts`]) has no effect at the
//! pass. At the room's next day start (after the wealth day start, the
//! refill and the founding immigrant), [`arrive`] takes each passed invite
//! that has neither a newcomer nor a lapse, in log order:
//!
//! - one invited newcomer a day: a second invite due the same day lapses
//!   (`one newcomer a day`);
//! - the living residents must be below the room's `population_max`
//!   ([`crate::rules::population_max`], the count chosen births use), else
//!   `room full`;
//! - with wealth on, the treasury must hold the newcomer's start (the
//!   `economy` rule's `start`), else `treasury short`;
//! - then one immigrant is born through the immigrant path
//!   ([`crate::birth::immigrant_invited`]), caused by the invite's
//!   `act.passed`, and the treasury pays it `start` coins (`wealth.paid`,
//!   caused by the same `act.passed`, memo [`MEMO`]). The payment gives the
//!   newcomer its ledger row, so the next day start never seeds it: all of
//!   its starting coins come from the treasury. Without wealth nothing is
//!   paid.
//!
//! A lapse is `newcomer.lapsed {vote_id, reason}` and nothing else.
//! Idempotent: an invite with a newcomer or a lapse is never taken again;
//! [`pay_owed`] (run first, and before the wealth day start of a resumed
//! day) pays a newcomer born today by a process that stopped before its
//! payment, and only that one.

use std::collections::{BTreeMap, BTreeSet};

use room_core::event::Actor;
use room_core::id::{EventId, PersonaId, VoteId};
use room_core::kinds::{Account, Act, EventKind, NewcomerLapsed};

use crate::engine::{Engine, EngineError};

/// The actor of `newcomer.lapsed`.
pub const ACTOR: &str = "newcomer";
/// The memo of the treasury's payment to an invited newcomer.
pub const MEMO: &str = "start of an invited newcomer";
/// Lapse reason prefixes.
pub const LAPSE_FULL: &str = "room full";
pub const LAPSE_TREASURY: &str = "treasury short";
pub const LAPSE_ONE_A_DAY: &str = "one newcomer a day";
pub const LAPSE_NO_SEED: &str = "no newcomer left";

/// A passed invite.
struct Invite {
    vote_id: VoteId,
    passed: EventId,
    day: Option<u32>,
}

/// What the log holds about invites.
struct State {
    /// Passed invites, in log order.
    passed: Vec<Invite>,
    /// Votes whose newcomer lapsed.
    lapsed: BTreeSet<VoteId>,
    /// The newcomer born for an invite's `act.passed`, and its day.
    born: BTreeMap<EventId, (PersonaId, Option<u32>)>,
    /// `(act.passed, newcomer)` pairs the treasury paid.
    paid: BTreeSet<(EventId, PersonaId)>,
}

fn state(engine: &Engine) -> Result<State, EngineError> {
    let events = engine.store.lock().society_events(
        &[
            "act.proposed",
            "act.passed",
            "newcomer.lapsed",
            "persona.born",
            "wealth.paid",
        ],
        Some(&engine.room_id),
    )?;
    let mut invites: BTreeSet<VoteId> = BTreeSet::new();
    let mut st = State {
        passed: vec![],
        lapsed: BTreeSet::new(),
        born: BTreeMap::new(),
        paid: BTreeSet::new(),
    };
    for e in events {
        match e.body {
            EventKind::ActProposed(p) if p.act == Act::InviteNewcomer {} => {
                invites.insert(p.vote_id);
            }
            EventKind::ActPassed(p) if invites.contains(&p.vote_id) => st.passed.push(Invite {
                vote_id: p.vote_id,
                passed: e.id,
                day: e.day,
            }),
            EventKind::NewcomerLapsed(l) => {
                st.lapsed.insert(l.vote_id);
            }
            EventKind::PersonaBorn(b) => {
                if let Some(c) = e.caused_by {
                    st.born.insert(c, (b.persona_id, e.day));
                }
            }
            EventKind::WealthPaid(p) => {
                if let (Some(c), Account::Treasury, Account::Persona(to)) =
                    (e.caused_by, &p.from, &p.to)
                {
                    st.paid.insert((c, to.clone()));
                }
            }
            _ => {}
        }
    }
    Ok(st)
}

/// The coins an invited newcomer starts with when wealth is on (`None`
/// without wealth or an `economy` rule).
fn start(engine: &Engine) -> Result<Option<u32>, EngineError> {
    if !engine.society.wealth {
        return Ok(None);
    }
    Ok(crate::wealth::economy(engine)?.map(|e| e.start))
}

fn treasury(engine: &Engine) -> Result<i64, EngineError> {
    Ok(engine
        .store
        .lock()
        .balance(&engine.room_id, &Account::Treasury)?)
}

/// Pays an invited newcomer whose birth today was cut off from its payment
/// (a process that stopped between the two), at most what the treasury
/// holds. Only that crash window (v3.1 review fix): a newcomer born on
/// today's day start with no ledger row in the room. A newcomer of an
/// earlier day, or one with a row (paid, or seeded by the day start), is
/// never paid again, whatever `start` or wealth became since. A no-op
/// without wealth.
pub fn pay_owed(engine: &mut Engine) -> Result<(), EngineError> {
    let Some(start) = start(engine)?.filter(|s| *s > 0) else {
        return Ok(());
    };
    let st = state(engine)?;
    let today = engine.day;
    for inv in &st.passed {
        let Some((id, day)) = st.born.get(&inv.passed) else {
            continue;
        };
        if *day != Some(today) || st.paid.contains(&(inv.passed.clone(), id.clone())) {
            continue;
        }
        // The same "no ledger row" test the wealth day start's seed uses.
        let key = room_store::account_key(&Account::Persona(id.clone()));
        if engine
            .store
            .lock()
            .balances(&engine.room_id)?
            .contains_key(&key)
        {
            continue;
        }
        let held = u32::try_from(treasury(engine)?.max(0)).unwrap_or(u32::MAX);
        crate::wealth::from_treasury(engine, id, start.min(held), MEMO, &inv.passed)?;
    }
    Ok(())
}

fn lapse(engine: &mut Engine, inv: &Invite, reason: String) -> Result<(), EngineError> {
    let body = EventKind::NewcomerLapsed(NewcomerLapsed {
        vote_id: inv.vote_id.clone(),
        reason,
    });
    engine.append(
        engine
            .event_now(Actor::system(ACTOR), body)
            .caused_by(inv.passed.clone()),
    )?;
    Ok(())
}

/// At a day start: each invite passed on an earlier day with neither a
/// newcomer nor a lapse gets one or the other (see the module doc).
pub async fn arrive(engine: &mut Engine) -> Result<(), EngineError> {
    pay_owed(engine)?;
    let st = state(engine)?;
    let today = engine.day;
    let mut arrived_today = st.passed.iter().any(|i| {
        st.born
            .get(&i.passed)
            .is_some_and(|(_, d)| *d == Some(today))
    });
    for inv in &st.passed {
        if st.lapsed.contains(&inv.vote_id)
            || st.born.contains_key(&inv.passed)
            || inv.day.is_none_or(|d| d >= today)
        {
            continue;
        }
        if arrived_today {
            lapse(
                engine,
                inv,
                format!("{LAPSE_ONE_A_DAY}: another invited newcomer came today"),
            )?;
            continue;
        }
        engine.check_walls()?;
        let living = engine.store.lock().living_personas(&engine.room_id)?.len();
        let max = crate::rules::population_max(engine)?;
        if living >= max as usize {
            lapse(
                engine,
                inv,
                format!("{LAPSE_FULL}: {living} living of population_max {max}"),
            )?;
            continue;
        }
        let start = start(engine)?;
        if let Some(start) = start {
            let held = treasury(engine)?;
            if held < i64::from(start) {
                lapse(
                    engine,
                    inv,
                    format!(
                        "{LAPSE_TREASURY}: the treasury holds {held} coins and a newcomer \
                         starts with {start}"
                    ),
                )?;
                continue;
            }
        }
        match crate::birth::immigrant_invited(engine, inv.passed.clone()).await? {
            Some(id) => {
                if let Some(start) = start {
                    crate::wealth::from_treasury(engine, &id, start, MEMO, &inv.passed)?;
                }
                arrived_today = true;
            }
            None => lapse(
                engine,
                inv,
                format!("{LAPSE_NO_SEED}: every seed of the library already lives here"),
            )?,
        }
    }
    Ok(())
}

// v4 Task 4 (design §4 step 6)
/// A merged room's wind-down: every passed invite with neither a newcomer
/// nor a lapse lapses with `reason`. Idempotent.
pub(crate) fn lapse_pending(engine: &mut Engine, reason: &str) -> Result<(), EngineError> {
    let st = state(engine)?;
    for inv in &st.passed {
        if st.lapsed.contains(&inv.vote_id) || st.born.contains_key(&inv.passed) {
            continue;
        }
        lapse(engine, inv, reason.to_owned())?;
    }
    Ok(())
}
