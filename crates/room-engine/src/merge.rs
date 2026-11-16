//! v4 Task 4 (v4 design §4, §9, §12, §13; plan rulings V1, V2, V3): two
//! rooms become one.
//!
//! - `merge {room}` (an act, voted like every act, [`crate::acts`]): needs
//!   a tie (V1), no agreed merge not yet carried out on either side, and
//!   at most [`MERGE_MAX_LIVING`] living in the two rooms together;
//!   checked at proposal and again at the close. At the pass, if `room`
//!   has a live offer to merge with this room, `merge.agreed` is written in
//!   both logs in one transaction; otherwise `merge.offered` in this log,
//!   live for [`MERGE_WINDOW_DAYS`] of this room's own days ([`settle`]
//!   lapses it, as ties do).
//! - V2: the host is the room with more living at the agreement; on a tie,
//!   the room that started first (its `rooms` row, i.e. its
//!   `room.started`, has the earlier seq). Fixed in `merge.agreed`.
//! - [`execute`], the absorbed side, in [`crate::moves::settle`] after the
//!   envoys and the departures of admitted movers (design §4 steps 1–7):
//!   v4 final review: before any resident departs, the agreement lapses
//!   (`merge.lapsed {merge_id}`) if its host has ended or the two rooms
//!   now hold more than [`MERGE_MAX_LIVING`], and the day goes on. Else
//!   it waits while one of its residents is away as an envoy; finishes a
//!   closed act vote first ([`crate::acts::settle`]); every living
//!   resident departs (`reason: merged`, to the host, with its coins); the
//!   treasury goes to the host's treasury (two `wealth.paid` halves, one
//!   transaction); its ties close (`reason: merged`, both logs), open
//!   foundings and a pending invite lapse; then `room.merged`, a closing
//!   report, and `room.ended {merged}`. Every record is caused by the
//!   absorbed log's `merge.agreed` and each step writes only what is
//!   missing, so a stop anywhere is finished at the next resume.
//! - [`receive`], the host side, after its arrival batch (the existing
//!   one: colliding seed ids renamed once, R11): `merge.received` once
//!   every merged departure has arrived.
//!
//! Merges are folded from the log (no table). Everything sits behind
//! `[society] neighbours = true`.

use std::collections::BTreeSet;

use room_core::event::{Actor, Event};
use room_core::id::{EventId, PersonaId, RoomId, VoteId, prefix};
use room_core::kinds::{
    Account,
    DepartReason,
    EnvoyLapsed,
    EventKind,
    FoundingLapsed,
    MERGE_MAX_LIVING,
    MERGE_WINDOW_DAYS,
    MergeAgreed,
    MergeLapsed,
    MergeOffered,
    MergeReceived,
    PaySide,
    PersonaDeparted,
    RoomMerged,
    StopReason,
    TiesClosed,
    TiesLapsed, // v4 review fix: EnvoyLapsed, TiesLapsed
};
use room_store::{Store, StoreError};

use crate::engine::{Engine, EngineError};
use crate::envoys::home_event;
use crate::prompt::{cap, one_line};
use crate::society::DayStart;

/// The actor of every system event this module records.
pub const ACTOR: &str = "merge";
/// `ties.closed.reason` of a tie the merge closes.
pub const TIES_CLOSED_MERGED: &str = "merged";
/// `newcomer.lapsed.reason` of an invite the merge ends.
pub const NEWCOMER_LAPSED_MERGED: &str = "room merged";

fn room_of(e: &Event) -> Option<RoomId> {
    e.session_id.as_ref().map(|s| RoomId::new(s.as_str()))
}

fn flat(room: &RoomId) -> String {
    one_line(&cap(room.as_str()))
}

/// An offer to merge as the log has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// The offering room (whose log holds `merge.offered`).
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
        self.day + MERGE_WINDOW_DAYS - 1
    }
}

