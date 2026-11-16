//! v3 Task 8 (v3 design §2, §7; plan R9, R10, R21, R22): envoys and guests.
//!
//! - A room votes `send_envoy {persona, to_room}` ([`crate::acts`]); the
//!   named persona consents by proposing itself or by `accept_envoy
//!   {vote_id}` ([`accept`]): `envoy.agreed`. A passed vote with consent is
//!   `envoy.sent` (home log); without it the vote waits, and lapses
//!   (`envoy.lapsed`) after [`ENVOY_ACCEPT_DAYS`] days.
//! - [`settle`] runs first in every day start's settlement
//!   ([`crate::moves::settle`]): the home side records `envoy.returned` for
//!   each away envoy whose host recorded `day.ended` for its host day (or
//!   ended), and `envoy.lapsed` for consent that never came or an envoy
//!   that can no longer go; the host side records at most one
//!   `envoy.arrived` a day, the oldest `envoy.sent` to it first.
//! - A guest is a [`Seat`]: a turn whose speaker is not a resident. Its id
//!   is the qualified `<id>@<home>` in the host's log; its self (version,
//!   philosophy, memories, model, want, coins) is read from home, and what
//!   happens to its self (memory accesses, memories, the debit half of a
//!   payment) is written to the home log ([`home_event`]).
//! - R10: from its `envoy.arrived` (host log) until its `envoy.returned`
//!   (home log) an envoy is [`away`] at home.

use std::collections::BTreeSet;

use room_core::event::{Actor, Event, NewEvent};
use room_core::id::{EventId, PersonaId, RoomId, SessionId, VoteId, prefix};
use room_core::kinds::{
    Act, EnvoyAgreed, EnvoyArrived, EnvoyLapsed, EnvoyReturned, EnvoySent, EventKind, ToolOutcome,
};
use room_store::{Store, StoreError};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::prompt::{RoomNotice, cap, one_line};
use crate::society::qualified;
use crate::votes::CallSite;

/// The actor of every system event this module records.
pub const ACTOR: &str = "envoys";
/// A passed `send_envoy` its persona has not agreed to within this many
/// days of passing lapses at the home's day start.
pub const ENVOY_ACCEPT_DAYS: u32 = 2;

/// Who a turn is for: a resident, or a guest (an envoy in its host room).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seat {
    /// The persona as this room's log names it (a guest's qualified id).
    pub id: PersonaId,
    /// The room its self lives in (this room for a resident).
    pub home: RoomId,
    /// Its id at home.
    pub home_id: PersonaId,
}

impl Seat {
    /// A resident of the engine's room.
    pub fn resident(engine: &Engine, id: &PersonaId) -> Self {
        Self {
            id: id.clone(),
            home: engine.room_id.clone(),
            home_id: id.clone(),
        }
    }

    /// Whether this seat is a guest's.
    pub fn is_guest(&self) -> bool {
        self.id != self.home_id
    }
}

fn room_of(e: &Event) -> Option<RoomId> {
    e.session_id.as_ref().map(|s| RoomId::new(s.as_str()))
}

/// Every room's envoy events, in log order, with the room whose log holds
/// each.
#[derive(Debug, Default)]
struct Envoys {
    sent: Vec<(RoomId, u64, EnvoySent)>,
    arrived: Vec<(RoomId, EnvoyArrived)>,
    returned: Vec<(RoomId, EnvoyReturned)>,
    lapsed: Vec<(RoomId, EnvoyLapsed)>,
    agreed: Vec<(RoomId, EnvoyAgreed)>,
}

impl Envoys {
    fn read(store: &Store) -> Result<Self, StoreError> {
        let events = store.society_events(
            &[
                "envoy.agreed",
                "envoy.sent",
                "envoy.arrived",
                "envoy.returned",
                "envoy.lapsed",
            ],
            None,
        )?;
        let mut out = Self::default();
        for e in events {
            let Some(room) = room_of(&e) else { continue };
            match e.body {
                EventKind::EnvoySent(s) => out.sent.push((room, e.seq, s)),
                EventKind::EnvoyArrived(a) => out.arrived.push((room, a)),
                EventKind::EnvoyReturned(r) => out.returned.push((room, r)),
                EventKind::EnvoyLapsed(l) => out.lapsed.push((room, l)),
                EventKind::EnvoyAgreed(a) => out.agreed.push((room, a)),
                _ => {}
            }
        }
        Ok(out)
    }

