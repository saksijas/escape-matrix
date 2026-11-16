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
//! - v4 Task 5 (design §5): act `endow {founding, amount}` records
//!   `founding.endowed`, a promise; [`open_room`] pays the sum, at most the
//!   treasury, as the debit half `treasury` → `{"room": new}` in its one
//!   transaction, and the new room's start writes the credit half
//!   ([`endowment_credits`]). A founding that lapses pays nothing.
//!   `found_room` refuses a living room's name and states the room count.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use room_core::event::{Actor, Event};
use room_core::id::{EventId, PersonaId, RoomId, VoteId, prefix}; // v4 Task 5: VoteId
use room_core::kinds::{
    Account, DepartReason, EventKind, FoundingEndowed, FoundingJoined, FoundingLapsed,
    FoundingProposed, PaySide, PersonaDeparted, RoomFounded, SpendOn, ToolOutcome, WealthPaid,
    WealthSpent,
}; // v4 Task 5: Account, FoundingEndowed, PaySide, WealthPaid
use room_store::{Store, StoreError};
use room_tools::tools::{
    FOUND_NAME_MAX, FOUND_PITCH_MAX, FOUND_ROOM, FOUND_WITH_MAX, JOIN_FOUNDING, example,
};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::prompt::one_line;
use crate::votes::CallSite;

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

/// A TEST seam, kept from Task 9: called at step 3 of every day start's
/// settlement, before the real foundings ([`settle`]), with the day's
/// `day.started` id (Task 9's tests use it to open a fixed [`FoundOrder`]).
/// Must be idempotent: a resumed day start calls it again. Production runs
/// never set it.
pub type FoundingHook = Arc<dyn Fn(&mut Engine, &EventId) -> Result<(), EngineError> + Send + Sync>;

/// Step 3 of [`crate::moves::settle`] (v3 Task 10): the test hook, if any,
/// then every open founding of this room: ready (R17) → [`open_room`];
/// not ready and `today >= proposed day + FOUNDING_DAYS` → lapsed; a
/// founder retired, departed or away → lapsed.
pub(crate) fn settle(engine: &mut Engine, cause: &EventId) -> Result<(), EngineError> {
    // v3 Task 10
    if let Some(hook) = engine.founding_hook() {
        hook(engine, cause)?;
    }
    if !engine.society.neighbours {
        return Ok(());
    }
    let today = engine.day;
    for f in open_foundings(engine)? {
        let order = f.order();
        let mut gone = None;
        for p in &order.founders {
            let lives = engine
                .store
                .lock()
                .living_persona(&engine.room_id, p)?
                .is_some();
            if !lives {
                gone = Some(format!("{p} no longer lives in {}", engine.room_id));
                break;
            }
            if crate::envoys::is_away(engine, p)? {
                gone = Some(format!("{p} is away as an envoy"));
                break;
            }
        }
        if let Some(reason) = gone {
            lapse(engine, &order, reason, cause)?;
            continue;
        }
        if f.ready() {
            open_room(engine, &order, cause)?;
        } else if today >= f.proposed.day + FOUNDING_DAYS {
            let reason = f.not_ready_reason();
            lapse(engine, &order, reason, cause)?;
        }
    }
    Ok(())
}

// v3 Task 10
/// Days a founding waits for its co-founders and pledges.
pub const FOUNDING_DAYS: u32 = 2;

// v3 Task 10
/// A founding proposed in this room that neither founded nor lapsed.
#[derive(Debug, Clone)]
pub struct OpenFounding {
    pub proposed: FoundingProposed,
    pub proposer: PersonaId,
    /// `(persona, pledge)` of each join, in join order.
    pub joins: Vec<(PersonaId, u32)>,
}

impl OpenFounding {
    /// The proposer, then everyone it named.
    pub fn founders(&self) -> Vec<PersonaId> {
        std::iter::once(self.proposer.clone())
            .chain(self.proposed.with.iter().cloned())
            .collect()
    }

    fn joined(&self, p: &PersonaId) -> bool {
        self.joins.iter().any(|(j, _)| j == p)
    }

    /// Everyone named has joined.
    fn all_joined(&self) -> bool {
        self.proposed.with.iter().all(|p| self.joined(p))
    }

