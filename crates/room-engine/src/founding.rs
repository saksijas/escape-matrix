//! v3 Task 9 (v3 design §4–§6; plan Architecture, R17–R19, R22, Review
//! Focus 2): founding a room, the execution half. (Task 10 adds the persona
//! tools — `found_room`, `join_founding` — and the pledge bookkeeping that
//! decide when a founding executes; they end in [`open_room`].)
//!
//! - [`open_room`] is the home side, at the home's day start (step 3 of
//!   [`crate::moves::settle`]): refused with `founding.lapsed` when the
//!   world already holds `room_cap` living rooms (a founded room not yet
//!   started counts); else, in **one transaction**, `wealth.spent {on:
//!   founding}` per charge (the coins are destroyed), `persona.departed
//!   {reason: founded}` per founder (with what it has left), and
//!   `room.founded {room, rng_seed, paid}`. Then the engine tells
//!   `run_rooms` ([`Engine::notify_founded`]).
//! - the new room's side is [`Engine::found_with_gate`]: `room.started
//!   {founding}` and the founders' arrivals, in the new room's own log. So
//!   each room's log still replays alone (R22: the other side is read from
//!   the store, never written twice).
//! - a process that stops between the two halves leaves a room that is
//!   founded but not started ([`founded_unstarted`]); the next `room run`
//!   plans it as [`crate::rooms::Plan::Found`] and starts it, exactly once
//!   (the `rooms` row refuses a second start).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use room_core::event::{Actor, Event};
use room_core::id::{EventId, PersonaId, RoomId, prefix};
use room_core::kinds::{
    DepartReason, EventKind, FoundingLapsed, PersonaDeparted, RoomFounded, SpendOn, WealthSpent,
};
use room_store::{Store, StoreError};

use crate::engine::{Engine, EngineError};

/// The actor of every system event this module records.
pub const ACTOR: &str = "founding";
/// Coins a founding costs, destroyed (plan Global Constraints).
pub const FOUNDING_COINS: u32 = 30;

/// A founding ready to execute: who founds what, and who pays how much.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundOrder {
    pub founding_id: String,
    /// The chosen name (display only; the room's id is `room_<n>`).
    pub name: String,
    pub pitch: String,
    /// The founders, proposer first.
    pub founders: Vec<PersonaId>,
    /// Coins each founder pays.
    pub charges: BTreeMap<PersonaId, u32>,
}

/// Called at step 3 of every day start's settlement with the day's
/// `day.started` id (Task 10's foundings run there; tests use it to open a
/// fixed [`FoundOrder`]). Must be idempotent: a resumed day start calls it
/// again.
pub type FoundingHook = Arc<dyn Fn(&mut Engine, &EventId) -> Result<(), EngineError> + Send + Sync>;

/// Step 3 of [`crate::moves::settle`]: the engine's founding hook, if any.
pub(crate) fn settle(engine: &mut Engine, cause: &EventId) -> Result<(), EngineError> {
    if let Some(hook) = engine.founding_hook() {
        hook(engine, cause)?;
    }
    Ok(())
}

/// A `room.founded` and the room whose log holds it.
#[derive(Debug, Clone)]
pub struct Founded {
    pub home: RoomId,
    pub event_id: EventId,
    pub body: RoomFounded,
}

/// Every `room.founded` of the store, in log order.
fn all_founded(store: &Store) -> Result<Vec<Founded>, StoreError> {
    Ok(store
        .society_events(&["room.founded"], None)?
        .into_iter()
        .filter_map(|e| {
            let home = RoomId::new(e.session_id.as_ref()?.as_str());
            match e.body {
                EventKind::RoomFounded(body) => Some(Founded {
                    home,
                    event_id: e.id,
                    body,
                }),
                _ => None,
            }
        })
        .collect())
}

/// The `room.founded` that names `room` (`None`: it was never founded).
pub fn founded_record(store: &Store, room: &RoomId) -> Result<Option<Founded>, StoreError> {
    Ok(all_founded(store)?
        .into_iter()
        .find(|f| f.body.room == *room))
}

