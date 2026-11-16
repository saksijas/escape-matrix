//! v4 Task 2 (v4 design §1, §6, §9, §13): ties between rooms.
//!
//! - `open_ties {room}` (an act, voted like every act, [`crate::acts`]):
//!   at the pass, if `room` has a live offer to this room, `ties.opened`
//!   in both logs in one transaction; otherwise `ties.offered` in this log.
//!   An offer is live for [`TIE_WINDOW_DAYS`] of the offering room's own
//!   days.
//! - `close_ties {room}`: `ties.closed` in both logs, one transaction.
//! - [`settle`] runs in every day start's settlement
//!   ([`crate::moves::settle`]): this room's offers lapse (`ties.lapsed`)
//!   when their window is over or the other room has ended.
//!
//! Ties are folded from the log (no table), so a replay and a resume
//! agree. Everything here sits behind `[society] neighbours = true`.
//! Whichever of two same-beat offers closes second opens the tie; the
//! first finds no counter-offer and only records its own offer.

use std::collections::BTreeSet;

use room_core::event::{Actor, Event};
use room_core::id::{EventId, RoomId, VoteId, prefix};
use room_core::kinds::{
    EventKind, TIE_WINDOW_DAYS, TiesClosed, TiesLapsed, TiesOffered, TiesOpened,
};
use room_store::{Store, StoreError};

use crate::engine::{Engine, EngineError};
use crate::envoys::home_event;
use crate::prompt::{cap, one_line};

/// The actor of every system event this module records.
pub const ACTOR: &str = "ties";
/// Said when ties are asked for in a room that has no neighbours.
pub const NO_OTHER_ROOMS: &str = "There are no other rooms here";

/// A tie's id (`tie_…`).
pub type TieId = String;

/// An offer to tie as the log has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// The offering room (whose log holds `ties.offered`).
    pub from: RoomId,
    pub offer_id: String,
    pub vote_id: VoteId,
    /// The room the offer is made to.
    pub to: RoomId,
    /// The offering room's day when it was offered.
    pub day: u32,
}

impl Offer {
    /// The last of the offering room's days the offer is live on.
    pub fn last_day(&self) -> u32 {
        self.day + TIE_WINDOW_DAYS - 1
    }
}

/// A tie as seen from one room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tie {
    pub tie_id: TieId,
    /// The other room.
    pub other: RoomId,
    /// The day of `ties.opened` in the other room's log: "since its day".
    pub since_other_day: Option<u32>,
}

fn room_of(e: &Event) -> Option<RoomId> {
    e.session_id.as_ref().map(|s| RoomId::new(s.as_str()))
}

/// Every room's tie events, folded.
#[derive(Debug, Default)]
struct State {
    offers: Vec<Offer>,
    /// `(log room, event day, fact)`, one row per half.
    opened: Vec<(RoomId, Option<u32>, TiesOpened)>,
    lapsed: BTreeSet<String>,
    closed: BTreeSet<TieId>,
}

impl State {
    fn read(store: &Store) -> Result<Self, StoreError> {
        let events = store.society_events(
            &["ties.offered", "ties.opened", "ties.lapsed", "ties.closed"],
            None,
        )?;
        let mut out = Self::default();
        for e in events {
            let Some(room) = room_of(&e) else { continue };
            let day = e.day;
            match e.body {
                EventKind::TiesOffered(TiesOffered {
                    offer_id,
                    vote_id,
                    room: to,
                    day,
                }) => out.offers.push(Offer {
                    from: room,
                    offer_id,
                    vote_id,
                    to,
                    day,
                }),
                EventKind::TiesOpened(o) => out.opened.push((room, day, o)),
                EventKind::TiesLapsed(TiesLapsed { offer_id, .. }) => {
                    out.lapsed.insert(offer_id);
                }
                EventKind::TiesClosed(TiesClosed { tie_id, .. }) => {
                    out.closed.insert(tie_id);
                }
                _ => {}
            }
        }
        Ok(out)
    }

    fn consumed(&self, offer_id: &str) -> bool {
        self.opened
            .iter()
            .any(|(_, _, o)| o.offers.iter().any(|x| x == offer_id))
    }

    /// Offers neither lapsed nor turned into a tie, oldest first.
    fn live_offers(&self) -> impl Iterator<Item = &Offer> {
        self.offers
            .iter()
            .filter(|o| !self.lapsed.contains(&o.offer_id) && !self.consumed(&o.offer_id))
    }