    fn pledged(&self) -> u32 {
        self.proposed.pledge + self.joins.iter().map(|(_, c)| *c).sum::<u32>()
    }

    /// R17: every named co-founder joined and the pledges cover the cost.
    pub fn ready(&self) -> bool {
        self.all_joined() && self.pledged() >= FOUNDING_COINS
    }

    fn not_ready_reason(&self) -> String {
        let missing: Vec<&str> = self
            .proposed
            .with
            .iter()
            .filter(|p| !self.joined(p))
            .map(PersonaId::as_str)
            .collect();
        if missing.is_empty() {
            format!("pledges cover {} of {FOUNDING_COINS} coins", self.pledged())
        } else {
            format!("{} did not join", missing.join(", "))
        }
    }

    /// The order that opens it: proposer first, then joiners in join order,
    /// each paying `min(pledge, 30 - charged)`.
    fn order(&self) -> FoundOrder {
        let mut charged = 0u32;
        let mut charges = BTreeMap::new();
        let pledges = std::iter::once((self.proposer.clone(), self.proposed.pledge))
            .chain(self.joins.iter().cloned());
        for (p, pledge) in pledges {
            let pay = pledge.min(FOUNDING_COINS - charged);
            charged += pay;
            charges.insert(p, pay);
        }
        FoundOrder {
            founding_id: self.proposed.founding_id.clone(),
            name: self.proposed.name.clone(),
            pitch: self.proposed.pitch.clone(),
            founders: self.founders(),
            charges,
        }
    }
}

// v3 Task 10
/// This room's open foundings, in proposal order.
pub fn open_foundings(engine: &Engine) -> Result<Vec<OpenFounding>, EngineError> {
    let events = engine.store.lock().society_events(
        &[
            "founding.proposed",
            "founding.joined",
            "founding.lapsed",
            "room.founded",
        ],
        Some(&engine.room_id),
    )?;
    let mut out: Vec<OpenFounding> = vec![];
    let mut closed: BTreeSet<String> = BTreeSet::new();
    for e in events {
        match e.body {
            EventKind::FoundingProposed(proposed) => out.push(OpenFounding {
                proposer: PersonaId::new(e.actor.id.clone()),
                proposed,
                joins: vec![],
            }),
            EventKind::FoundingJoined(j) => {
                if let Some(f) = out
                    .iter_mut()
                    .find(|f| f.proposed.founding_id == j.founding_id)
                {
                    f.joins.push((j.persona, j.pledge));
                }
            }
            EventKind::FoundingLapsed(l) => {
                closed.insert(l.founding_id);
            }
            EventKind::RoomFounded(f) => {
                closed.insert(f.founding_id);
            }
            _ => {}
        }
    }
    out.retain(|f| !closed.contains(&f.proposed.founding_id));
    Ok(out)
}