    fn returned(&self, home: &RoomId, envoy_id: &str) -> bool {
        self.returned
            .iter()
            .any(|(r, x)| r == home && x.envoy_id == envoy_id)
    }

    fn arrived(&self, envoy_id: &str) -> bool {
        self.arrived.iter().any(|(_, a)| a.envoy_id == envoy_id)
    }

    fn lapsed(&self, home: &RoomId, vote: &VoteId) -> bool {
        self.lapsed
            .iter()
            .any(|(r, l)| r == home && l.vote_id == *vote)
    }

    fn sent_for(&self, home: &RoomId, vote: &VoteId) -> bool {
        self.sent
            .iter()
            .any(|(r, _, s)| r == home && s.vote_id == *vote)
    }

    fn agreed(&self, home: &RoomId, vote: &VoteId) -> bool {
        self.agreed
            .iter()
            .any(|(r, a)| r == home && a.vote_id == *vote)
    }

    /// `home`'s envoys that arrived somewhere and have not come home:
    /// `(host, arrival)`.
    fn away_from(&self, home: &RoomId) -> Vec<&(RoomId, EnvoyArrived)> {
        self.arrived
            .iter()
            .filter(|(_, a)| a.from_room == *home && !self.returned(home, &a.envoy_id))
            .collect()
    }

    /// `home`'s envoy that was sent and is not back (nor lapsed).
    fn out_of(&self, home: &RoomId) -> Option<&EnvoySent> {
        self.sent
            .iter()
            .filter(|(r, _, _)| r == home)
            .map(|(_, _, s)| s)
            .find(|s| !self.returned(home, &s.envoy_id) && !self.lapsed(home, &s.vote_id))
    }
}

/// R10: whether `persona` of `room` is away as an envoy (its arrival is
/// recorded in a host's log and its return is not in `room`'s).
pub fn away(store: &Store, room: &RoomId, persona: &PersonaId) -> Result<bool, StoreError> {
    let events = store.society_events(&["envoy.arrived", "envoy.returned"], None)?;
    let mut out: BTreeSet<String> = BTreeSet::new();
    let mut back: BTreeSet<String> = BTreeSet::new();
    for e in events {
        match &e.body {
            EventKind::EnvoyArrived(a) if a.from_room == *room && a.persona == *persona => {
                out.insert(a.envoy_id.clone());
            }
            EventKind::EnvoyReturned(r) if room_of(&e).as_ref() == Some(room) => {
                back.insert(r.envoy_id.clone());
            }
            _ => {}
        }
    }
    Ok(out.iter().any(|id| !back.contains(id)))
}

/// [`away`] for the engine's room; `false` with neighbours off.
pub fn is_away(engine: &Engine, persona: &PersonaId) -> Result<bool, EngineError> {
    if !engine.society.neighbours {
        return Ok(false);
    }
    Ok(away(&engine.store.lock(), &engine.room_id, persona)?)
}

/// This room's arrivals of today, in arrival order.
fn arrivals_today(engine: &Engine) -> Result<Vec<EnvoyArrived>, EngineError> {
    if !engine.society.neighbours {
        return Ok(vec![]);
    }
    Ok(engine
        .store
        .lock()
        .society_events(&["envoy.arrived"], Some(&engine.room_id))?
        .into_iter()
        .filter_map(|e| match e.body {
            EventKind::EnvoyArrived(a) if a.day == engine.day => Some(a),
            _ => None,
        })
        .collect())
}

/// The guests of today (this room's `envoy.arrived` of `engine.day`), in
/// arrival order: the beat loop calls them after the residents.
pub fn guests_today(engine: &Engine) -> Result<Vec<Seat>, EngineError> {
    Ok(arrivals_today(engine)?
        .into_iter()
        .map(|a| Seat {
            id: a.guest_id,
            home: a.from_room,
            home_id: a.persona,
        })
        .collect())
}

/// The guest seat named `id` today, if `id` is a guest's.
pub fn guest_seat(engine: &Engine, id: &PersonaId) -> Result<Option<Seat>, EngineError> {
    if !id.as_str().contains('@') {
        return Ok(None);
    }
    Ok(guests_today(engine)?.into_iter().find(|s| s.id == *id))
}