/// Rooms founded and not started (no `rooms` row), in founding order.
pub fn founded_unstarted(store: &Store) -> Result<Vec<RoomId>, StoreError> {
    let held: BTreeSet<RoomId> = store.room_ids()?.into_iter().collect();
    Ok(all_founded(store)?
        .into_iter()
        .map(|f| f.body.room)
        .filter(|r| !held.contains(r))
        .collect())
}

/// The `persona.departed {reason: founded}` events of `home` to `room`, in
/// log order.
pub fn departures_to(
    store: &Store,
    home: &RoomId,
    room: &RoomId,
) -> Result<Vec<Event>, StoreError> {
    Ok(store
        .society_events(&["persona.departed"], Some(home))?
        .into_iter()
        .filter(|e| {
            matches!(&e.body, EventKind::PersonaDeparted(d)
                if d.to == *room && d.reason == DepartReason::Founded)
        })
        .collect())
}

/// `room {room} founded by {founders} from {home}`: what `room run` prints
/// when it starts a founded room. `None` for a room that was not founded.
pub fn founded_line(store: &Store, room: &RoomId) -> Result<Option<String>, StoreError> {
    Ok(founded_record(store, room)?.map(|f| {
        let founders: Vec<&str> = f.body.founders.iter().map(PersonaId::as_str).collect();
        format!(
            "room {room} founded by {} from {}",
            founders.join(", "),
            f.home
        )
    }))
}

/// The first free `room_<n>` (n ≥ 1) over every id the store holds: started
/// rooms and founded ones not started yet.
fn free_room_id(store: &Store) -> Result<RoomId, StoreError> {
    let mut taken: BTreeSet<String> = store
        .room_ids()?
        .into_iter()
        .map(|r| r.as_str().to_owned())
        .collect();
    taken.extend(
        all_founded(store)?
            .into_iter()
            .map(|f| f.body.room.as_str().to_owned()),
    );
    let mut n = 1u32;
    while taken.contains(&format!("room_{n}")) {
        n += 1;
    }
    Ok(RoomId::new(format!("room_{n}")))
}

// v3 Task 9 fix round 1
/// What this room already recorded for `founding_id`: `Some(Some(room))`
/// after its `room.founded`, `Some(None)` after its `founding.lapsed`,
/// `None` when neither.
fn settled(engine: &Engine, founding_id: &str) -> Result<Option<Option<RoomId>>, EngineError> {
    let events = engine
        .store
        .lock()
        .society_events(&["room.founded", "founding.lapsed"], Some(&engine.room_id))?;
    Ok(events.into_iter().find_map(|e| match e.body {
        EventKind::RoomFounded(f) if f.founding_id == founding_id => Some(Some(f.room)),
        EventKind::FoundingLapsed(l) if l.founding_id == founding_id => Some(None),
        _ => None,
    }))
}

/// Records `founding.lapsed {founding_id, reason}`, caused by `cause`.
fn lapse(
    engine: &mut Engine,
    order: &FoundOrder,
    reason: String,
    cause: &EventId,
) -> Result<(), EngineError> {
    let body = EventKind::FoundingLapsed(FoundingLapsed {
        founding_id: order.founding_id.clone(),
        reason,
    });
    engine.append(
        engine
            .event_now(Actor::system(ACTOR), body)
            .caused_by(cause.clone()),
    )?;
    Ok(())
}