    /// The tie between `a` and `b`, if one is open.
    fn tie(&self, a: &RoomId, b: &RoomId) -> Option<&TiesOpened> {
        self.opened.iter().map(|(_, _, o)| o).find(|o| {
            !self.closed.contains(&o.tie_id) && o.rooms.contains(a) && o.rooms.contains(b)
        })
    }
}

/// The open tie between `a` and `b`, if any. v4 Task 3: a store error is
/// an error, not "no tie".
pub fn tied(store: &Store, a: &RoomId, b: &RoomId) -> Result<Option<TieId>, StoreError> {
    let state = State::read(store)?;
    Ok(state.tie(a, b).map(|o| o.tie_id.clone()))
}

// v4 Task 3 (Task 2 review): a tie to a room that later ended stays open
// in the log; every move across a tie also needs the other room living.
/// The open tie between `me` and `other` while `other` is a living room
/// other than `me`: what a board post, a payment or a loan across a tie
/// and `pay_room` need.
pub fn tied_living(
    store: &Store,
    me: &RoomId,
    other: &RoomId,
) -> Result<Option<TieId>, StoreError> {
    if me == other || !store.living_room_ids()?.contains(other) {
        return Ok(None);
    }
    tied(store, me, other)
}

/// Every open tie of `room`, oldest first.
pub fn ties_of(store: &Store, room: &RoomId) -> Result<Vec<Tie>, StoreError> {
    let state = State::read(store)?;
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut out = vec![];
    for (_, _, o) in &state.opened {
        if state.closed.contains(&o.tie_id) || !o.rooms.contains(room) || !seen.insert(&o.tie_id) {
            continue;
        }
        let Some(other) = o.rooms.iter().find(|r| *r != room) else {
            continue;
        };
        let since_other_day = state
            .opened
            .iter()
            .find(|(log, _, x)| log == other && x.tie_id == o.tie_id)
            .and_then(|(_, day, _)| *day);
        out.push(Tie {
            tie_id: o.tie_id.clone(),
            other: other.clone(),
            since_other_day,
        });
    }
    Ok(out)
}

/// The live offers made to `room` by a living room, oldest first.
pub fn incoming_offers(store: &Store, room: &RoomId) -> Result<Vec<Offer>, StoreError> {
    let state = State::read(store)?;
    let living = store.living_room_ids()?;
    Ok(state
        .live_offers()
        .filter(|o| o.to == *room && living.contains(&o.from))
        .cloned()
        .collect())
}

fn flat(room: &RoomId) -> String {
    one_line(&cap(room.as_str()))
}

/// The refusal for a room that is this room or not living, if it is one.
fn other_room(engine: &Engine, room: &RoomId) -> Result<Result<(), String>, EngineError> {
    let me = &engine.room_id;
    if !engine.society.neighbours {
        return Ok(Err(NO_OTHER_ROOMS.to_owned()));
    }
    let living = engine.store.lock().living_room_ids()?;
    let others: Vec<String> = living
        .iter()
        .filter(|r| *r != me)
        .map(ToString::to_string)
        .collect();
    if others.is_empty() {
        return Ok(Err(NO_OTHER_ROOMS.to_owned()));
    }
    if room == me {
        return Ok(Err(format!(
            "{me} is this room; ties are with another room"
        )));
    }
    if !living.contains(room) {
        return Ok(Err(format!(
            "There is no room {} to tie with (the other rooms are {})",
            flat(room),
            others.join(", ")
        )));
    }
    Ok(Ok(()))
}

/// Whether this room may offer ties to `room` now (at proposal and again
/// at the close): `Ok(Err(reason))` is a plain refusal.
pub(crate) fn check_open(
    engine: &Engine,
    room: &RoomId,
) -> Result<Result<(), String>, EngineError> {
    if let Err(reason) = other_room(engine, room)? {
        return Ok(Err(reason));
    }
    let state = State::read(&engine.store.lock())?;
    if state.tie(&engine.room_id, room).is_some() {
        return Ok(Err(format!("This room is already tied to {}", flat(room))));
    }
    if state
        .live_offers()
        .any(|o| o.from == engine.room_id && o.to == *room)
    {
        return Ok(Err(format!(
            "This room has already offered ties to {}",
            flat(room)
        )));
    }
    Ok(Ok(()))
}