/// The guest named `id` today with its display name.
pub(crate) fn guest_named(
    engine: &Engine,
    id: &PersonaId,
) -> Result<Option<(Seat, String)>, EngineError> {
    if !id.as_str().contains('@') {
        return Ok(None);
    }
    Ok(arrivals_today(engine)?
        .into_iter()
        .find(|a| a.guest_id == *id)
        .map(|a| {
            (
                Seat {
                    id: a.guest_id,
                    home: a.from_room,
                    home_id: a.persona,
                },
                a.name,
            )
        }))
}

/// Where `persona`'s self lives: `(home, home id)` for a guest of today,
/// else this room and `persona`.
pub(crate) fn self_of(
    engine: &Engine,
    persona: &PersonaId,
) -> Result<(RoomId, PersonaId), EngineError> {
    Ok(match guest_seat(engine, persona)? {
        Some(s) => (s.home, s.home_id),
        None => (engine.room_id.clone(), persona.clone()),
    })
}

/// A new event in `home`'s log on its latest started day: a fact about a
/// guest's self, written by its host's engine (the cross-room rule).
pub(crate) fn home_event(
    engine: &Engine,
    home: &RoomId,
    actor: Actor,
    body: EventKind,
) -> Result<NewEvent, EngineError> {
    let store = engine.store.lock();
    let day = store.last_started_day(home)?;
    Ok(store
        .new_event(actor, body)
        .session(SessionId::new(home.as_str()))
        .day(day))
}

/// The prompt's envoy lines for `seat`: in a host, each guest of today but
/// itself (`<Name>, an envoy from <room>, is here today.`); at home, each
/// resident away as an envoy (`<Name> is away as an envoy to <room>.`).
pub(crate) fn notices(engine: &Engine, seat: &Seat) -> Result<Vec<RoomNotice>, EngineError> {
    if !engine.society.neighbours {
        return Ok(vec![]);
    }
    let mut out: Vec<RoomNotice> = arrivals_today(engine)?
        .into_iter()
        .filter(|a| a.guest_id != seat.id)
        .map(|a| RoomNotice::EnvoyHere {
            name: a.name,
            from: a.from_room,
        })
        .collect();
    let all = Envoys::read(&engine.store.lock())?;
    for (host, a) in all.away_from(&engine.room_id) {
        out.push(RoomNotice::EnvoyAway {
            name: a.name.clone(),
            to: host.clone(),
        });
    }
    Ok(out)
}

/// Whether this room may send `persona` to `to_room` now (at proposal, at
/// close, and at a late consent): `Ok(Err(reason))` is a plain refusal.
/// The caller has checked that `persona` is a living resident.
pub(crate) fn send_check(
    engine: &Engine,
    persona: &PersonaId,
    to_room: &RoomId,
) -> Result<Result<(), String>, EngineError> {
    let me = &engine.room_id;
    if to_room == me {
        return Ok(Err(format!(
            "An envoy goes to another room, and {me} is this room"
        )));
    }
    // v4 final review: a room an agreed merge absorbs sends no envoy.
    if let Some(a) = crate::merge::pending(&engine.store.lock(), me)?.filter(|a| a.absorbed == *me)
    {
        return Ok(Err(format!(
            "This room has agreed to merge into {} and sends no envoy",
            a.host
        )));
    }
    let living = engine.store.lock().living_room_ids()?;
    if !living.contains(to_room) {
        let others: Vec<String> = living
            .iter()
            .filter(|r| *r != me)
            .map(ToString::to_string)
            .collect();
        let rooms = if others.is_empty() {
            "there is no other room".to_owned()
        } else {
            format!("the other rooms are {}", others.join(", "))
        };
        return Ok(Err(format!(
            "There is no room {} to send an envoy to ({rooms})",
            one_line(&cap(to_room.as_str()))
        )));
    }
    if is_away(engine, persona)? {
        return Ok(Err(format!(
            "{persona} is away as an envoy and cannot be sent again"
        )));
    }
    let all = Envoys::read(&engine.store.lock())?;
    if let Some(s) = all.out_of(me) {
        return Ok(Err(format!(
            "{}'s envoy {} is out (to {}) until it comes home; one envoy at a time",
            me, s.persona, s.to_room
        )));
    }
    Ok(Ok(()))
}