/// Every room's merge events, folded.
#[derive(Debug, Default)]
struct State {
    offers: Vec<Offer>,
    lapsed: BTreeSet<String>,
    // v4 final review
    /// `merge_id`s of agreements that lapsed before they were carried out.
    lapsed_merges: BTreeSet<String>,
    /// `(log room, event id, fact)`, one row per half.
    agreed: Vec<(RoomId, EventId, MergeAgreed)>,
    /// `merge_id`s with a `room.merged` (the absorbed log).
    merged: BTreeSet<String>,
    /// `merge_id`s with a `merge.received` (the host log).
    received: BTreeSet<String>,
}

impl State {
    fn read(store: &Store) -> Result<Self, StoreError> {
        let events = store.society_events(
            &[
                "merge.offered",
                "merge.lapsed",
                "merge.agreed",
                "room.merged",
                "merge.received",
            ],
            None,
        )?;
        let mut out = Self::default();
        for e in events {
            let Some(room) = room_of(&e) else { continue };
            let id = e.id.clone();
            match e.body {
                EventKind::MergeOffered(MergeOffered {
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
                EventKind::MergeLapsed(MergeLapsed {
                    offer_id, merge_id, ..
                }) => {
                    out.lapsed.insert(offer_id);
                    // v4 final review
                    if let Some(m) = merge_id {
                        out.lapsed_merges.insert(m);
                    }
                }
                EventKind::MergeAgreed(a) => out.agreed.push((room, id, a)),
                EventKind::RoomMerged(m) => {
                    out.merged.insert(m.merge_id);
                }
                EventKind::MergeReceived(r) => {
                    out.received.insert(r.merge_id);
                }
                _ => {}
            }
        }
        Ok(out)
    }

    fn consumed(&self, offer_id: &str) -> bool {
        self.agreed
            .iter()
            .any(|(_, _, a)| a.offers.iter().any(|x| x == offer_id))
    }

    /// Offers neither lapsed nor turned into an agreement, oldest first.
    fn live_offers(&self) -> impl Iterator<Item = &Offer> {
        self.offers
            .iter()
            .filter(|o| !self.lapsed.contains(&o.offer_id) && !self.consumed(&o.offer_id))
    }

    /// Each agreement once (the first half in log order).
    fn agreements(&self) -> Vec<&MergeAgreed> {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        self.agreed
            .iter()
            .map(|(_, _, a)| a)
            .filter(|a| seen.insert(&a.merge_id))
            .collect()
    }

    /// The agreed merge of `room` not carried out yet (no `room.merged`)
    /// while its absorbed room lives. v4 final review: and its host lives,
    /// and it has not lapsed.
    fn pending(&self, room: &RoomId, living: &[RoomId]) -> Option<&MergeAgreed> {
        self.agreements().into_iter().find(|a| {
            (a.host == *room || a.absorbed == *room)
                && !self.merged.contains(&a.merge_id)
                && !self.lapsed_merges.contains(&a.merge_id)
                && living.contains(&a.absorbed)
                && living.contains(&a.host)
        })
    }

    // v4 final review
    /// The absorbed log's half of `a`, with its event id.
    fn absorbed_half(&self, a: &MergeAgreed) -> Option<&EventId> {
        self.agreed
            .iter()
            .find(|(log, _, x)| *log == a.absorbed && x.merge_id == a.merge_id)
            .map(|(_, id, _)| id)
    }
}

/// The agreed merge of `room` not carried out yet, if any.
pub fn pending(store: &Store, room: &RoomId) -> Result<Option<MergeAgreed>, StoreError> {
    let state = State::read(store)?;
    let living = store.living_room_ids()?;
    Ok(state.pending(room, &living).cloned())
}

/// Whether `room` is the absorbed room of an agreed merge not carried out
/// yet: no envoy arrives there (design §4 step 2).
pub fn absorbing(store: &Store, room: &RoomId) -> Result<bool, StoreError> {
    Ok(pending(store, room)?.is_some_and(|a| a.absorbed == *room))
}

/// The room `room` merged into, if it did.
pub fn merged_into(store: &Store, room: &RoomId) -> Result<Option<RoomId>, StoreError> {
    Ok(store
        .society_events(&["room.merged"], Some(room))?
        .into_iter()
        .find_map(|e| match e.body {
            EventKind::RoomMerged(m) => Some(m.into),
            _ => None,
        }))
}

// v4 final review
/// Why `room retire` refuses `room`, if it does: `room` has an agreed
/// merge not carried out yet (either side), or one whose execution has
/// started (merged departures written, no `room.merged`). Retiring either
/// room then would strand the residents or the treasury between two logs.
pub fn retire_refusal(store: &Store, room: &RoomId) -> Result<Option<String>, StoreError> {
    let state = State::read(store)?;
    let living = store.living_room_ids()?;
    for a in state.agreements() {
        if (a.host != *room && a.absorbed != *room)
            || state.merged.contains(&a.merge_id)
            || state.lapsed_merges.contains(&a.merge_id)
            || !living.contains(&a.absorbed)
        {
            continue;
        }
        let started = match state.absorbed_half(a) {
            Some(id) => store
                .society_events(&["persona.departed"], Some(&a.absorbed))?
                .iter()
                .any(|e| {
                    e.caused_by.as_ref() == Some(id)
                        && matches!(&e.body, EventKind::PersonaDeparted(d) if d.reason == DepartReason::Merged)
                }),
            None => false,
        };
        return Ok(Some(if started {
            format!(
                "{room} cannot be retired: the merge of {} into {} ({}) has started and is \
                 finished at {}'s next day start",
                a.absorbed, a.host, a.merge_id, a.absorbed
            )
        } else {
            let other = if a.host == *room {
                &a.absorbed
            } else {
                &a.host
            };
            format!(
                "{room} cannot be retired: it has agreed to merge with {other} ({}), not carried \
                 out yet; {} carries it out (or lets it lapse) at its next day start",
                a.merge_id, a.absorbed
            )
        }));
    }
    Ok(None)
}

/// The refusal for two rooms that would hold more than
/// [`MERGE_MAX_LIVING`] together, if they would.
pub fn too_many(mine: usize, theirs: usize) -> Option<String> {
    let n = mine + theirs;
    (n > MERGE_MAX_LIVING).then(|| {
        format!("Together the two rooms would hold {n} living; at most {MERGE_MAX_LIVING}")
    })
}

/// Whether this room may agree to (or offer) a merge with `room` now (at
/// proposal and again at the close): `Ok(Err(reason))` is a plain refusal.
pub(crate) fn check(engine: &Engine, room: &RoomId) -> Result<Result<(), String>, EngineError> {
    let me = &engine.room_id;
    if !engine.society.neighbours {
        return Ok(Err(crate::ties::NO_OTHER_ROOMS.to_owned()));
    }
    let store = engine.store.lock();
    let living = store.living_room_ids()?;
    let others: Vec<String> = living
        .iter()
        .filter(|r| *r != me)
        .map(ToString::to_string)
        .collect();
    if others.is_empty() {
        return Ok(Err(crate::ties::NO_OTHER_ROOMS.to_owned()));
    }
    if room == me {
        return Ok(Err(format!(
            "{me} is this room; a merge is with another room"
        )));
    }
    if !living.contains(room) {
        return Ok(Err(format!(
            "There is no room {} to merge with (the other rooms are {})",
            flat(room),
            others.join(", ")
        )));
    }
    let state = State::read(&store)?;
    if let Some(a) = state.pending(me, &living) {
        let other = if a.host == *me { &a.absorbed } else { &a.host };
        return Ok(Err(format!("This room has agreed to merge with {other}")));
    }
    if let Some(a) = state.pending(room, &living) {
        let other = if a.host == *room {
            &a.absorbed
        } else {
            &a.host
        };
        return Ok(Err(format!("{room} has agreed to merge with {other}")));
    }
    let (mine, theirs) = (
        store.living_personas(me)?.len(),
        store.living_personas(room)?.len(),
    );
    if let Some(reason) = too_many(mine, theirs) {
        return Ok(Err(reason));
    }
    drop(store);
    if crate::between::tie_with(engine, room)?.is_none() {
        return Ok(Err(crate::between::not_tied(room)));
    }
    if state.live_offers().any(|o| o.from == *me && o.to == *room) {
        return Ok(Err(format!(
            "This room has already offered to merge with {}",
            flat(room)
        )));
    }
    Ok(Ok(()))
}

/// V2: the host of a merge of `a` and `b` agreed now: more living; on a
/// tie, the room that started first.
fn host_of(store: &Store, a: &RoomId, b: &RoomId) -> Result<RoomId, StoreError> {
    let (na, nb) = (
        store.living_personas(a)?.len(),
        store.living_personas(b)?.len(),
    );
    if na != nb {
        return Ok(if na > nb { a.clone() } else { b.clone() });
    }
    let order = store.room_ids()?;
    let at = |r: &RoomId| order.iter().position(|x| x == r).unwrap_or(usize::MAX);
    Ok(if at(a) <= at(b) { a.clone() } else { b.clone() })
}

/// A passed `merge`: the agreement if `room` has a live offer to this
/// room, else this room's offer. Records only what is missing.
pub(crate) fn agree_or_offer(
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
    if !living.contains(room)
        || state.pending(&me, &living).is_some()
        || state.pending(room, &living).is_some()
    {
        return Ok(());
    }
    if let Some(theirs) = state.live_offers().find(|o| o.from == *room && o.to == me) {
        let host = host_of(&engine.store.lock(), &me, room)?;
        let absorbed = if host == me { room.clone() } else { me.clone() };
        let body = EventKind::MergeAgreed(MergeAgreed {
            merge_id: engine.ids().next_id(prefix::MERGE),
            host,
            absorbed,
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
        .offers
        .iter()
        .any(|o| o.vote_id == *vote && o.from == me)
    {
        return Ok(());
    }
    let body = EventKind::MergeOffered(MergeOffered {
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

/// The offers part of the day start's settlement: this room's offers to
/// merge lapse when their window is over or the other room has ended.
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
            format!("not accepted within {MERGE_WINDOW_DAYS} days")
        } else {
            continue;
        };
        let body = EventKind::MergeLapsed(MergeLapsed {
            offer_id: o.offer_id.clone(),
            reason,
            merge_id: None, // v4 final review
        });
        engine.append(
            engine
                .event_now(Actor::system(ACTOR), body)
                .caused_by(cause.clone()),
        )?;
    }
    Ok(())
}

/// This room's own half of the agreement it is absorbed by, with its
/// event id, if one is in its log.
fn absorbed_by(state: &State, me: &RoomId) -> Option<(EventId, MergeAgreed)> {
    state
        .agreed
        .iter()
        .find(|(log, _, a)| {
            log == me && a.absorbed == *me && !state.lapsed_merges.contains(&a.merge_id) // v4 final review
        })
        .map(|(_, id, a)| (id.clone(), a.clone()))
}

/// The absorbed side of an agreed merge (see the module docs). `Ok(None)`:
/// nothing to do today (no merge, or it waits for an envoy). `Ok(Some(
/// DayStart::Merged))`: the room has ended.
pub(crate) fn execute(engine: &mut Engine) -> Result<Option<DayStart>, EngineError> {
    let me = engine.room_id.clone();
    let state = State::read(&engine.store.lock())?;
    let Some((agreed_id, agreed)) = absorbed_by(&state, &me) else {
        return Ok(None);
    };
    let host = agreed.host.clone();
    if !state.merged.contains(&agreed.merge_id) {
        // v4 final review: before anyone departs, an agreement whose host
        // has ended, or that the two rooms have grown past the wall since,
        // lapses, and the day goes on.
        if merged_departures(engine, &me, &agreed_id)?.is_empty()
            && lapse(engine, &agreed, &agreed_id)?
        {
            return Ok(None);
        }
        // 1. An envoy away: the merge waits until it is home.
        let living = engine.store.lock().living_personas(&me)?;
        for p in &living {
            if crate::envoys::is_away(engine, &p.persona_id)? {
                return Ok(None);
            }
        }
        // A passed act not yet carried out is carried out first.
        crate::acts::settle(engine)?;
        // 4. Every living resident departs to the host with its coins.
        let today = engine.day;
        let staying = engine.store.lock().living_personas(&me)?;
        for p in staying {
            let coins = crate::wealth::try_balance(engine, &p.persona_id)?.max(0);
            let body = EventKind::PersonaDeparted(PersonaDeparted {
                persona_id: p.persona_id.clone(),
                to: host.clone(),
                reason: DepartReason::Merged,
                move_id: engine.ids().next_id(prefix::MOVE),
                coins: u32::try_from(coins).unwrap_or(u32::MAX),
                day: today,
            });
            engine.append(
                engine
                    .event_now(Actor::system(ACTOR), body)
                    .caused_by(agreed_id.clone()),
            )?;
        }
        // 5. The whole treasury to the host's, one transaction.
        if treasury_paid(engine, &agreed_id, &host)?.is_none() {
            let held = engine.store.lock().balance(&me, &Account::Treasury)?.max(0);
            let amount = u32::try_from(held).unwrap_or(u32::MAX);
            if amount > 0 {
                let memo = format!("{me} merged into {host}");
                let halves =
                    crate::between::treasury_halves(engine, &host, amount, &memo, &agreed_id)?;
                engine.store.lock().append_all(halves)?;
            }
        }
        // 6. Wind-down: ties, foundings, a pending invite.
        wind_down(engine, &host, &agreed_id)?;
        // 7. `room.merged`.
        let residents = merged_departures(engine, &me, &agreed_id)?;
        let treasury = treasury_paid(engine, &agreed_id, &host)?.unwrap_or(0);
        let body = EventKind::RoomMerged(RoomMerged {
            merge_id: agreed.merge_id.clone(),
            into: host.clone(),
            residents,
            treasury,
        });
        engine.append(
            engine
                .event_now(Actor::system(ACTOR), body)
                .caused_by(agreed_id.clone()),
        )?;
    }
    // The closing report for its last day, then the end.
    crate::report::write_closing(engine, engine.day)?;
    engine.record_ended(StopReason::Merged)?;
    Ok(Some(DayStart::Merged))
}

// v4 final review
/// Lapses the agreement (`merge.lapsed {merge_id}`, caused by its
/// `merge.agreed`) if its host has ended (this log only) or the two rooms
/// would now hold more than [`MERGE_MAX_LIVING`] (both logs, one
/// transaction). Whether it lapsed.
fn lapse(
    engine: &mut Engine,
    agreed: &MergeAgreed,
    agreed_id: &EventId,
) -> Result<bool, EngineError> {
    let (me, host) = (engine.room_id.clone(), agreed.host.clone());
    let (reason, host_lives) = {
        let store = engine.store.lock();
        if store.living_room_ids()?.contains(&host) {
            let reason = too_many(
                store.living_personas(&me)?.len(),
                store.living_personas(&host)?.len(),
            );
            (reason, true)
        } else {
            (Some(format!("{host} has ended")), false)
        }
    };
    let Some(reason) = reason else {
        return Ok(false);
    };
    let body = EventKind::MergeLapsed(MergeLapsed {
        offer_id: agreed.offers.first().cloned().unwrap_or_default(),
        reason,
        merge_id: Some(agreed.merge_id.clone()),
    });
    let mut batch = vec![
        engine
            .event_now(Actor::system(ACTOR), body.clone())
            .caused_by(agreed_id.clone()),
    ];
    if host_lives {
        batch.push(
            home_event(engine, &host, Actor::system(ACTOR), body)?.caused_by(agreed_id.clone()),
        );
    }
    engine.store.lock().append_all(batch)?;
    Ok(true)
}

/// The amount of this room's treasury half to `host` caused by the
/// agreement, if it was paid.
fn treasury_paid(
    engine: &Engine,
    agreed_id: &EventId,
    host: &RoomId,
) -> Result<Option<u32>, EngineError> {
    Ok(engine
        .store
        .lock()
        .society_events(&["wealth.paid"], Some(&engine.room_id))?
        .into_iter()
        .find_map(|e| match e.body {
            EventKind::WealthPaid(p)
                if e.caused_by.as_ref() == Some(agreed_id)
                    && p.side == PaySide::Debit
                    && p.to == Account::Room(host.clone()) =>
            {
                Some(p.amount)
            }
            _ => None,
        }))
}

/// The ids that departed with the merge, in departure order.
fn merged_departures(
    engine: &Engine,
    room: &RoomId,
    agreed_id: &EventId,
) -> Result<Vec<PersonaId>, EngineError> {
    Ok(engine
        .store
        .lock()
        .society_events(&["persona.departed"], Some(room))?
        .into_iter()
        .filter_map(|e| match e.body {
            EventKind::PersonaDeparted(d)
                if d.reason == DepartReason::Merged && e.caused_by.as_ref() == Some(agreed_id) =>
            {
                Some(d.persona_id)
            }
            _ => None,
        })
        .collect())
}

/// Design §4 step 6: the absorbed room's ties close (both logs, one
/// transaction each; a tie to a room that has ended is left as it is),
/// its open foundings lapse, and a pending invite lapses.
fn wind_down(engine: &mut Engine, host: &RoomId, agreed_id: &EventId) -> Result<(), EngineError> {
    let me = engine.room_id.clone();
    let (ties, living) = {
        let store = engine.store.lock();
        (crate::ties::ties_of(&store, &me)?, store.living_room_ids()?)
    };
    for t in ties.into_iter().filter(|t| living.contains(&t.other)) {
        let body = EventKind::TiesClosed(TiesClosed {
            tie_id: t.tie_id,
            vote_id: None,
            by_room: me.clone(),
            reason: TIES_CLOSED_MERGED.to_owned(),
        });
        let mine = engine
            .event_now(Actor::system(crate::ties::ACTOR), body.clone())
            .caused_by(agreed_id.clone());
        let other = home_event(engine, &t.other, Actor::system(crate::ties::ACTOR), body)?
            .caused_by(agreed_id.clone());
        engine.store.lock().append_all(vec![mine, other])?;
    }
    for f in crate::founding::open_foundings(engine)? {
        let body = EventKind::FoundingLapsed(FoundingLapsed {
            founding_id: f.proposed.founding_id.clone(),
            reason: format!("{me} merged into {host}"),
        });
        engine.append(
            engine
                .event_now(Actor::system(crate::founding::ACTOR), body)
                .caused_by(agreed_id.clone()),
        )?;
    }
    crate::newcomer::lapse_pending(engine, NEWCOMER_LAPSED_MERGED)?;
    // v4 review fix: what the room started and can no longer finish.
    lapse_started(engine, host, agreed_id)?;
    Ok(())
}

// v4 review fix
/// The rest of the wind-down: this room's envoy sent and not arrived
/// (`envoy.lapsed`; it would otherwise wait in its host's queue for a room
/// that has ended), and its own live offers to tie and to merge
/// (`ties.lapsed`, `merge.lapsed`; the agreed merge's offers are consumed,
/// not live). Each caused by the agreement, reason `{me} merged into
/// {host}`; each written only if missing, so a resume adds nothing.
fn lapse_started(
    engine: &mut Engine,
    host: &RoomId,
    agreed_id: &EventId,
) -> Result<(), EngineError> {
    let me = engine.room_id.clone();
    let reason = format!("{me} merged into {host}");
    let mut bodies: Vec<(&str, EventKind)> = vec![];
    {
        let store = engine.store.lock();
        let all = store.society_events(
            &[
                "envoy.sent",
                "envoy.arrived",
                "envoy.lapsed",
                "ties.offered",
                "ties.opened",
                "ties.lapsed",
            ],
            None,
        )?;
        let mine = |e: &Event| room_of(e).as_ref() == Some(&me);
        let arrived: BTreeSet<&str> = all
            .iter()
            .filter_map(|e| match &e.body {
                EventKind::EnvoyArrived(a) => Some(a.envoy_id.as_str()),
                _ => None,
            })
            .collect();
        let envoy_lapsed: BTreeSet<&VoteId> = all
            .iter()
            .filter(|e| mine(e))
            .filter_map(|e| match &e.body {
                EventKind::EnvoyLapsed(l) => Some(&l.vote_id),
                _ => None,
            })
            .collect();
        let tie_done: BTreeSet<&str> = all
            .iter()
            .flat_map(|e| match &e.body {
                EventKind::TiesOpened(o) => o.offers.iter().map(String::as_str).collect(),
                EventKind::TiesLapsed(l) if mine(e) => vec![l.offer_id.as_str()],
                _ => vec![],
            })
            .collect();
        for e in all.iter().filter(|e| mine(e)) {
            match &e.body {
                EventKind::EnvoySent(s)
                    if !arrived.contains(s.envoy_id.as_str())
                        && !envoy_lapsed.contains(&s.vote_id) =>
                {
                    bodies.push((
                        crate::envoys::ACTOR,
                        EventKind::EnvoyLapsed(EnvoyLapsed {
                            vote_id: s.vote_id.clone(),
                            persona: s.persona.clone(),
                            reason: reason.clone(),
                        }),
                    ));
                }
                EventKind::TiesOffered(o) if !tie_done.contains(o.offer_id.as_str()) => {
                    bodies.push((
                        crate::ties::ACTOR,
                        EventKind::TiesLapsed(TiesLapsed {
                            offer_id: o.offer_id.clone(),
                            reason: reason.clone(),
                        }),
                    ));
                }
                _ => {}
            }
        }
        let state = State::read(&store)?;
        for o in state.live_offers().filter(|o| o.from == me) {
            bodies.push((
                ACTOR,
                EventKind::MergeLapsed(MergeLapsed {
                    offer_id: o.offer_id.clone(),
                    reason: reason.clone(),
                    merge_id: None, // v4 final review
                }),
            ));
        }
    }
    for (actor, body) in bodies {
        engine.append(
            engine
                .event_now(Actor::system(actor), body)
                .caused_by(agreed_id.clone()),
        )?;
    }
    Ok(())
}

/// The host side, after its arrival batch: `merge.received` once for each
/// merge into this room whose absorbed room recorded `room.merged` and
/// whose every merged departure has arrived here.
pub(crate) fn receive(engine: &mut Engine, cause: &EventId) -> Result<(), EngineError> {
    let me = engine.room_id.clone();
    let state = State::read(&engine.store.lock())?;
    for a in state.agreements() {
        if a.host != me
            || !state.merged.contains(&a.merge_id)
            || state.received.contains(&a.merge_id)
        {
            continue;
        }
        let (departed, arrivals) = {
            let store = engine.store.lock();
            (
                store.society_events(&["persona.departed"], Some(&a.absorbed))?,
                store.society_events(&["persona.arrived"], Some(&me))?,
            )
        };
        let mut arrived = vec![];
        let mut all = true;
        for d in departed {
            let EventKind::PersonaDeparted(d) = d.body else {
                continue;
            };
            if d.reason != DepartReason::Merged || d.to != me {
                continue;
            }
            match arrivals.iter().find_map(|e| match &e.body {
                EventKind::PersonaArrived(x) if x.move_id == d.move_id => {
                    Some(x.persona_id.clone())
                }
                _ => None,
            }) {
                Some(id) => arrived.push(id),
                None => all = false,
            }
        }
        if !all {
            continue;
        }
        let body = EventKind::MergeReceived(MergeReceived {
            merge_id: a.merge_id.clone(),
            from: a.absorbed.clone(),
            arrived,
        });
        engine.append(
            engine
                .event_now(Actor::system(ACTOR), body)
                .caused_by(cause.clone()),
        )?;
    }
    Ok(())
}

/// The prompt lines of an agreed merge not carried out yet (design §12),
/// as both rooms read them between the agreement and the execution.
pub fn lines(store: &Store, me: &RoomId) -> Result<Vec<String>, StoreError> {
    Ok(match pending(store, me)? {
        Some(a) if a.host == *me => vec![format!(
            "This room and {} agreed to merge ({}). {} ends at its next day start and its \
             residents move here.",
            a.absorbed, a.merge_id, a.absorbed
        )],
        Some(a) => vec![format!(
            "This room and {} agreed to merge ({}). This room ends at its next day start and its \
             residents move to {}.",
            a.host, a.merge_id, a.host
        )],
        None => vec![],
    })
}

#[cfg(test)]
mod tests {
    // Ways it can fail: 32 refused (the wall is "at most"), 33 let
    // through, the sum misstated.
    use super::too_many;

    #[test]
    fn the_wall_is_at_most_32() {
        assert_eq!(too_many(16, 16), None);
        assert_eq!(too_many(31, 1), None);
        assert_eq!(
            too_many(17, 16).as_deref(),
            Some("Together the two rooms would hold 33 living; at most 32")
        );
    }
}