/// Whether this room may close its tie with `room` now.
pub(crate) fn check_close(
    engine: &Engine,
    room: &RoomId,
) -> Result<Result<(), String>, EngineError> {
    if !engine.society.neighbours {
        return Ok(Err(NO_OTHER_ROOMS.to_owned()));
    }
    let living = engine.store.lock().living_room_ids()?;
    let state = State::read(&engine.store.lock())?;
    if !living.contains(room) || state.tie(&engine.room_id, room).is_none() {
        return Ok(Err(format!("{} is not tied to this room", flat(room))));
    }
    // v4 final review: the tie of two rooms that agreed to merge stays.
    if let Some(a) = crate::merge::pending(&engine.store.lock(), &engine.room_id)?
        && (a.host == *room || a.absorbed == *room)
    {
        return Ok(Err(format!(
            "This room has agreed to merge with {room}; its tie with {room} stays until the \
             merge is carried out"
        )));
    }
    Ok(Ok(()))
}

/// A passed `open_ties`: opens the tie if `room` has a live offer to this
/// room, else records this room's offer. Records only what is missing.
pub(crate) fn open(
    engine: &mut Engine,
    vote: &VoteId,
    room: &RoomId,
    cause: &EventId,
) -> Result<(), EngineError> {
    let me = engine.room_id.clone();
    let (state, living) = {
        let store = engine.store.lock();
        (State::read(&store)?, store.living_room_ids()?)
    };
    if state.tie(&me, room).is_some() || !living.contains(room) {
        return Ok(());
    }
    if let Some(theirs) = state.live_offers().find(|o| o.from == *room && o.to == me) {
        let mut rooms = vec![me.clone(), room.clone()];
        rooms.sort();
        let body = EventKind::TiesOpened(TiesOpened {
            tie_id: engine.ids().next_id(prefix::TIE),
            rooms,
            offers: vec![theirs.offer_id.clone()],
        });
        let mine = engine
            .event_now(Actor::system(ACTOR), body.clone())
            .caused_by(cause.clone());
        let other = home_event(engine, room, Actor::system(ACTOR), body)?;
        engine.store.lock().append_all(vec![mine, other])?;
        return Ok(());
    }
    if state
        .live_offers()
        .any(|o| o.from == me && o.to == *room && o.vote_id == *vote)
        || state
            .offers
            .iter()
            .any(|o| o.vote_id == *vote && o.from == me)
    {
        return Ok(());
    }
    let body = EventKind::TiesOffered(TiesOffered {
        offer_id: engine.ids().next_id(prefix::OFFER),
        vote_id: vote.clone(),
        room: room.clone(),
        day: engine.day,
    });
    engine.append(
        engine
            .event_now(Actor::system(ACTOR), body)
            .caused_by(cause.clone()),
    )?;
    Ok(())
}

/// A passed `close_ties`: `ties.closed` in both logs, one transaction.
pub(crate) fn close(
    engine: &mut Engine,
    vote: &VoteId,
    room: &RoomId,
    cause: &EventId,
) -> Result<(), EngineError> {
    let me = engine.room_id.clone();
    let state = State::read(&engine.store.lock())?;
    let Some(tie) = state.tie(&me, room) else {
        return Ok(());
    };
    let body = EventKind::TiesClosed(TiesClosed {
        tie_id: tie.tie_id.clone(),
        vote_id: Some(vote.clone()),
        by_room: me,
        reason: "closed by a vote of the room".to_owned(),
    });
    let mine = engine
        .event_now(Actor::system(ACTOR), body.clone())
        .caused_by(cause.clone());
    let other = home_event(engine, room, Actor::system(ACTOR), body)?;
    engine.store.lock().append_all(vec![mine, other])?;
    Ok(())
}

/// The ties part of the day start's settlement: this room's offers lapse
/// when their window is over or the other room has ended. Runs after the
/// envoys' in [`crate::moves::settle`]; each step skips what is recorded.
pub fn settle(engine: &mut Engine, cause: &EventId) -> Result<(), EngineError> {
    if !engine.society.neighbours {
        return Ok(());
    }
    let me = engine.room_id.clone();
    let today = engine.day;
    let (state, living) = {
        let store = engine.store.lock();
        (State::read(&store)?, store.living_room_ids()?)
    };
    for o in state.live_offers().filter(|o| o.from == me) {
        let reason = if !living.contains(&o.to) {
            format!("{} has ended", o.to)
        } else if today > o.last_day() {
            format!("not accepted within {TIE_WINDOW_DAYS} days")
        } else {
            continue;
        };
        let body = EventKind::TiesLapsed(TiesLapsed {
            offer_id: o.offer_id.clone(),
            reason,
        });
        engine.append(
            engine
                .event_now(Actor::system(ACTOR), body)
                .caused_by(cause.clone()),
        )?;
    }
    Ok(())
}