/// `envoy.sent` for vote `vote` (fix round 1: built apart, so a late
/// consent appends it with its `envoy.agreed` in one transaction).
fn sent_event(engine: &Engine, vote: &VoteId, persona: &PersonaId, to_room: &RoomId) -> NewEvent {
    let body = EventKind::EnvoySent(EnvoySent {
        envoy_id: engine.ids().next_id(prefix::ENVOY),
        vote_id: vote.clone(),
        persona: persona.clone(),
        to_room: to_room.clone(),
    });
    engine.event_now(Actor::system(ACTOR), body)
}

// v3 Task 8 fix round 1
/// Whether a passed `send_envoy` waits for its persona's consent: it did
/// not propose itself and has not agreed, so passing sends nothing yet.
pub(crate) fn awaiting_consent(
    engine: &Engine,
    vote: &VoteId,
    proposer: &PersonaId,
    persona: &PersonaId,
) -> Result<bool, EngineError> {
    Ok(proposer != persona && !Envoys::read(&engine.store.lock())?.agreed(&engine.room_id, vote))
}

/// `envoy.sent` for vote `vote`, unless one is already recorded.
pub(crate) fn send(
    engine: &mut Engine,
    vote: &VoteId,
    persona: &PersonaId,
    to_room: &RoomId,
    cause: &EventId,
) -> Result<(), EngineError> {
    let all = Envoys::read(&engine.store.lock())?;
    if all.sent_for(&engine.room_id, vote) || all.lapsed(&engine.room_id, vote) {
        return Ok(());
    }
    let new = sent_event(engine, vote, persona, to_room).caused_by(cause.clone());
    engine.append(new)?;
    Ok(())
}

/// A passed `send_envoy`: sent now when its persona proposed it or has
/// agreed; otherwise it waits for `accept_envoy` (or lapses).
pub(crate) fn on_passed(
    engine: &mut Engine,
    vote: &VoteId,
    proposer: &PersonaId,
    persona: &PersonaId,
    to_room: &RoomId,
    cause: &EventId,
) -> Result<(), EngineError> {
    let agreed = Envoys::read(&engine.store.lock())?.agreed(&engine.room_id, vote);
    if proposer == persona || agreed {
        send(engine, vote, persona, to_room, cause)?;
    }
    Ok(())
}

/// This room's `send_envoy` proposals: `(vote, persona, to_room)`, with
/// the day each passed (`None` while open or when it failed) and whether
/// it was rejected.
struct Proposal {
    vote: VoteId,
    proposer: PersonaId, // v3.1 Task 5
    persona: PersonaId,
    to_room: RoomId,
    passed_day: Option<u32>,
    rejected: bool,
}

