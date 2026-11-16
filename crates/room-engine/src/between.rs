//! v4 Task 3 (v4 design §1, §2, §3, §9, §13): coins and loans between
//! rooms.
//!
//! - A **party** is a persona where a log names it: `(room, id)`. A log
//!   names a persona of another room by its qualified id `<id>@<room>`
//!   ([`Party::named`]). A party is followed to where it lives now through
//!   the `persona.arrived` chain (`from_room`, `from_persona_id`; a renamed
//!   id like `cfo.2` is the same party) ([`Moves::resolve`]).
//! - A payment or loan to a resident of a tied room is two halves, the
//!   payer's (`debit`) here and the payee's (`credit`) in the other log,
//!   one `transfer_id`, appended in one transaction; the other half
//!   carries that room's latest started day ([`crate::envoys::home_event`]).
//! - `pay_room` is the same pair between treasuries: `treasury` →
//!   `{"room": B}` here, `{"room": A}` → `treasury` there
//!   ([`treasury_halves`], which Task 4's merge reuses).
//! - **Loans follow their parties** (ruling V3): a loan is folded from every
//!   log ([`loans`]); every payment from its borrower to its lender after
//!   it, in any room or across a tie, counts (oldest loan first);
//!   `loan.repaid` is written in the lender's current log; `loan.due` is
//!   recorded by the lender's current room at its first day start on or
//!   after `due_day`, and every room a party lives in reads it.
//!
//! Everything is read and written in synchronous code (no `.await`), so
//! no other room's engine runs between a check and its write.

use room_core::event::{Actor, NewEvent};
use room_core::id::{EventId, PersonaId, RoomId, prefix};
use room_core::kinds::{
    Account, EventKind, LoanDue, LoanMade, LoanRepaid, PaySide, PersonaArrived, WealthPaid,
};
use room_store::{Store, StoreError};

use crate::engine::{Engine, EngineError};
use crate::envoys::home_event;
use crate::prompt::{cap, one_line};
use crate::society::qualified;
use crate::votes::CallSite;
use crate::wealth::{ACTOR, account, loan_owed};

/// A persona as a log names it: the room it lived in and its id there.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Party {
    pub room: RoomId,
    pub id: PersonaId,
}

impl Party {
    /// `id` as the log of `log` writes it: a qualified `<id>@<room>` is a
    /// persona of that room, anything else a persona of `log`.
    pub fn named(log: &RoomId, id: &PersonaId) -> Self {
        match id.as_str().split_once('@') {
            Some((p, r)) if !p.is_empty() && !r.is_empty() => Self {
                room: RoomId::new(r),
                id: PersonaId::new(p),
            },
            _ => Self {
                room: log.clone(),
                id: id.clone(),
            },
        }
    }

    /// How the log of `log` writes this party.
    pub fn in_log(&self, log: &RoomId) -> PersonaId {
        if self.room == *log {
            self.id.clone()
        } else {
            qualified(&self.room, &self.id)
        }
    }
}

fn room_of(e: &room_core::event::Event) -> Option<RoomId> {
    e.session_id.as_ref().map(|s| RoomId::new(s.as_str()))
}

/// Every arrival of a persona from another room (or back home), in log
/// order: `(seq, from, to)`.
#[derive(Debug, Default)]
pub struct Moves(Vec<(u64, Party, Party)>);

impl Moves {
    pub fn read(store: &Store) -> Result<Self, StoreError> {
        let mut out = vec![];
        for e in store.society_events(&["persona.arrived"], None)? {
            let Some(room) = room_of(&e) else { continue };
            if let EventKind::PersonaArrived(PersonaArrived {
                persona_id,
                from_room,
                from_persona_id,
                ..
            }) = e.body
            {
                out.push((
                    e.seq,
                    Party {
                        room: from_room,
                        id: from_persona_id,
                    },
                    Party {
                        room,
                        id: persona_id,
                    },
                ));
            }
        }
        Ok(Self(out))
    }

    /// Where `p`, as a log named it at `seq`, lives now: each later arrival
    /// that came from it, in order.
    pub fn resolve(&self, p: &Party, seq: u64) -> Party {
        let (mut cur, mut at) = (p.clone(), seq);
        while let Some((s, _, to)) = self
            .0
            .iter()
            .find(|(s, from, to)| *s > at && *from == cur && *to != cur)
        {
            cur = to.clone();
            at = *s;
        }
        cur
    }
}