/// The home side of a founding (see the module docs). Idempotent by
/// `founding_id` (fix round 1): a founding this room already founded or
/// lapsed returns that outcome and writes nothing. Returns the new
/// room's id, or `None` when the founding lapsed (`founding.lapsed` was
/// recorded and nothing else: no coin moves, nobody leaves):
///
/// - the world already holds `room_cap` living rooms (founded rooms not
///   yet started count): reason `the world already holds {cap} living
///   rooms`;
/// - a founder no longer lives in this room;
/// - a charge is more than its payer's balance (Task 10 checks pledges
///   before it orders; this keeps every balance ≥ 0 whatever the caller).
pub fn open_room(
    engine: &mut Engine,
    order: &FoundOrder,
    cause: &EventId,
) -> Result<Option<RoomId>, EngineError> {
    // Fix round 1: once per founding. A resumed day start may call again;
    // what was recorded stands (the room it founded, or `None` once lapsed).
    if let Some(done) = settled(engine, &order.founding_id)? {
        return Ok(done);
    }
    let (living_rooms, room) = {
        let store = engine.store.lock();
        let mut living: BTreeSet<RoomId> = store.living_room_ids()?.into_iter().collect();
        living.extend(founded_unstarted(&store)?);
        (living.len(), free_room_id(&store)?)
    };
    let cap = engine.room_cap;
    if living_rooms >= usize::try_from(cap).unwrap_or(usize::MAX) {
        let reason = format!("the world already holds {cap} living rooms");
        lapse(engine, order, reason, cause)?;
        return Ok(None);
    }
    let mut left: BTreeMap<PersonaId, i64> = BTreeMap::new();
    for p in &order.founders {
        let lives = engine
            .store
            .lock()
            .living_persona(&engine.room_id, p)?
            .is_some();
        if !lives {
            let reason = format!("{p} no longer lives in {}", engine.room_id);
            lapse(engine, order, reason, cause)?;
            return Ok(None);
        }
        left.insert(p.clone(), crate::wealth::try_balance(engine, p)?.max(0));
    }
    for (p, amount) in &order.charges {
        let Some(balance) = left.get_mut(p) else {
            let reason = format!("{p} pays but is not a founder");
            lapse(engine, order, reason, cause)?;
            return Ok(None);
        };
        if i64::from(*amount) > *balance {
            let reason = format!("{p} cannot pay {amount} coins (holds {balance})");
            lapse(engine, order, reason, cause)?;
            return Ok(None);
        }
        *balance -= i64::from(*amount);
    }
    let actor = || Actor::system(ACTOR);
    let mut events = vec![];
    // Charges in founder order (the proposer first).
    for p in &order.founders {
        let Some(amount) = order.charges.get(p).copied().filter(|a| *a > 0) else {
            continue;
        };
        events.push(
            engine
                .event_now(
                    actor(),
                    EventKind::WealthSpent(WealthSpent {
                        by: p.clone(),
                        amount,
                        on: SpendOn::Founding,
                        ref_id: Some(order.founding_id.clone()),
                    }),
                )
                .caused_by(cause.clone()),
        );
    }
    for p in &order.founders {
        let coins = left.get(p).copied().unwrap_or(0);
        events.push(
            engine
                .event_now(
                    actor(),
                    EventKind::PersonaDeparted(PersonaDeparted {
                        persona_id: p.clone(),
                        to: room.clone(),
                        reason: DepartReason::Founded,
                        move_id: engine.ids().next_id(prefix::MOVE),
                        coins: u32::try_from(coins).unwrap_or(u32::MAX),
                        day: engine.day,
                    }),
                )
                .caused_by(cause.clone()),
        );
    }
    // R19: the new room's seed, drawn from the home's.
    let rng_seed = crate::rng::draw_seed(engine.rng_seed, &["found", &order.founding_id]);
    events.push(
        engine
            .event_now(
                actor(),
                EventKind::RoomFounded(RoomFounded {
                    founding_id: order.founding_id.clone(),
                    room: room.clone(),
                    name: order.name.clone(),
                    pitch: order.pitch.clone(),
                    founders: order.founders.clone(),
                    paid: order
                        .charges
                        .iter()
                        .filter(|(_, a)| **a > 0)
                        .map(|(p, a)| (p.clone(), *a))
                        .collect(),
                    rng_seed,
                }),
            )
            .caused_by(cause.clone()),
    );
    engine.store.lock().append_all(events)?;
    engine.notify_founded(room.clone());
    Ok(Some(room))
}