fn proposals(engine: &Engine) -> Result<Vec<Proposal>, EngineError> {
    let events = engine.store.lock().society_events(
        &["act.proposed", "act.passed", "act.rejected"],
        Some(&engine.room_id),
    )?;
    let mut out: Vec<Proposal> = vec![];
    for e in events {
        match e.body {
            EventKind::ActProposed(p) => {
                if let Act::SendEnvoy { persona, to_room } = p.act {
                    out.push(Proposal {
                        vote: p.vote_id,
                        proposer: PersonaId::new(e.actor.id.clone()), // v3.1 Task 5
                        persona,
                        to_room,
                        passed_day: None,
                        rejected: false,
                    });
                }
            }
            EventKind::ActPassed(p) => {
                if let Some(x) = out.iter_mut().find(|x| x.vote == p.vote_id) {
                    x.passed_day = e.day;
                }
            }
            EventKind::ActRejected(r) => {
                if let Some(x) = out.iter_mut().find(|x| x.vote == r.vote_id) {
                    x.rejected = true;
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// The open `send_envoy` vote of this room, if any (only one at a time).
pub(crate) fn open_vote(engine: &Engine) -> Result<Option<VoteId>, EngineError> {
    let open: BTreeSet<VoteId> = engine
        .store
        .lock()
        .open_votes(&engine.room_id)?
        .into_iter()
        .map(|v| v.vote_id)
        .collect();
    Ok(proposals(engine)?
        .into_iter()
        .map(|p| p.vote)
        .find(|v| open.contains(v)))
}

fn message(text: String) -> Value {
    json!({ "message": text })
}

fn failed(text: String) -> Result<(ToolOutcome, Value), EngineError> {
    Ok((ToolOutcome::Failed, message(text)))
}

/// A deferred `accept_envoy {vote_id}`: the caller is the persona an open
/// (or passed and not yet sent) `send_envoy` names → `envoy.agreed`; a vote
/// that already passed is `envoy.sent` at once.
pub(crate) fn accept(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    let done = "nothing was agreed";
    if !engine.society.neighbours {
        return failed(format!("There are no other rooms here, so {done}."));
    }
    let vote = args
        .get("vote_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let Some(p) = proposals(engine)?
        .into_iter()
        .find(|p| p.vote.as_str() == vote)
    else {
        return failed(format!(
            "There is no envoy vote {} in this room, so {done}.",
            one_line(&cap(&vote))
        ));
    };
    if p.persona != *site.persona {
        return failed(format!(
            "Vote {} would send {}, not you, so {done}.",
            p.vote, p.persona
        ));
    }
    let all = Envoys::read(&engine.store.lock())?;
    let me = engine.room_id.clone();
    if all.sent_for(&me, &p.vote) {
        return failed(format!(
            "You were already sent by vote {}, so {done}.",
            p.vote
        ));
    }
    if all.lapsed(&me, &p.vote) {
        return failed(format!("Vote {} lapsed, so {done}.", p.vote));
    }
    if p.rejected {
        return failed(format!("Vote {} did not pass, so {done}.", p.vote));
    }
    if all.agreed(&me, &p.vote) {
        return failed(format!("You already agreed to vote {}, so {done}.", p.vote));
    }
    let open = engine
        .store
        .lock()
        .open_votes(&me)?
        .iter()
        .any(|v| v.vote_id == p.vote);
    if !open && p.passed_day.is_none() {
        return failed(format!("Vote {} did not pass, so {done}.", p.vote));
    }
    if !open && let Err(reason) = send_check(engine, &p.persona, &p.to_room)? {
        return failed(format!("{reason}, so {done}."));
    }
    let agreed = engine
        .event_now(
            site.actor.clone(),
            EventKind::EnvoyAgreed(EnvoyAgreed {
                vote_id: p.vote.clone(),
                persona: p.persona.clone(),
            }),
        )
        .turn(site.turn_id.clone())
        .caused_by(site.called.clone());
    if open {
        engine.append(agreed)?;
        return Ok((
            ToolOutcome::Ok,
            message(format!(
                "You agreed to go to {} as this room's envoy if vote {} passes.",
                p.to_room, p.vote
            )),
        ));
    }
    // v3 Task 8 fix round 1: consent and departure in one transaction, so a
    // crash between them cannot read as consent never given.
    let sent = sent_event(engine, &p.vote, &p.persona, &p.to_room).caused_by(agreed.id.clone());
    engine.store.lock().append_all(vec![agreed, sent])?;
    Ok((
        ToolOutcome::Ok,
        message(format!(
            "You agreed, and vote {} had passed: you are sent to {}. You arrive at its next day \
             start, stay one of its days, and come home after.",
            p.vote, p.to_room
        )),
    ))
}

/// The envoy part of the day start's settlement (see the module docs).
/// Runs first in [`crate::moves::settle`]; each step skips what is already
/// recorded.
pub fn settle(engine: &mut Engine, cause: &EventId) -> Result<(), EngineError> {
    if !engine.society.neighbours {
        return Ok(());
    }
    let me = engine.room_id.clone();
    let today = engine.day;
    let all = Envoys::read(&engine.store.lock())?;
    let living_rooms = engine.store.lock().living_room_ids()?;
    let system = || Actor::system(ACTOR);
    // 1. Home side: envoys whose host day is over come home.
    for (host, a) in all.away_from(&me) {
        let over = !living_rooms.contains(host) || engine.store.lock().day_ended(host, a.day)?;
        if !over {
            continue;
        }
        let body = EventKind::EnvoyReturned(EnvoyReturned {
            envoy_id: a.envoy_id.clone(),
            persona: a.persona.clone(),
            host: host.clone(),
            host_day: a.day,
        });
        engine.append(engine.event_now(system(), body).caused_by(cause.clone()))?;
    }
    // 2. Home side: lapses.
    let mut lapse: Vec<(VoteId, PersonaId, String)> = vec![];
    for p in proposals(engine)? {
        let Some(day) = p.passed_day else { continue };
        if p.rejected || all.sent_for(&me, &p.vote) || all.lapsed(&me, &p.vote) {
            continue;
        }
        if today >= day + ENVOY_ACCEPT_DAYS {
            lapse.push((
                p.vote,
                p.persona,
                format!("not accepted within {ENVOY_ACCEPT_DAYS} days"),
            ));
        }
    }
    for (_, _, s) in all.sent.iter().filter(|(r, _, _)| *r == me) {
        if all.arrived(&s.envoy_id) || all.lapsed(&me, &s.vote_id) {
            continue;
        }
        let at_home = engine
            .store
            .lock()
            .living_persona(&me, &s.persona)?
            .is_some();
        let reason = if !at_home {
            format!("{} no longer lives in {me}", s.persona)
        } else if !living_rooms.contains(&s.to_room) {
            format!("{} has ended", s.to_room)
        } else {
            continue;
        };
        lapse.push((s.vote_id.clone(), s.persona.clone(), reason));
    }
    for (vote_id, persona, reason) in lapse {
        let body = EventKind::EnvoyLapsed(EnvoyLapsed {
            vote_id,
            persona,
            reason,
        });
        engine.append(engine.event_now(system(), body).caused_by(cause.clone()))?;
    }
    // 3. Host side: at most one arrival a day, the oldest sent first.
    if all.arrived.iter().any(|(r, a)| *r == me && a.day == today) {
        return Ok(());
    }
    // v4 Task 4 (design §4 step 2): none in a room an agreed merge absorbs.
    if crate::merge::absorbing(&engine.store.lock(), &me)? {
        return Ok(());
    }
    let mut waiting: Vec<&(RoomId, u64, EnvoySent)> = all
        .sent
        .iter()
        .filter(|(home, _, s)| {
            s.to_room == me && !all.arrived(&s.envoy_id) && !all.lapsed(home, &s.vote_id)
        })
        .collect();
    waiting.sort_by_key(|(_, seq, _)| *seq);
    for (home, _, s) in waiting {
        if !living_rooms.contains(home) {
            continue;
        }
        let Some(p) = engine.store.lock().living_persona(home, &s.persona)? else {
            continue; // retired or departed: it lapses at home
        };
        let body = EventKind::EnvoyArrived(EnvoyArrived {
            envoy_id: s.envoy_id.clone(),
            persona: s.persona.clone(),
            guest_id: qualified(home, &s.persona),
            name: p.name,
            from_room: home.clone(),
            day: today,
        });
        engine.append(engine.event_now(system(), body).caused_by(cause.clone()))?;
        break;
    }
    Ok(())
}

// v3.1 Task 5
/// What a resident named by another's `send_envoy` reads every turn until
/// it agrees or the offer ends: one line per such vote that is open, or
/// passed and still waiting for its consent (not sent, not lapsed). The
/// deadline is the day the lapse check would end it the day after.
pub(crate) fn offer_lines(
    engine: &Engine,
    persona: &PersonaId,
) -> Result<Vec<String>, EngineError> {
    if !engine.society.neighbours {
        return Ok(vec![]);
    }
    let me = engine.room_id.clone();
    let all = Envoys::read(&engine.store.lock())?;
    let open: BTreeSet<VoteId> = engine
        .store
        .lock()
        .open_votes(&me)?
        .into_iter()
        .map(|v| v.vote_id)
        .collect();
    let mut out = vec![];
    for p in proposals(engine)? {
        if p.persona != *persona
            || p.proposer == *persona
            || p.rejected
            || all.agreed(&me, &p.vote)
            || all.sent_for(&me, &p.vote)
            || all.lapsed(&me, &p.vote)
        {
            continue;
        }
        let to = one_line(&cap(p.to_room.as_str()));
        match p.passed_day {
            Some(day) => out.push(format!(
                "The room voted to send you as an envoy to {to} (vote {}). It happens only if \
                 you call accept_envoy with that vote by the end of day {}; otherwise it lapses.",
                p.vote,
                day + ENVOY_ACCEPT_DAYS - 1
            )),
            None if open.contains(&p.vote) => out.push(format!(
                "A vote is open on sending you as an envoy to {to} (vote {}). If it passes, it \
                 happens only if you call accept_envoy with that vote, before it passes or by \
                 the end of the day after; otherwise it lapses.",
                p.vote
            )),
            None => {}
        }
    }
    Ok(out)
}