// v3 Task 10
/// The invitations `persona` has not answered, as prompt lines: `{Name}
/// invites you to found "{name}" with {names} (founding {id}): {pitch}`,
/// one per open founding that names it and that it has not joined.
/// `{names}`: the proposer, then the other invitees (not `persona`).
pub fn invitation_lines(
    engine: &Engine,
    persona: &PersonaId,
) -> Result<Vec<crate::prompt::InviteLine>, EngineError> {
    if !engine.society.neighbours {
        return Ok(vec![]);
    }
    let name_of = |id: &PersonaId| -> Result<String, EngineError> {
        Ok(engine
            .store
            .lock()
            .living_persona(&engine.room_id, id)?
            .map_or_else(|| id.to_string(), |p| p.name))
    };
    let mut out = vec![];
    for f in open_foundings(engine)? {
        if !f.proposed.with.contains(persona) || f.joined(persona) {
            continue;
        }
        // v3 final fix wave (M1): its co-founders are the proposer and the
        // other invitees, never the invitee itself.
        let names = std::iter::once(&f.proposer)
            .chain(f.proposed.with.iter().filter(|p| *p != persona))
            .map(&name_of)
            .collect::<Result<Vec<_>, _>>()?;
        out.push(crate::prompt::InviteLine {
            from: name_of(&f.proposer)?,
            room_name: f.proposed.name.clone(),
            names,
            founding_id: f.proposed.founding_id.clone(),
            pitch: f.proposed.pitch.clone(),
        });
    }
    Ok(out)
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

// v3 final fix wave (M5)
/// One line per room founded and not started: `room start` and `room
/// resume` run one room with no factory, so a founding they settle waits
/// for the next `room run`; they print these lines so it is not silent.
pub fn waiting_lines(store: &Store) -> Result<Vec<String>, StoreError> {
    let mut out = vec![];
    for room in founded_unstarted(store)? {
        if let Some(line) = founded_line(store, &room)? {
            out.push(format!("{line}; it starts at the next `room run`"));
        }
    }
    Ok(out)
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
    // v4 review fix: two foundings proposed with one name before either
    // was founded both passed `found_room`'s check; the later one lapses
    // here. (Checked at the founding, not by counting open proposals in
    // `name_taken`: a proposal that never passes would hold the name.)
    let taken = name_taken(&engine.store.lock(), &order.name)?;
    if let Some(taken) = taken {
        let reason = format!(
            "a living room is already named \"{}\"",
            one_line(&cap_str(&taken))
        );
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
    // v4 Task 5 (design §5): the endowments, at most what the treasury
    // holds now, leave in the same transaction (the debit half); the new
    // room's start writes the credit half ([`endowment_credits`]).
    if let Some(debit) = endowment_debit(engine, order, &room, cause)? {
        events.push(debit);
    }
    engine.store.lock().append_all(events)?;
    engine.notify_founded(room.clone());
    Ok(Some(room))
}

// v3 Task 10
fn message(text: String) -> Value {
    json!({ "message": text })
}

// v3 Task 10
fn failed(text: String) -> Result<(ToolOutcome, Value), EngineError> {
    Ok((ToolOutcome::Failed, message(text)))
}

// v3 Task 10
/// A pledge: `coins`, a whole number from 0 up to the caller's balance.
fn pledge_of(
    engine: &Engine,
    site: &CallSite<'_>,
    tool: &str,
    args: &Value,
    done: &str,
) -> Result<Result<u32, String>, EngineError> {
    let shape = format!("{tool} {}", example(tool));
    let Some(n) = args.get("coins").and_then(Value::as_i64) else {
        return Ok(Err(format!(
            "{tool} needs `coins`, a whole number; {done}. Call it like {shape}."
        )));
    };
    let balance = crate::wealth::try_balance(engine, site.persona)?;
    if n < 0 || n > balance {
        return Ok(Err(format!(
            "You pledged {n} coins and you hold {balance}; a pledge is 0 up to your balance, so \
             {done}."
        )));
    }
    Ok(Ok(u32::try_from(n).unwrap_or(u32::MAX)))
}

// v3 Task 10
/// Whether `persona` is in an open founding: it proposed one, is named in
/// one, or joined one.
fn in_open_founding(engine: &Engine, persona: &PersonaId) -> Result<Option<String>, EngineError> {
    Ok(open_foundings(engine)?
        .into_iter()
        .find(|f| f.proposer == *persona || f.proposed.with.contains(persona))
        .map(|f| f.proposed.founding_id))
}

// v3 Task 10
/// A deferred `found_room`: records `founding.proposed {pledge}`.
pub(crate) fn found_room(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    let done = "nothing was proposed";
    let shape = format!("{FOUND_ROOM} {}", example(FOUND_ROOM));
    if !engine.society.neighbours {
        return failed(format!(
            "There are no other rooms here, so {FOUND_ROOM} did nothing."
        ));
    }
    if crate::envoys::guest_seat(engine, site.persona)?.is_some() {
        return failed(format!("A guest cannot found a room, so {done}."));
    }
    let text = |k: &str| {
        args.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let (name, pitch) = (text("name"), text("pitch"));
    // v3 final fix wave (I1): the name and the pitch reach other rooms'
    // prompts (the neighbours block, invitations): one line, no control
    // characters (line breaks, U+2028/U+2029 included).
    for (what, s) in [("name", &name), ("pitch", &pitch)] {
        if s.chars().any(is_control) {
            return failed(format!(
                "The {what} must be one line with no control characters, so {done}."
            ));
        }
    }
    let chars = name.chars().count();
    if !(1..=FOUND_NAME_MAX).contains(&chars) {
        return failed(format!(
            "The name must be 1 to {FOUND_NAME_MAX} characters, not {chars}, so {done}."
        ));
    }
    let chars = pitch.chars().count();
    if chars > FOUND_PITCH_MAX {
        return failed(format!(
            "The pitch must be at most {FOUND_PITCH_MAX} characters, not {chars}, so {done}."
        ));
    }
    // v4 Task 5 (design §5): a living room's name is refused.
    if let Some(taken) = name_taken(&engine.store.lock(), &name)? {
        return failed(format!(
            "A living room is already named \"{}\"; {done}.",
            one_line(&cap_str(&taken))
        ));
    }
    // The cap counts rooms founded and not yet started, as `open_room` does.
    let (living, cap) = {
        let store = engine.store.lock();
        let mut rooms: BTreeSet<RoomId> = store.living_room_ids()?.into_iter().collect();
        rooms.extend(founded_unstarted(&store)?);
        (rooms.len(), engine.room_cap)
    };
    if living >= usize::try_from(cap).unwrap_or(usize::MAX) {
        return failed(format!(
            "Nothing was proposed: the world already holds {cap} living rooms."
        ));
    }
    if let Some(id) = in_open_founding(engine, site.persona)? {
        return failed(format!("You are already in founding {id}, so {done}."));
    }
    let named: Vec<String> = match args.get("with") {
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| v.as_str().unwrap_or_default().trim().to_owned())
            .collect(),
        _ => vec![],
    };
    if !(1..=FOUND_WITH_MAX).contains(&named.len()) {
        return failed(format!(
            "`with` must name 1 to {FOUND_WITH_MAX} residents of this room, not {}, so {done}. \
             Call it like {shape}.",
            named.len()
        ));
    }
    let mut with: Vec<PersonaId> = vec![];
    for id in &named {
        let who = PersonaId::new(id.clone());
        if who == *site.persona || with.contains(&who) {
            return failed(format!(
                "`with` must name other residents, each once; {} does not fit, so {done}.",
                one_line(&cap_str(id))
            ));
        }
        let lives = engine
            .store
            .lock()
            .living_persona(&engine.room_id, &who)?
            .is_some();
        if !lives {
            return failed(format!(
                "There is no one in the room with the id {}, so {done}.",
                one_line(&cap_str(id))
            ));
        }
        if crate::envoys::is_away(engine, &who)? {
            return failed(format!("{who} is away as an envoy, so {done}."));
        }
        with.push(who);
    }
    let pledge = match pledge_of(engine, site, FOUND_ROOM, args, done)? {
        Ok(n) => n,
        Err(m) => return failed(m),
    };
    let founding_id = engine.ids().next_id(prefix::FOUNDING);
    let day = engine.day;
    engine.append(
        engine
            .event_now(
                site.actor.clone(),
                EventKind::FoundingProposed(FoundingProposed {
                    founding_id: founding_id.clone(),
                    name: name.clone(),
                    pitch,
                    with: with.clone(),
                    pledge,
                    day,
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone()),
    )?;
    let names: Vec<String> = with.iter().map(ToString::to_string).collect();
    Ok((
        ToolOutcome::Ok,
        json!({
            "message": format!(
                "Founding {founding_id} of \"{}\" is proposed with {}. You pledged {pledge} \
                 coins; nothing is charged unless it is founded. A room costs \
                 {FOUNDING_COINS} coins in all. It is founded at the next day start if everyone \
                 named joins and the pledges cover {FOUNDING_COINS} coins, and it lapses on day \
                 {} otherwise. {}", // v4 Task 5: the room count
                one_line(&cap_str(&name)),
                names.join(", "),
                day + FOUNDING_DAYS,
                room_count_fact(living, cap)
            ),
            "founding_id": founding_id,
        }),
    ))
}

// v3 Task 10
/// A deferred `join_founding`: records `founding.joined`.
pub(crate) fn join_founding(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    let done = "nothing was joined";
    if !engine.society.neighbours {
        return failed(format!(
            "There are no other rooms here, so {JOIN_FOUNDING} did nothing."
        ));
    }
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let Some(f) = open_foundings(engine)?
        .into_iter()
        .find(|f| f.proposed.founding_id == id)
    else {
        return failed(format!(
            "There is no open founding {}, so {done}.",
            one_line(&cap_str(&id))
        ));
    };
    if !f.proposed.with.contains(site.persona) {
        return failed(format!("Founding {id} does not name you, so {done}."));
    }
    if f.joined(site.persona) {
        return failed(format!("You already joined founding {id}, so {done}."));
    }
    let pledge = match pledge_of(engine, site, JOIN_FOUNDING, args, done)? {
        Ok(n) => n,
        Err(m) => return failed(m),
    };
    engine.append(
        engine
            .event_now(
                site.actor.clone(),
                EventKind::FoundingJoined(FoundingJoined {
                    founding_id: id.clone(),
                    persona: site.persona.clone(),
                    pledge,
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone()),
    )?;
    Ok((
        ToolOutcome::Ok,
        message(format!(
            "You joined founding {id} and pledged {pledge} coins; nothing is charged unless it is \
             founded."
        )),
    ))
}

// v3 final fix wave (I1)
/// A control character, or a line or paragraph separator.
fn is_control(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

// v3 Task 10
fn cap_str(s: &str) -> String {
    crate::prompt::cap(s)
}

// v3 Task 10
/// The day-1 immigrant of a room founded by exactly two: a room that has
/// `room.started.founding`, is on day 1, holds exactly two residents and
/// has no birth yet gets one `birth::immigrant_for_founding`, caused by its
/// `room.started`. Idempotent (skipped once the room has a birth).
pub async fn day_one_immigrant(engine: &mut Engine) -> Result<(), EngineError> {
    if !engine.society.neighbours || engine.day != 1 {
        return Ok(());
    }
    let started = {
        let store = engine.store.lock();
        if founded_record(&store, &engine.room_id)?.is_none() {
            return Ok(());
        }
        if store.living_personas(&engine.room_id)?.len() != 2 {
            return Ok(());
        }
        if !store
            .society_events(&["persona.born"], Some(&engine.room_id))?
            .is_empty()
        {
            return Ok(());
        }
        store
            .society_events(&["room.started"], Some(&engine.room_id))?
            .into_iter()
            .next()
            .map(|e| e.id)
    };
    let Some(cause) = started else {
        return Ok(());
    };
    crate::birth::immigrant_for_founding(engine, cause).await?;
    Ok(())
}

// ------------------------------------------------------- v4 Task 5

// v4 Task 5 (design §5)
/// The memo of an endowment's two halves.
fn endowment_memo(founding_id: &str) -> String {
    format!("endowment of founding {founding_id}")
}

// v4 Task 5
/// Whether `endow {founding, amount}` holds now (at proposal and again at
/// the close): neighbours on, an open founding of this room, at least 1
/// coin. The treasury is not checked here: what it holds when the
/// founding is founded is paid, at most (design §12).
pub(crate) fn check_endow(
    engine: &Engine,
    founding: &str,
    amount: u32,
) -> Result<Result<(), String>, EngineError> {
    if !engine.society.neighbours {
        return Ok(Err(crate::ties::NO_OTHER_ROOMS.to_owned()));
    }
    let open = open_foundings(engine)?
        .into_iter()
        .any(|f| f.proposed.founding_id == founding);
    if !open {
        return Ok(Err(format!(
            "There is no open founding {} in this room",
            one_line(&cap_str(founding))
        )));
    }
    if amount < 1 {
        return Ok(Err("An endowment is at least 1 coin".to_owned()));
    }
    Ok(Ok(()))
}

// v4 Task 5
/// A passed `endow`: `founding.endowed`, a promise; coins move only if the
/// founding is founded ([`open_room`]).
pub(crate) fn endow(
    engine: &mut Engine,
    vote_id: &VoteId,
    founding: &str,
    amount: u32,
    cause: &EventId,
) -> Result<(), EngineError> {
    let body = EventKind::FoundingEndowed(FoundingEndowed {
        founding_id: founding.to_owned(),
        vote_id: vote_id.clone(),
        amount,
    });
    engine.append(
        engine
            .event_now(Actor::system(ACTOR), body)
            .caused_by(cause.clone()),
    )?;
    Ok(())
}

// v4 Task 5
/// The sum of this room's endowments of `founding_id`.
fn endowed(engine: &Engine, founding_id: &str) -> Result<u64, EngineError> {
    Ok(engine
        .store
        .lock()
        .society_events(&["founding.endowed"], Some(&engine.room_id))?
        .into_iter()
        .filter_map(|e| match e.body {
            EventKind::FoundingEndowed(f) if f.founding_id == founding_id => {
                Some(u64::from(f.amount))
            }
            _ => None,
        })
        .sum())
}

// v4 Task 5
/// The debit half of `order`'s endowments, unappended: `treasury` →
/// `{"room": room}`, the sum of the endowments, at most what the treasury
/// holds now. `None` when nothing is endowed or the treasury is empty.
fn endowment_debit(
    engine: &Engine,
    order: &FoundOrder,
    room: &RoomId,
    cause: &EventId,
) -> Result<Option<room_core::event::NewEvent>, EngineError> {
    let promised = endowed(engine, &order.founding_id)?;
    if promised == 0 {
        return Ok(None);
    }
    let held = engine
        .store
        .lock()
        .balance(&engine.room_id, &Account::Treasury)?;
    let amount = promised.min(u64::try_from(held.max(0)).unwrap_or(0));
    let amount = u32::try_from(amount).unwrap_or(u32::MAX);
    if amount == 0 {
        return Ok(None);
    }
    Ok(Some(
        engine
            .event_now(
                Actor::system(crate::wealth::ACTOR),
                EventKind::WealthPaid(WealthPaid {
                    transfer_id: engine.ids().next_id(prefix::TRANSFER),
                    from: Account::Treasury,
                    to: Account::Room(room.clone()),
                    amount,
                    memo: endowment_memo(&order.founding_id),
                    side: PaySide::Debit,
                }),
            )
            .caused_by(cause.clone()),
    ))
}

// v4 Task 5
/// The credit halves the new room `room` writes at its start, one per
/// debit half `home` wrote to it (`treasury` → `{"room": room}`): `{"room":
/// home}` → `treasury`, same `transfer_id` and amount, caused by `cause`
/// (its `room.started`).
pub(crate) fn endowment_credits(
    engine: &Engine,
    home: &RoomId,
    cause: &EventId,
) -> Result<Vec<room_core::event::NewEvent>, EngineError> {
    let room = engine.room_id.clone();
    let debits = engine
        .store
        .lock()
        .society_events(&["wealth.paid"], Some(home))?;
    Ok(debits
        .into_iter()
        .filter_map(|e| match e.body {
            EventKind::WealthPaid(p)
                if p.side == PaySide::Debit
                    && p.from == Account::Treasury
                    && p.to == Account::Room(room.clone()) =>
            {
                Some(p)
            }
            _ => None,
        })
        .map(|p| {
            engine
                .event_now(
                    Actor::system(crate::wealth::ACTOR),
                    EventKind::WealthPaid(WealthPaid {
                        transfer_id: p.transfer_id,
                        from: Account::Room(home.clone()),
                        to: Account::Treasury,
                        amount: p.amount,
                        memo: p.memo,
                        side: PaySide::Credit,
                    }),
                )
                .caused_by(cause.clone())
        })
        .collect())
}

// v4 Task 5 (design §5, §12)
/// The chosen name of a living room (or one founded and not started) that
/// equals `name`, trimmed and case-insensitive.
fn name_taken(store: &Store, name: &str) -> Result<Option<String>, StoreError> {
    let want = name.trim().to_lowercase();
    let mut names: Vec<String> = vec![];
    for room in store.living_room_ids()? {
        names.extend(store.room_name(&room)?);
    }
    let held: BTreeSet<RoomId> = store.room_ids()?.into_iter().collect();
    names.extend(
        all_founded(store)?
            .into_iter()
            .filter(|f| !held.contains(&f.body.room))
            .map(|f| f.body.name),
    );
    Ok(names.into_iter().find(|n| n.trim().to_lowercase() == want))
}

// v4 Task 5 (design §13)
/// The room count against the cap, as a fact: `The world holds 1 room, its
/// limit is 3; a founding is founded only if one is free at the next day
/// start.`
fn room_count_fact(rooms: usize, cap: u32) -> String {
    let noun = if rooms == 1 { "room" } else { "rooms" };
    format!(
        "The world holds {rooms} {noun}, its limit is {cap}; a founding is founded only if one \
         is free at the next day start."
    )
}