/// One loan as every log has it.
#[derive(Debug, Clone)]
pub struct Loan {
    /// The first half's payload (the lender's, for a cross-room loan).
    pub made: LoanMade,
    pub made_seq: u64,
    /// The lender and the borrower when it was made.
    pub lender: Party,
    pub borrower: Party,
    pub repaid: bool,
    /// Each `loan.due`: the log it is in and that log's day.
    pub due: Vec<(RoomId, Option<u32>)>,
}

impl Loan {
    pub fn owed(&self) -> u32 {
        loan_owed(self.made.amount, self.made.interest)
    }
}

/// Every loan of every room, in the order it was made; a cross-room loan
/// once (its two halves share the `loan_id`).
pub fn loans(store: &Store) -> Result<Vec<Loan>, StoreError> {
    let events = store.society_events(&["loan.made", "loan.due", "loan.repaid"], None)?;
    let mut out: Vec<Loan> = vec![];
    for e in events {
        let Some(log) = room_of(&e) else { continue };
        match e.body {
            EventKind::LoanMade(made) => {
                if out.iter().any(|l| l.made.loan_id == made.loan_id) {
                    continue;
                }
                out.push(Loan {
                    lender: Party::named(&log, &made.lender),
                    borrower: Party::named(&log, &made.borrower),
                    made,
                    made_seq: e.seq,
                    repaid: false,
                    due: vec![],
                });
            }
            EventKind::LoanRepaid(LoanRepaid { loan_id, .. }) => {
                if let Some(l) = out.iter_mut().find(|l| l.made.loan_id == loan_id) {
                    l.repaid = true;
                }
            }
            EventKind::LoanDue(LoanDue { loan_id, .. }) => {
                if let Some(l) = out.iter_mut().find(|l| l.made.loan_id == loan_id) {
                    l.due.push((log, e.day));
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// A loan with its parties where they live now.
#[derive(Debug, Clone)]
pub struct LoanNow {
    pub loan: Loan,
    pub lender: Party,
    pub borrower: Party,
}

/// Every loan with its parties resolved to where they live now.
pub fn loans_now(store: &Store) -> Result<Vec<LoanNow>, StoreError> {
    let moves = Moves::read(store)?;
    Ok(loans(store)?
        .into_iter()
        .map(|l| LoanNow {
            lender: moves.resolve(&l.lender, l.made_seq),
            borrower: moves.resolve(&l.borrower, l.made_seq),
            loan: l,
        })
        .collect())
}

// ------------------------------------------------------------ the tie

fn flat(room: &RoomId) -> String {
    one_line(&cap(room.as_str()))
}

/// What a refusal says when `room` is not (or no longer) tied to this
/// room.
pub(crate) fn not_tied(room: &RoomId) -> String {
    format!("{} is not tied to this room", flat(room))
}

/// The open tie between this room and the living room `room`, if any.
pub(crate) fn tie_with(engine: &Engine, room: &RoomId) -> Result<Option<String>, EngineError> {
    Ok(crate::ties::tied_living(
        &engine.store.lock(),
        &engine.room_id,
        room,
    )?)
}

/// A tied room's resident and its name, or the refusal to return.
pub(crate) type Across = Result<(Party, String), String>;

/// A resident of a tied room named `<id>@<room>` by `to`: `None` when `to`
/// is not such a name for this caller (neighbours off, a guest caller, an
/// id without a room, this room, or a guest of today), so the caller's
/// usual check applies; else the party and its name, or the refusal.
pub(crate) fn tied_resident(
    engine: &Engine,
    site: &CallSite<'_>,
    to: &str,
    done: &str,
) -> Result<Option<Across>, EngineError> {
    if !engine.society.neighbours {
        return Ok(None);
    }
    let Some((id, room)) = to.split_once('@') else {
        return Ok(None);
    };
    let room = RoomId::new(room.trim());
    if id.is_empty() || room.as_str().is_empty() || room == engine.room_id {
        return Ok(None);
    }
    if crate::envoys::guest_seat(engine, site.persona)?.is_some()
        || crate::envoys::guest_named(engine, &PersonaId::new(to))?.is_some()
    {
        return Ok(None);
    }
    if tie_with(engine, &room)?.is_none() {
        return Ok(Some(Err(format!("{}, so {done}.", not_tied(&room)))));
    }
    let id = PersonaId::new(id);
    let store = engine.store.lock();
    let living = store.living_personas(&room)?;
    let Some(p) = living.iter().find(|p| p.persona_id == id) else {
        let ids: Vec<String> = living
            .iter()
            .map(|p| qualified(&room, &p.persona_id).to_string())
            .collect();
        return Ok(Some(Err(format!(
            "There is no one in {} with the id {}, so {done}. You can use: {}.",
            flat(&room),
            one_line(&cap(id.as_str())),
            if ids.is_empty() {
                "no one".to_owned()
            } else {
                ids.join(", ")
            }
        ))));
    };
    if crate::envoys::away(&store, &room, &id)? {
        return Ok(Some(Err(format!(
            "{} is away as an envoy, so {done}.",
            one_line(&cap(&p.name))
        ))));
    }
    Ok(Some(Ok((Party { room, id }, p.name.clone()))))
}

/// A resident's payment to a resident of a tied room: the debit half here,
/// the credit half in `to`'s log, one transaction; then the loans it
/// repays. Checked by the caller.
pub(crate) fn pay_across(
    engine: &mut Engine,
    site: &CallSite<'_>,
    to: &Party,
    amount: u32,
    memo: String,
) -> Result<(), EngineError> {
    let here = engine.room_id.clone();
    let transfer_id = engine.ids().next_id(prefix::TRANSFER);
    let mine = engine
        .event_now(
            site.actor.clone(),
            EventKind::WealthPaid(WealthPaid {
                transfer_id: transfer_id.clone(),
                from: account(site.persona),
                to: account(&to.in_log(&here)),
                amount,
                memo: memo.clone(),
                side: PaySide::Debit,
            }),
        )
        .turn(site.turn_id.clone())
        .caused_by(site.called.clone());
    let theirs = home_event(
        engine,
        &to.room,
        Actor::system(ACTOR),
        EventKind::WealthPaid(WealthPaid {
            transfer_id,
            from: account(&qualified(&here, site.persona)),
            to: account(&to.id),
            amount,
            memo,
            side: PaySide::Credit,
        }),
    )?
    .caused_by(site.called.clone());
    let written = engine.store.lock().append_all(vec![mine, theirs])?;
    let payer = Party {
        room: here,
        id: site.persona.clone(),
    };
    repay_covered(engine, &payer, to, &written[0].id)
}

/// A resident's loan to a resident of a tied room: two `loan.made` halves
/// (the lender's debits, the borrower's credits), one `loan_id` and one
/// `transfer_id`, one transaction. `due_day` is in this room's days.
/// Returns the loan's id.
#[allow(clippy::too_many_arguments)]
pub(crate) fn lend_across(
    engine: &mut Engine,
    site: &CallSite<'_>,
    to: &Party,
    amount: u32,
    due_day: u32,
    terms: String,
    interest: u32,
) -> Result<String, EngineError> {
    let here = engine.room_id.clone();
    let loan_id = engine.ids().next_id(prefix::LOAN);
    let transfer_id = engine.ids().next_id(prefix::TRANSFER);
    let half = |lender: PersonaId, borrower: PersonaId, side: PaySide| {
        EventKind::LoanMade(LoanMade {
            loan_id: loan_id.clone(),
            lender,
            borrower,
            amount,
            due_day,
            terms: terms.clone(),
            interest,
            transfer_id: Some(transfer_id.clone()),
            side: Some(side),
        })
    };
    let mine = engine
        .event_now(
            site.actor.clone(),
            half(site.persona.clone(), to.in_log(&here), PaySide::Debit),
        )
        .turn(site.turn_id.clone())
        .caused_by(site.called.clone());
    let theirs = home_event(
        engine,
        &to.room,
        Actor::system(ACTOR),
        half(
            qualified(&here, site.persona),
            to.id.clone(),
            PaySide::Credit,
        ),
    )?
    .caused_by(site.called.clone());
    engine.store.lock().append_all(vec![mine, theirs])?;
    Ok(loan_id)
}

// v4 Task 3; Task 4's merge moves a treasury with these halves too.
/// The two halves of `amount` coins from this room's treasury to `other`'s
/// (`treasury` → `{"room": other}` here, `{"room": here}` → `treasury`
/// there), unappended: the caller appends them in one `append_all`.
pub fn treasury_halves(
    engine: &Engine,
    other: &RoomId,
    amount: u32,
    memo: &str,
    cause: &EventId,
) -> Result<Vec<NewEvent>, EngineError> {
    let transfer_id = engine.ids().next_id(prefix::TRANSFER);
    let mine = engine
        .event_now(
            Actor::system(ACTOR),
            EventKind::WealthPaid(WealthPaid {
                transfer_id: transfer_id.clone(),
                from: Account::Treasury,
                to: Account::Room(other.clone()),
                amount,
                memo: memo.to_owned(),
                side: PaySide::Debit,
            }),
        )
        .caused_by(cause.clone());
    let theirs = home_event(
        engine,
        other,
        Actor::system(ACTOR),
        EventKind::WealthPaid(WealthPaid {
            transfer_id,
            from: Account::Room(engine.room_id.clone()),
            to: Account::Treasury,
            amount,
            memo: memo.to_owned(),
            side: PaySide::Credit,
        }),
    )?
    .caused_by(cause.clone());
    Ok(vec![mine, theirs])
}

/// Whether `pay_room {room, amount, reason}` holds now (at proposal and
/// again at the close): `Ok(Err(reason))` is a plain refusal.
pub(crate) fn check_pay_room(
    engine: &Engine,
    room: &RoomId,
    amount: u32,
) -> Result<Result<(), String>, EngineError> {
    if !engine.society.neighbours {
        return Ok(Err(crate::ties::NO_OTHER_ROOMS.to_owned()));
    }
    if tie_with(engine, room)?.is_none() {
        return Ok(Err(not_tied(room)));
    }
    let treasury = engine
        .store
        .lock()
        .balance(&engine.room_id, &Account::Treasury)?;
    if amount < 1 {
        return Ok(Err(
            "A payment to another room's treasury is at least 1 coin".to_owned(),
        ));
    }
    if i64::from(amount) > treasury {
        return Ok(Err(format!(
            "the treasury holds {treasury} coins and {amount} is more than that"
        )));
    }
    Ok(Ok(()))
}

/// A passed `pay_room` (checked again just before): the treasury halves,
/// one transaction.
pub(crate) fn pay_room(
    engine: &mut Engine,
    room: &RoomId,
    amount: u32,
    reason: &str,
    cause: &EventId,
) -> Result<(), EngineError> {
    let halves = treasury_halves(engine, room, amount, reason, cause)?;
    engine.store.lock().append_all(halves)?;
    Ok(())
}

// ----------------------------------------------------------- repayment

/// `loan.repaid` for each open loan from `payer` to `payee` (both where
/// they live now) that the payments between them now cover. Every
/// payment from the borrower to the lender, in any room or across a tie,
/// is allocated to the pair's loans oldest first (a payment counts for a
/// loan only if it was made after the loan, and what an earlier loan took
/// is not available to a later one). `loan.repaid` goes in the lender's
/// current log.
pub(crate) fn repay_covered(
    engine: &mut Engine,
    payer: &Party,
    payee: &Party,
    cause: &EventId,
) -> Result<(), EngineError> {
    // v4 final review (Minor 8): every payment is loaded only when a loan
    // is open at all, and then only when one of this pair's is.
    let all = loans(&engine.store.lock())?;
    if all.iter().all(|l| l.repaid) {
        return Ok(());
    }
    let moves = Moves::read(&engine.store.lock())?;
    let pair: Vec<Loan> = all
        .into_iter()
        .filter(|l| {
            moves.resolve(&l.lender, l.made_seq) == *payee
                && moves.resolve(&l.borrower, l.made_seq) == *payer
        })
        .collect();
    if pair.iter().all(|l| l.repaid) {
        return Ok(());
    }
    let paid = engine.store.lock().society_events(&["wealth.paid"], None)?;
    // (seq, coins not yet allocated), in log order; one half per payment.
    let mut pool: Vec<(u64, u64)> = paid
        .iter()
        .filter_map(|e| {
            let log = room_of(e)?;
            match &e.body {
                EventKind::WealthPaid(WealthPaid {
                    from: Account::Persona(a),
                    to: Account::Persona(b),
                    amount,
                    side,
                    ..
                }) if *side != PaySide::Credit
                    && moves.resolve(&Party::named(&log, a), e.seq) == *payer
                    && moves.resolve(&Party::named(&log, b), e.seq) == *payee =>
                {
                    Some((e.seq, u64::from(*amount)))
                }
                _ => None,
            }
        })
        .collect();
    for l in pair {
        let mut need = u64::from(l.owed());
        for (seq, left) in &mut pool {
            if need == 0 {
                break;
            }
            if *seq > l.made_seq {
                let take = need.min(*left);
                *left -= take;
                need -= take;
            }
        }
        if need == 0 && !l.repaid {
            let body = EventKind::LoanRepaid(LoanRepaid {
                loan_id: l.made.loan_id.clone(),
                principal: Some(l.made.amount),
                interest: Some(l.owed() - l.made.amount),
                transfer_id: None,
                side: None,
            });
            let new = if payee.room == engine.room_id {
                engine.event_now(Actor::system(ACTOR), body)
            } else {
                home_event(engine, &payee.room, Actor::system(ACTOR), body)?
            };
            engine.append(new.caused_by(cause.clone()))?;
        }
    }
    Ok(())
}

// ------------------------------------------------------------ day start

/// `loan.due` for each open loan whose lender lives in this room now, at
/// this room's first day start on or after its `due_day`, once.
pub(crate) fn record_due(engine: &mut Engine, cause: &EventId) -> Result<(), EngineError> {
    let here = engine.room_id.clone();
    let all = loans_now(&engine.store.lock())?;
    for l in all {
        if l.lender.room != here
            || l.loan.repaid
            || !l.loan.due.is_empty()
            || engine.day < l.loan.made.due_day
        {
            continue;
        }
        let body = EventKind::LoanDue(LoanDue {
            loan_id: l.loan.made.loan_id.clone(),
            lender: l.lender.in_log(&here),
            borrower: l.borrower.in_log(&here),
            owed: l.loan.owed(),
        });
        engine.append(crate::wealth::system(engine, body).caused_by(cause.clone()))?;
    }
    Ok(())
}

// ------------------------------------------------------------- prompts

/// The loan lines of a coins block for `me`: its own loans (`Your
/// loans: …`), and the loans of this room's residents that are due
/// (`Due today: …` for this room's day; `Due on room_1's day 3: …` for a
/// lender in another room). `name_of` names a persona of this room.
pub(crate) fn loan_lines(
    engine: &Engine,
    me: &Party,
    name_of: &dyn Fn(&PersonaId) -> String,
) -> Result<(Vec<String>, Vec<String>), EngineError> {
    let here = &engine.room_id;
    let store = engine.store.lock();
    let all = loans_now(&store)?;
    let mut names: std::collections::BTreeMap<
        RoomId,
        std::collections::BTreeMap<PersonaId, String>,
    > = std::collections::BTreeMap::new();
    let mut who = |p: &Party| -> Result<String, StoreError> {
        if p.room == *here {
            return Ok(name_of(&p.id));
        }
        if !names.contains_key(&p.room) {
            names.insert(p.room.clone(), store.persona_names(&p.room)?);
        }
        let name = names
            .get(&p.room)
            .and_then(|m| m.get(&p.id))
            .map_or_else(|| p.id.to_string(), String::clone);
        Ok(format!(
            "{} ({})",
            crate::wealth::short_name(&name),
            one_line(&cap(p.in_log(here).as_str()))
        ))
    };
    let owed_text = |l: &Loan| {
        if l.made.interest == 0 {
            l.made.amount.to_string()
        } else {
            format!(
                "{} ({} lent + {} interest)",
                l.owed(),
                l.made.amount,
                l.owed() - l.made.amount
            )
        }
    };
    let mut mine: Vec<String> = vec![];
    for l in all.iter().filter(|l| !l.loan.repaid) {
        let by = if l.lender.room == *here {
            format!("day {}", l.loan.made.due_day)
        } else {
            format!("{}'s day {}", flat(&l.lender.room), l.loan.made.due_day)
        };
        if l.borrower == *me {
            mine.push(format!(
                "you owe {} {} by {by}.",
                who(&l.lender)?,
                owed_text(&l.loan)
            ));
        } else if l.lender == *me {
            mine.push(format!(
                "{} owes you {} by {by}.",
                who(&l.borrower)?,
                owed_text(&l.loan)
            ));
        }
    }
    let mut lines = vec![];
    if !mine.is_empty() {
        lines.push(format!("Your loans: {}", mine.join(" ")));
    }
    let mut due = vec![];
    let mut today: Vec<String> = vec![];
    let mut elsewhere: Vec<String> = vec![];
    for l in all
        .iter()
        .filter(|l| !l.loan.repaid && (l.lender.room == *here || l.borrower.room == *here))
    {
        for (log, day) in &l.loan.due {
            let Some(day) = day else { continue };
            let current = if log == here {
                engine.day
            } else {
                store.last_started_day(log)?
            };
            if *day != current {
                continue;
            }
            let fact = format!(
                "{} owes {} {} coins.",
                who(&l.borrower)?,
                who(&l.lender)?,
                l.loan.owed()
            );
            if log == here {
                today.push(fact);
            } else {
                elsewhere.push(format!("Due on {}'s day {day}: {fact}", flat(log)));
            }
        }
    }
    if !today.is_empty() {
        due.push(format!("Due today: {}", today.join(" ")));
    }
    due.extend(elsewhere);
    Ok((lines, due))
}
