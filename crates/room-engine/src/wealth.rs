//! v3 Task 2 (wealth design; plan R4..R7, R20): coins.
//!
//! A room with `[society] wealth = true` has the room rule `economy`
//! ([`crate::rules::v3_economy`]) and a coin ledger folded from the log
//! (`wealth_ledger`; a balance is the sum of an account's deltas). Coins are
//! minted in exactly three ways: a `seed` (a resident with no ledger row
//! ever), the daily `income`, and a `citation` (someone else cites your
//! note). Personas move or promise coins with `pay`, `lend`, `pact` and
//! `accept_pact`; a refusal is a plain tool result and records nothing.
//!
//! Everything here is derived from the log, so a resumed day and a replay
//! agree: [`day_start`] skips whatever the day already recorded.
//!
//! What a prompt shows ([`prompt_block`], [`how_line`]): balances, the
//! persona's own loans and pacts, loans due today, and the prices. Never
//! who earned a coin from whom.

use std::collections::BTreeMap;

use room_core::event::{Actor, Event};
use room_core::id::{EventId, PersonaId, RoomId, prefix};
use room_core::kinds::{
    Account, Act, CommonsNoted, EventKind, LoanDue, LoanMade, LoanRepaid, MintWhy, PactAccepted,
    PactProposed, PaySide, SpendOn, TaxBase, TaxTo, ToolOutcome, WealthMinted, WealthPaid,
    WealthSpent, WealthTaxed,
};
use room_tools::tools::{ACCEPT_PACT, LEND, PACT, PAY, example};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::prompt::{cap, one_line};
use crate::votes::CallSite;

pub use crate::rules::ECONOMY_RULE;

/// The actor of every system wealth event.
pub const ACTOR: &str = "wealth";
/// The longest memo of a payment, in characters.
pub const MEMO_MAX: usize = 200;
/// The longest terms of a loan.
pub const LOAN_TERMS_MAX: usize = 300;
/// The longest terms of a pact.
pub const PACT_TERMS_MAX: usize = 500;
/// A loan falls due at most this many days after the day it is made.
pub const LOAN_DAYS_MAX: u32 = 30;
// v3.2 Task 5
/// The most interest a loan may carry, in percent of its principal.
pub const LOAN_INTEREST_MAX: u64 = 100;
/// Pacts one persona may propose in a day.
pub const PACTS_PER_DAY: u32 = 3;
/// One free note a beat plus up to two bought (plan Global Constraints).
pub const MAX_NOTES_PER_BEAT: u32 = 3;
/// A name in a coins line is cut to this many characters.
const NAME_CAP: usize = 40;

// v3 Task 2 (R4)
/// The `economy` rule's value: prices and income. Survival numbers and the
/// founding cost are code constants, not rule fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Economy {
    /// Coins a resident is seeded with.
    pub start: u32,
    /// Coins every resident gets at each day start.
    pub income: u32,
    /// Coins an author gets when another resident cites its note.
    pub cite: u32,
    /// The most citations of one note that pay in a day.
    pub cite_cap: u32,
    /// A beat beyond a persona's free ones.
    pub beat: u32,
    /// Each note after the first in a beat.
    pub note: u32,
    pub web_search: u32,
    /// A letter to Mustafa (`contact_user`).
    pub email: u32,
    /// A child, paid by both parents.
    pub birth: u32,
    /// What a child starts with, from the treasury.
    pub child_start: u32,
    // v3.2 Task 1: the day from whose start `income` is 0 (absent: never).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub income_ends: Option<u32>,
}

impl Economy {
    /// The value a room is seeded with (the wealth design's table).
    /// v3.2 Task 1: no daily income; coins are earned.
    pub const DEFAULT: Economy = Economy {
        start: 10,
        income: 0,
        cite: 1,
        cite_cap: 3,
        beat: 2,
        note: 1,
        web_search: 3,
        email: 5,
        birth: 20,
        child_start: 10,
        income_ends: None,
    };

    // v3.2 Task 1
    /// The income paid at the start of `day`: `income`, or 0 from
    /// `income_ends` on.
    pub fn income_on(&self, day: u32) -> u32 {
        if self.income_ends.is_some_and(|n| day >= n) {
            0
        } else {
            self.income
        }
    }

    /// The rule value as JSON.
    pub fn to_value(self) -> Value {
        serde_json::to_value(self).expect("an Economy serialises")
    }
}

/// The room's `economy`, or `None` when it has no such rule.
pub fn economy(engine: &Engine) -> Result<Option<Economy>, EngineError> {
    let Some((_, value)) = engine
        .store
        .lock()
        .current_rule(&engine.room_id, ECONOMY_RULE)?
    else {
        return Ok(None);
    };
    serde_json::from_value(value)
        .map(Some)
        .map_err(|e| EngineError::Rules(format!("rule `economy` does not fit its schema: {e}")))
}

/// The ledger account of a persona.
pub fn account(p: &PersonaId) -> Account {
    Account::Persona(p.clone())
}

/// `p`'s balance, or the store's error.
pub fn try_balance(engine: &Engine, p: &PersonaId) -> Result<i64, EngineError> {
    Ok(engine.store.lock().balance(&engine.room_id, &account(p))?)
}

/// `p`'s balance in coins, with the plan's signature. A store read that
/// fails is unrecoverable corruption, not "no coins", so this panics rather
/// than answer 0; code that can propagate an error uses [`try_balance`].
pub fn balance(engine: &Engine, p: &PersonaId) -> i64 {
    try_balance(engine, p).expect("the ledger could not be read")
}

// v3 Task 3 (R8)
impl Economy {
    /// The price of `on` under this rule (`Birth` is the whole price of a
    /// child; `Founding` is a code constant, not a rule field, and 0 here).
    pub fn price(&self, on: SpendOn) -> u32 {
        match on {
            SpendOn::Beat => self.beat,
            SpendOn::Note => self.note,
            SpendOn::WebSearch => self.web_search,
            SpendOn::Email => self.email,
            SpendOn::Birth => self.birth,
            SpendOn::Founding => 0,
        }
    }
}

// v3 Task 3
/// The price of `on` in this room right now: `None` without wealth (or
/// without the rule), so nothing is priced; `Some(0)` is free.
pub fn price(engine: &Engine, on: SpendOn) -> Result<Option<u32>, EngineError> {
    if !engine.society.wealth {
        return Ok(None);
    }
    Ok(economy(engine)?.map(|e| e.price(on)))
}

// v3 Task 3
/// Charges `by` the price of `on` (to the treasury), recording
/// `wealth.spent` caused by `caused_by`. `Ok(true)`: paid, or nothing to
/// pay (no wealth, or price 0: nothing is recorded). `Ok(false)`: `by`
/// cannot pay; nothing is recorded.
pub fn charge(
    engine: &mut Engine,
    by: &PersonaId,
    on: SpendOn,
    ref_id: Option<String>,
    caused_by: &EventId,
) -> Result<bool, EngineError> {
    match price(engine, on)? {
        None | Some(0) => Ok(true),
        Some(amount) => charge_amount(engine, by, on, amount, ref_id, caused_by),
    }
}

// v3 Task 3
/// [`charge`] with an explicit `amount` (a birth share).
pub fn charge_amount(
    engine: &mut Engine,
    by: &PersonaId,
    on: SpendOn,
    amount: u32,
    ref_id: Option<String>,
    caused_by: &EventId,
) -> Result<bool, EngineError> {
    if amount == 0 {
        return Ok(true);
    }
    if try_balance(engine, by)? < i64::from(amount) {
        return Ok(false);
    }
    let body = EventKind::WealthSpent(WealthSpent {
        by: by.clone(),
        amount,
        on,
        ref_id,
    });
    engine.append(system(engine, body).caused_by(caused_by.clone()))?;
    Ok(true)
}

// v3 Task 3 (R7)
/// Coins from the treasury to `to` (`wealth.paid`, system); a no-op for 0.
pub(crate) fn from_treasury(
    engine: &mut Engine,
    to: &PersonaId,
    amount: u32,
    memo: &str,
    cause: &EventId,
) -> Result<(), EngineError> {
    if amount == 0 {
        return Ok(());
    }
    let body = EventKind::WealthPaid(WealthPaid {
        transfer_id: engine.ids().next_id(prefix::TRANSFER),
        from: Account::Treasury,
        to: account(to),
        amount,
        memo: memo.to_owned(),
        side: PaySide::Both,
    });
    engine.append(system(engine, body).caused_by(cause.clone()))?;
    Ok(())
}

// v3 Task 3 (R7)
/// A chosen child's start: `child_start` coins from the treasury. A
/// no-op without wealth. The treasury holds at least the birth price just
/// paid, and `child_start <= birth`.
pub fn pay_child(
    engine: &mut Engine,
    child: &PersonaId,
    cause: &EventId,
) -> Result<(), EngineError> {
    if !engine.society.wealth {
        return Ok(());
    }
    let Some(eco) = economy(engine)? else {
        return Ok(());
    };
    from_treasury(
        engine,
        child,
        eco.child_start,
        "start of a chosen child",
        cause,
    )
}

// v3 Task 3 (R7)
/// The memo of a birth share given back.
pub const REFUND_MEMO: &str = "refund: no child was born";

// v3 final fix wave (M2)
/// The refunds of a wish whose child was not born, unappended (the caller
/// appends them with the lapse, in one write): to each of `parents`, what
/// it paid for this wish (`wealth.spent {on: birth}` caused by `cause`)
/// less what was already refunded for it (`wealth.paid` from the treasury
/// caused by `cause`), and never more than the treasury holds. Empty
/// without wealth or when nothing is owed, so a resumed tick refunds
/// nobody twice.
pub fn refund_events(
    engine: &Engine,
    parents: &[&PersonaId],
    cause: &EventId,
) -> Result<Vec<room_core::event::NewEvent>, EngineError> {
    if !engine.society.wealth {
        return Ok(vec![]);
    }
    let (events, mut treasury) = {
        let store = engine.store.lock();
        (
            store.events_on_day(
                &engine.room_id,
                &["wealth.spent", "wealth.paid"],
                engine.day,
            )?,
            store.balance(&engine.room_id, &Account::Treasury)?,
        )
    };
    let mut out = vec![];
    for who in parents {
        let mut owed: i64 = 0;
        for e in events
            .iter()
            .filter(|e| e.caused_by.as_ref() == Some(cause))
        {
            match &e.body {
                EventKind::WealthSpent(s) if s.on == SpendOn::Birth && s.by == **who => {
                    owed += i64::from(s.amount);
                }
                EventKind::WealthPaid(p) if p.from == Account::Treasury && p.to == account(who) => {
                    owed -= i64::from(p.amount);
                }
                _ => {}
            }
        }
        let amount = owed.min(treasury);
        if amount <= 0 {
            continue;
        }
        treasury -= amount;
        let body = EventKind::WealthPaid(WealthPaid {
            transfer_id: engine.ids().next_id(prefix::TRANSFER),
            from: Account::Treasury,
            to: account(who),
            amount: u32::try_from(amount).unwrap_or(u32::MAX),
            memo: REFUND_MEMO.to_owned(),
            side: PaySide::Both,
        });
        out.push(system(engine, body).caused_by(cause.clone()));
    }
    Ok(out)
}

// v3 Task 3 fix round 1 (R8)
/// Coins held back for the beat `persona` is speaking in: when its free
/// beats are used up the turn is a bought beat, and the beat price is
/// reserved so no other spend of the turn can leave it unable to pay. 0
/// in a free beat, without an allowance or without wealth. Derived from
/// the log (the turn's own words are not recorded yet).
pub fn reserve(engine: &Engine, persona: &PersonaId) -> Result<i64, EngineError> {
    let Some(price) = price(engine, SpendOn::Beat)? else {
        return Ok(0);
    };
    let bought = crate::allowance::ledger(engine)?.is_some_and(|l| l.of(persona).left <= 0);
    Ok(if bought { i64::from(price) } else { 0 })
}

// v3 Task 3 fix round 1
/// What `persona` may spend on anything but its beat right now: its
/// balance less [`reserve`], never below 0.
pub fn spendable(engine: &Engine, persona: &PersonaId) -> Result<i64, EngineError> {
    Ok((try_balance(engine, persona)? - reserve(engine, persona)?).max(0))
}

// v3 Task 3 (R8)
/// Notes `persona` may write this beat: its `notes` so far (at least the
/// free one) plus as many as it can pay `note` for, at most
/// [`MAX_NOTES_PER_BEAT`]. 1 without wealth.
pub fn note_limit(engine: &Engine, persona: &PersonaId, notes: u32) -> Result<u32, EngineError> {
    let Some(price) = price(engine, SpendOn::Note)? else {
        return Ok(1);
    };
    let can = if price == 0 {
        MAX_NOTES_PER_BEAT
    } else {
        let have = spendable(engine, persona)?;
        u32::try_from(have / i64::from(price)).unwrap_or(MAX_NOTES_PER_BEAT)
    };
    Ok(notes.max(1).saturating_add(can).min(MAX_NOTES_PER_BEAT))
}

fn message(text: String) -> Value {
    json!({ "message": text })
}

fn failed(text: String) -> Result<(ToolOutcome, Value), EngineError> {
    Ok((ToolOutcome::Failed, message(text)))
}

pub(crate) fn system(engine: &Engine, body: EventKind) -> room_core::event::NewEvent {
    engine.event_now(Actor::system(ACTOR), body)
}

// ------------------------------------------------------------- loans etc

/// One loan as the log has it.
#[derive(Debug, Clone)]
struct Loan {
    made: LoanMade,
    made_seq: u64,
    repaid: bool,
    due_recorded_on: Vec<u32>,
}

// v3.2 Task 5
/// What a loan of `amount` at `pct` percent owes: the principal plus the
/// interest, rounded up to a whole coin.
pub fn loan_owed(amount: u32, pct: u32) -> u32 {
    amount.saturating_add(loan_interest(amount, pct))
}

// v3.2 Task 5
/// The interest of a loan of `amount` at `pct` percent: ceil(amount × pct
/// ÷ 100).
pub fn loan_interest(amount: u32, pct: u32) -> u32 {
    let n = u64::from(amount) * u64::from(pct);
    u32::try_from(n.div_ceil(100)).unwrap_or(u32::MAX)
}

impl Loan {
    fn owed(&self) -> u32 {
        loan_owed(self.made.amount, self.made.interest)
    }
}

/// `11 (10 lent + 1 interest)` or just `10` without interest.
fn owed_text(l: &Loan) -> String {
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
}

fn loans(engine: &Engine) -> Result<Vec<Loan>, EngineError> {
    let events = engine.store.lock().society_events(
        &["loan.made", "loan.due", "loan.repaid"],
        Some(&engine.room_id),
    )?;
    let mut out: Vec<Loan> = vec![];
    for e in events {
        match e.body {
            EventKind::LoanMade(made) => out.push(Loan {
                made,
                made_seq: e.seq,
                repaid: false,
                due_recorded_on: vec![],
            }),
            EventKind::LoanRepaid(LoanRepaid { loan_id, .. }) => {
                if let Some(l) = out.iter_mut().find(|l| l.made.loan_id == loan_id) {
                    l.repaid = true;
                }
            }
            EventKind::LoanDue(LoanDue { loan_id, .. }) => {
                if let (Some(l), Some(day)) =
                    (out.iter_mut().find(|l| l.made.loan_id == loan_id), e.day)
                {
                    l.due_recorded_on.push(day);
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// One pact as the log has it.
#[derive(Debug, Clone)]
struct PactRow {
    proposed: PactProposed,
    accepted: bool,
}

fn pacts(engine: &Engine) -> Result<Vec<PactRow>, EngineError> {
    let events = engine
        .store
        .lock()
        .society_events(&["pact.proposed", "pact.accepted"], Some(&engine.room_id))?;
    let mut out: Vec<PactRow> = vec![];
    for e in events {
        match e.body {
            EventKind::PactProposed(proposed) => out.push(PactRow {
                proposed,
                accepted: false,
            }),
            EventKind::PactAccepted(PactAccepted { pact_id, .. }) => {
                if let Some(p) = out.iter_mut().find(|p| p.proposed.pact_id == pact_id) {
                    p.accepted = true;
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

// ------------------------------------------------------------ day start

/// The standing income tax: `(rate, to)` of the latest passed `tax` act
/// whose base is income (a rate of 0 repeals), if any.
fn income_tax(engine: &Engine) -> Result<Option<(f64, TaxTo)>, EngineError> {
    let events = engine
        .store
        .lock()
        .society_events(&["act.proposed", "act.passed"], Some(&engine.room_id))?;
    let mut proposed: BTreeMap<String, Act> = BTreeMap::new();
    let mut standing = None;
    for e in events {
        match e.body {
            EventKind::ActProposed(p) => {
                proposed.insert(p.vote_id.to_string(), p.act);
            }
            EventKind::ActPassed(p) => {
                if let Some(Act::Tax {
                    rate,
                    from: TaxBase::Income,
                    to,
                }) = proposed.get(p.vote_id.as_str())
                {
                    let rate = rate.get().clamp(0.0, 1.0);
                    standing = (rate > 0.0).then_some((rate, *to));
                }
            }
            _ => {}
        }
    }
    Ok(standing)
}

/// Run at each day's start, right after `day.started` (and again on a
/// resumed day that has not begun speaking): the seed for every resident
/// without a ledger row, the day's income, the standing income tax, and
/// `loan.due` for the loans falling due today. Idempotent: each step skips
/// what the day already recorded.
pub fn day_start(engine: &mut Engine, cause: &EventId) -> Result<(), EngineError> {
    if !engine.society.wealth {
        return Ok(());
    }
    let Some(eco) = economy(engine)? else {
        return Ok(());
    };
    let day = engine.day;
    let room = engine.room_id.clone();
    let living: Vec<PersonaId> = engine
        .store
        .lock()
        .living_personas(&room)?
        .into_iter()
        .map(|p| p.persona_id)
        .collect();
    // 1. seed_missing: no ledger row ever in this room.
    if eco.start > 0 {
        let touched = engine.store.lock().balances(&room)?;
        for p in &living {
            let key = room_store::account_key(&account(p));
            if touched.contains_key(&key) {
                continue;
            }
            mint(engine, p, eco.start, MintWhy::Seed, cause)?;
        }
    }
    // 2. income, in seat order, once a day each.
    let today =
        engine
            .store
            .lock()
            .events_on_day(&room, &["wealth.minted", "wealth.taxed"], day)?;
    let mut income_today: BTreeMap<PersonaId, u32> = BTreeMap::new();
    for e in &today {
        if let EventKind::WealthMinted(m) = &e.body {
            if let (MintWhy::Income, Account::Persona(p)) = (m.why, &m.to) {
                *income_today.entry(p.clone()).or_default() += m.amount;
            }
        }
    }
    let income = eco.income_on(day); // v3.2 Task 1
    if income > 0 {
        for p in &living {
            if income_today.contains_key(p) {
                continue;
            }
            mint(engine, p, income, MintWhy::Income, cause)?;
            income_today.insert(p.clone(), income);
        }
    }
    // 3. the standing income tax, once a day.
    let taxed_today = today.iter().any(|e| {
        matches!(&e.body, EventKind::WealthTaxed(t) if t.from == TaxBase::Income && t.vote_id.is_none())
    });
    if !taxed_today && let Some((rate, to)) = income_tax(engine)? {
        tax_income(engine, &living, &income_today, rate, to, cause)?;
    }
    // 4. loans falling due today and not yet repaid.
    for l in loans(engine)? {
        if l.made.due_day == day && !l.repaid && !l.due_recorded_on.contains(&day) {
            let body = EventKind::LoanDue(LoanDue {
                loan_id: l.made.loan_id.clone(),
                lender: l.made.lender.clone(),
                borrower: l.made.borrower.clone(),
                owed: l.owed(), // v3.2 Task 5
            });
            engine.append(system(engine, body).caused_by(cause.clone()))?;
        }
    }
    Ok(())
}

fn mint(
    engine: &mut Engine,
    to: &PersonaId,
    amount: u32,
    why: MintWhy,
    cause: &EventId,
) -> Result<(), EngineError> {
    let body = EventKind::WealthMinted(WealthMinted {
        to: account(to),
        amount,
        why,
        note_id: None,
        cited_by: None,
    });
    engine.append(system(engine, body).caused_by(cause.clone()))?;
    Ok(())
}

// v3 Task 4
/// `floor(rate × base)`; `+ 1e-9` keeps 0.1 × 10 from floating down to 0.
fn floor_cut(rate: f64, base: u32) -> u32 {
    let cut = ((rate * f64::from(base)) + 1e-9).floor();
    if cut.is_finite() && cut >= 0.0 {
        // Truncation is the floor taken just above; the cut never exceeds
        // the base, a u32.
        cut as u32
    } else {
        0
    }
}

// v3 Task 4 (R5)
/// The one-off wealth levy of a passed `tax {from: wealth}`: each living
/// resident gives `floor(rate × balance)`; to the treasury, or split
/// equally (floor) among the residents with the remainder to the treasury.
/// `wealth.taxed` carries the vote id.
pub(crate) fn levy_wealth(
    engine: &mut Engine,
    vote_id: &room_core::id::VoteId,
    rate: f64,
    to: TaxTo,
    cause: &EventId,
) -> Result<(), EngineError> {
    let living: Vec<PersonaId> = engine
        .store
        .lock()
        .living_personas(&engine.room_id)?
        .into_iter()
        .map(|p| p.persona_id)
        .collect();
    let mut taken: BTreeMap<PersonaId, u32> = BTreeMap::new();
    for p in &living {
        let have = u32::try_from(try_balance(engine, p)?.max(0)).unwrap_or(u32::MAX);
        let cut = floor_cut(rate, have).min(have);
        if cut > 0 {
            taken.insert(p.clone(), cut);
        }
    }
    let total: u32 = taken.values().sum();
    let (shares, treasury) = match to {
        TaxTo::Treasury => (BTreeMap::new(), total),
        TaxTo::EqualShares => {
            // v3 Task 8 (R5, R10): split among the present residents (an
            // away envoy is not here to share).
            let present = crate::votes::present_ids(engine)?;
            let n = u32::try_from(present.len()).unwrap_or(u32::MAX).max(1);
            let each = total / n;
            let shares: BTreeMap<PersonaId, u32> = if each > 0 {
                present.iter().map(|p| (p.clone(), each)).collect()
            } else {
                BTreeMap::new()
            };
            (shares, total - each * n)
        }
    };
    let finite = room_core::json::Finite::new(rate)
        .map_err(|_| EngineError::Rules("a tax rate was not finite".into()))?;
    let body = EventKind::WealthTaxed(WealthTaxed {
        vote_id: Some(vote_id.clone()),
        from: TaxBase::Wealth,
        rate: finite,
        to,
        taken,
        shares,
        treasury,
    });
    engine.append(system(engine, body).caused_by(cause.clone()))?;
    Ok(())
}

// v3 Task 4 (R6)
/// A passed fine: `taken = min(amount, balance)` goes to the treasury; both
/// `asked` and `taken` are recorded.
pub(crate) fn fine(
    engine: &mut Engine,
    vote_id: &room_core::id::VoteId,
    who: &PersonaId,
    amount: u32,
    reason: &str,
    cause: &EventId,
) -> Result<(), EngineError> {
    let have = u32::try_from(try_balance(engine, who)?.max(0)).unwrap_or(u32::MAX);
    let body = EventKind::WealthFined(room_core::kinds::WealthFined {
        vote_id: vote_id.clone(),
        persona: who.clone(),
        asked: amount,
        taken: amount.min(have),
        reason: reason.to_owned(),
    });
    engine.append(system(engine, body).caused_by(cause.clone()))?;
    Ok(())
}

/// R5: taken per persona = `floor(rate × income)`; to the treasury, or
/// split equally (floor) among the residents with the remainder to the
/// treasury.
fn tax_income(
    engine: &mut Engine,
    living: &[PersonaId],
    income: &BTreeMap<PersonaId, u32>,
    rate: f64,
    to: TaxTo,
    cause: &EventId,
) -> Result<(), EngineError> {
    let mut taken: BTreeMap<PersonaId, u32> = BTreeMap::new();
    for p in living {
        let cut = floor_cut(rate, income.get(p).copied().unwrap_or(0)); // v3 Task 4
        if cut > 0 {
            taken.insert(p.clone(), cut);
        }
    }
    let total: u32 = taken.values().sum();
    if total == 0 {
        return Ok(());
    }
    let (shares, treasury) = match to {
        TaxTo::Treasury => (BTreeMap::new(), total),
        TaxTo::EqualShares => {
            // v3 Task 8 (R5, R10): split among the present residents (an
            // away envoy is not here to share).
            let present = crate::votes::present_ids(engine)?;
            let n = u32::try_from(present.len()).unwrap_or(u32::MAX).max(1);
            let each = total / n;
            let shares: BTreeMap<PersonaId, u32> = if each > 0 {
                present.iter().map(|p| (p.clone(), each)).collect()
            } else {
                BTreeMap::new()
            };
            (shares, total - each * n)
        }
    };
    let finite = room_core::json::Finite::new(rate)
        .map_err(|_| EngineError::Rules("an income tax rate was not finite".into()))?;
    let body = EventKind::WealthTaxed(WealthTaxed {
        vote_id: None,
        from: TaxBase::Income,
        rate: finite,
        to,
        taken,
        shares,
        treasury,
    });
    engine.append(system(engine, body).caused_by(cause.clone()))?;
    Ok(())
}

// ----------------------------------------------------------- citations

/// After a `commons.noted`: each cited note of this room authored by a
/// living resident other than the citer mints `cite` coins for its author,
/// while that note has minted fewer than `cite_cap` today.
pub fn on_note(engine: &mut Engine, note_event: &Event) -> Result<(), EngineError> {
    if !engine.society.wealth {
        return Ok(());
    }
    let EventKind::CommonsNoted(CommonsNoted { persona, cites, .. }) = &note_event.body else {
        return Ok(());
    };
    let Some(eco) = economy(engine)? else {
        return Ok(());
    };
    if eco.cite == 0 || eco.cite_cap == 0 {
        return Ok(());
    }
    let room = engine.room_id.clone();
    for note_id in cites {
        let author = engine.store.lock().commons_author(&room, note_id)?;
        let Some(author) = author else { continue };
        if author == *persona
            || engine
                .store
                .lock()
                .living_persona(&room, &author)?
                .is_none()
        {
            continue;
        }
        let minted_today = engine
            .store
            .lock()
            .events_on_day(&room, &["wealth.minted"], engine.day)?
            .iter()
            .filter(|e| {
                matches!(&e.body, EventKind::WealthMinted(m)
                    if m.why == MintWhy::Citation && m.note_id.as_deref() == Some(note_id.as_str()))
            })
            .count();
        if u32::try_from(minted_today).unwrap_or(u32::MAX) >= eco.cite_cap {
            continue;
        }
        let body = EventKind::WealthMinted(WealthMinted {
            to: account(&author),
            amount: eco.cite,
            why: MintWhy::Citation,
            note_id: Some(note_id.clone()),
            cited_by: Some(persona.clone()),
        });
        let mut new = system(engine, body).caused_by(note_event.id.clone());
        if let Some(turn) = &note_event.turn_id {
            new = new.turn(turn.clone());
        }
        engine.append(new)?;
    }
    Ok(())
}

// ------------------------------------------------------------ the tools

fn str_arg(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn int_arg(args: &Value, key: &str) -> Option<i64> {
    args.get(key).and_then(Value::as_i64)
}

/// Why wealth tools do nothing in a room without coins.
fn no_coins(tool: &str) -> Result<(ToolOutcome, Value), EngineError> {
    failed(format!(
        "There are no coins in this room, so {tool} did nothing."
    ))
}

/// A resident of the room named `to`, other than the caller: its name, or
/// the refusal to return.
fn counterpart(
    engine: &Engine,
    site: &CallSite<'_>,
    tool: &str,
    to: &str,
    done: &str,
) -> Result<Result<(PersonaId, String), String>, EngineError> {
    counterpart_in(engine, site, tool, to, done, false)
}

// v3 Task 8 (R9, R10, R21)
/// [`counterpart`]; with `guests`, a guest of today counts too (a resident
/// pays or pacts with a guest). A guest caller deals with residents only,
/// and nobody deals with a resident away as an envoy.
fn counterpart_in(
    engine: &Engine,
    site: &CallSite<'_>,
    tool: &str,
    to: &str,
    done: &str,
    guests: bool,
) -> Result<Result<(PersonaId, String), String>, EngineError> {
    let shape = format!("{tool} {}", example(tool));
    if to.is_empty() {
        return Ok(Err(format!(
            "{tool} needs the id of a persona of the room; {done}. Call it like {shape}."
        )));
    }
    if to == site.persona.as_str() {
        return Ok(Err(format!(
            "You cannot {tool} yourself; {done}. Call it like {shape}."
        )));
    }
    let living = engine.store.lock().living_personas(&engine.room_id)?;
    if let Some(p) = living.iter().find(|p| p.persona_id.as_str() == to) {
        // v3 Task 8 (R10)
        if crate::envoys::is_away(engine, &p.persona_id)? {
            return Ok(Err(format!(
                "{} is away as an envoy, so {done}.",
                one_line(&cap(&p.name))
            )));
        }
        return Ok(Ok((p.persona_id.clone(), p.name.clone())));
    }
    // v3 Task 8: a guest of today, for a resident caller.
    let caller_guest = crate::envoys::guest_seat(engine, site.persona)?.is_some();
    if guests
        && !caller_guest
        && let Some((g, name)) = crate::envoys::guest_named(engine, &PersonaId::new(to))?
    {
        return Ok(Ok((g.id, name)));
    }
    let others: Vec<String> = living
        .iter()
        .filter(|p| p.persona_id != *site.persona)
        .map(|p| p.persona_id.to_string())
        .collect();
    Ok(Err(format!(
        "There is no one in the room with the id {}, so {done}. You can use: {}. Call it like \
         {shape}.",
        one_line(&cap(to)),
        if others.is_empty() {
            "no one".to_owned()
        } else {
            others.join(", ")
        }
    )))
}

/// The amount of a `pay` or `lend`, checked against the caller's balance:
/// the whole number, or the refusal.
fn amount_of(
    engine: &Engine,
    site: &CallSite<'_>,
    tool: &str,
    args: &Value,
    done: &str,
) -> Result<Result<u32, String>, EngineError> {
    let shape = format!("{tool} {}", example(tool));
    let Some(n) = int_arg(args, "amount") else {
        return Ok(Err(format!(
            "{tool} needs `amount`, a whole number of coins; {done}. Call it like {shape}."
        )));
    };
    if n < 1 {
        return Ok(Err(format!(
            "The amount must be at least 1 coin; {done}. Call it like {shape}."
        )));
    }
    let have = purse(engine, site.persona)?; // v3 Task 3 fix round 1; v3 Task 8
    if n > have {
        return Ok(Err(format!(
            "{done}: you have {have} coins and {n} is more than that. Call it like {shape}."
        )));
    }
    Ok(Ok(u32::try_from(n).unwrap_or(u32::MAX)))
}

// v3 Task 8 (v3 design §7)
/// What `persona` may spend here: a guest's balance at home (it buys
/// nothing abroad, so nothing is reserved), else [`spendable`].
fn purse(engine: &Engine, persona: &PersonaId) -> Result<i64, EngineError> {
    match crate::envoys::guest_seat(engine, persona)? {
        Some(g) => Ok(engine
            .store
            .lock()
            .balance(&g.home, &account(&g.home_id))?
            .max(0)),
        None => spendable(engine, persona),
    }
}

/// A deferred `pay`: the `tool.result` outcome and value.
pub(crate) fn pay(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    if economy(engine)?.is_none() || !engine.society.wealth {
        return no_coins(PAY);
    }
    let done = "nothing was paid";
    let (target, target_name) =
        match counterpart_in(engine, site, PAY, &str_arg(args, "to"), done, true)? {
            Ok(t) => t,
            Err(m) => return failed(m),
        };
    let amount = match amount_of(engine, site, PAY, args, done)? {
        Ok(n) => n,
        Err(m) => return failed(m),
    };
    let memo = args
        .get("memo")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let chars = memo.chars().count();
    if chars > MEMO_MAX {
        return failed(format!(
            "The memo is {chars} characters and at most {MEMO_MAX} fit; {done}. Shorten it and \
             pay again."
        ));
    }
    // v3 Task 8 (R9, R22): between a guest and a resident, two halves,
    // one per log, one `transfer_id`, in one transaction.
    let payer_guest = crate::envoys::guest_seat(engine, site.persona)?;
    let payee_guest = crate::envoys::guest_seat(engine, &target)?;
    if let Some(away) = payer_guest.as_ref().or(payee_guest.as_ref()) {
        let transfer_id = engine.ids().next_id(prefix::TRANSFER);
        let here = &engine.room_id;
        let (host_side, home_side, home_from, home_to) = if payer_guest.is_some() {
            (
                PaySide::Credit,
                PaySide::Debit,
                away.home_id.clone(),
                crate::society::qualified(here, &target),
            )
        } else {
            (
                PaySide::Debit,
                PaySide::Credit,
                crate::society::qualified(here, site.persona),
                away.home_id.clone(),
            )
        };
        let host_half = engine
            .event_now(
                site.actor.clone(),
                EventKind::WealthPaid(WealthPaid {
                    transfer_id: transfer_id.clone(),
                    from: account(site.persona),
                    to: account(&target),
                    amount,
                    memo: memo.clone(),
                    side: host_side,
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone());
        let home_half = crate::envoys::home_event(
            engine,
            &away.home,
            Actor::system(crate::envoys::ACTOR),
            EventKind::WealthPaid(WealthPaid {
                transfer_id,
                from: account(&home_from),
                to: account(&home_to),
                amount,
                memo,
                side: home_side,
            }),
        )?
        .caused_by(site.called.clone());
        engine.store.lock().append_all(vec![host_half, home_half])?;
        let left = purse(engine, site.persona)?;
        return Ok((
            ToolOutcome::Ok,
            message(format!(
                "Paid {} ({target}) {amount} coins. You have {left} coins.",
                one_line(&cap(&target_name))
            )),
        ));
    }
    let paid = engine.append(
        engine
            .event_now(
                site.actor.clone(),
                EventKind::WealthPaid(WealthPaid {
                    transfer_id: engine.ids().next_id(prefix::TRANSFER),
                    from: account(site.persona),
                    to: account(&target),
                    amount,
                    memo,
                    side: PaySide::Both,
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone()),
    )?;
    repay_covered(engine, site.persona, &target, &paid.id)?;
    let left = try_balance(engine, site.persona)?;
    Ok((
        ToolOutcome::Ok,
        message(format!(
            "Paid {} ({target}) {amount} coins. You have {left} coins.",
            one_line(&cap(&target_name))
        )),
    ))
}

/// `loan.repaid` for each open loan from `payer` to `payee` that the
/// payments now cover. The payer→payee payments are allocated to the
/// pair's loans oldest first (a payment counts for a loan only if it was
/// made after the loan, and what an earlier loan took is not available to a
/// later one), so one payment repays one loan's worth, not every open loan.
fn repay_covered(
    engine: &mut Engine,
    payer: &PersonaId,
    payee: &PersonaId,
    cause: &EventId,
) -> Result<(), EngineError> {
    let pair: Vec<Loan> = loans(engine)?
        .into_iter()
        .filter(|l| l.made.lender == *payee && l.made.borrower == *payer)
        .collect();
    if pair.iter().all(|l| l.repaid) {
        return Ok(());
    }
    // (seq, coins not yet allocated), in log order.
    let mut pool: Vec<(u64, u64)> = engine
        .store
        .lock()
        .society_events(&["wealth.paid"], Some(&engine.room_id))?
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::WealthPaid(p)
                if p.side != PaySide::Credit
                    && p.from == account(payer)
                    && p.to == account(payee) =>
            {
                Some((e.seq, u64::from(p.amount)))
            }
            _ => None,
        })
        .collect();
    for l in pair {
        let mut need = u64::from(l.owed()); // v3.2 Task 5: with interest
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
                principal: Some(l.made.amount), // v3.2 Task 5
                interest: Some(l.owed() - l.made.amount),
                transfer_id: None, // v4 Task 1
                side: None,
            });
            engine.append(system(engine, body).caused_by(cause.clone()))?;
        }
    }
    Ok(())
}

/// A deferred `lend`.
pub(crate) fn lend(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    if economy(engine)?.is_none() || !engine.society.wealth {
        return no_coins(LEND);
    }
    let done = "nothing was lent";
    let (target, target_name) = match counterpart(engine, site, LEND, &str_arg(args, "to"), done)? {
        Ok(t) => t,
        Err(m) => return failed(m),
    };
    let amount = match amount_of(engine, site, LEND, args, done)? {
        Ok(n) => n,
        Err(m) => return failed(m),
    };
    let today = engine.day;
    let shape = format!("{LEND} {}", example(LEND));
    let due = int_arg(args, "due_day").and_then(|d| u32::try_from(d).ok());
    let Some(due_day) = due.filter(|d| *d > today && *d <= today + LOAN_DAYS_MAX) else {
        return failed(format!(
            "`due_day` must be a day after today (day {today}) and at most {LOAN_DAYS_MAX} days \
             on; {done}. Call it like {shape}."
        ));
    };
    let terms = args
        .get("terms")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let chars = terms.chars().count();
    if chars > LOAN_TERMS_MAX {
        return failed(format!(
            "The terms are {chars} characters and at most {LOAN_TERMS_MAX} fit; {done}."
        ));
    }
    // v3.2 Task 5: optional interest, a whole percent 0..=100.
    let interest = match args.get("interest") {
        None | Some(Value::Null) => 0,
        Some(v) => match v.as_u64().filter(|n| *n <= LOAN_INTEREST_MAX) {
            Some(n) => u32::try_from(n).unwrap_or(0),
            None => {
                return failed(format!(
                    "`interest` must be a whole percent from 0 to {LOAN_INTEREST_MAX}; {done}. \
                     Call it like {shape}."
                ));
            }
        },
    };
    let loan_id = engine.ids().next_id(prefix::LOAN);
    engine.append(
        engine
            .event_now(
                site.actor.clone(),
                EventKind::LoanMade(LoanMade {
                    loan_id: loan_id.clone(),
                    lender: site.persona.clone(),
                    borrower: target.clone(),
                    amount,
                    due_day,
                    terms,
                    interest,          // v3.2 Task 5
                    transfer_id: None, // v4 Task 1
                    side: None,
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone()),
    )?;
    let left = try_balance(engine, site.persona)?;
    Ok((
        ToolOutcome::Ok,
        message(format!(
            "Lent {} ({target}) {amount} coins as {loan_id}, due day {due_day}; {} owed. \
             Nothing enforces it. You have {left} coins.",
            one_line(&cap(&target_name)),
            loan_owed(amount, interest)
        )),
    ))
}

/// A deferred `pact`.
pub(crate) fn pact(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    if economy(engine)?.is_none() || !engine.society.wealth {
        return no_coins(PACT);
    }
    let done = "no pact was proposed";
    let (target, target_name) =
        match counterpart_in(engine, site, PACT, &str_arg(args, "with"), done, true)? {
            Ok(t) => t,
            Err(m) => return failed(m),
        };
    let terms = str_arg(args, "terms");
    let chars = terms.chars().count();
    if !(1..=PACT_TERMS_MAX).contains(&chars) {
        return failed(format!(
            "The terms must be 1 to {PACT_TERMS_MAX} characters (yours are {chars}); {done}. \
             Call it like {PACT} {}.",
            example(PACT)
        ));
    }
    let proposed_today = engine
        .store
        .lock()
        .events_on_day(&engine.room_id, &["pact.proposed"], engine.day)?
        .iter()
        .filter(|e| matches!(&e.body, EventKind::PactProposed(p) if p.by == *site.persona))
        .count();
    if u32::try_from(proposed_today).unwrap_or(u32::MAX) >= PACTS_PER_DAY {
        return Ok((
            ToolOutcome::Clamped,
            message(format!(
                "You can propose {PACTS_PER_DAY} pacts a day and have proposed them, so this \
                 one was not proposed. You can propose again tomorrow."
            )),
        ));
    }
    let pact_id = engine.ids().next_id(prefix::PACT);
    engine.append(
        engine
            .event_now(
                site.actor.clone(),
                EventKind::PactProposed(PactProposed {
                    pact_id: pact_id.clone(),
                    by: site.persona.clone(),
                    with: target.clone(),
                    terms,
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone()),
    )?;
    Ok((
        ToolOutcome::Ok,
        message(format!(
            "Proposed {pact_id} to {} ({target}). It binds only by agreement; they see it and \
             can accept it with accept_pact.",
            one_line(&cap(&target_name))
        )),
    ))
}

/// A deferred `accept_pact`.
pub(crate) fn accept_pact(
    engine: &mut Engine,
    site: &CallSite<'_>,
    args: &Value,
) -> Result<(ToolOutcome, Value), EngineError> {
    if economy(engine)?.is_none() || !engine.society.wealth {
        return no_coins(ACCEPT_PACT);
    }
    let id = str_arg(args, "id");
    let all = pacts(engine)?;
    let open: Vec<&PactRow> = all
        .iter()
        .filter(|p| !p.accepted && p.proposed.with == *site.persona)
        .collect();
    let Some(row) = open.iter().find(|p| p.proposed.pact_id == id) else {
        let listed: Vec<String> = open.iter().map(|p| p.proposed.pact_id.clone()).collect();
        return failed(format!(
            "No pact {} is waiting for you to accept, so nothing was accepted. {} Call it like \
             {ACCEPT_PACT} {}.",
            one_line(&cap(&id)),
            if listed.is_empty() {
                "No pact is waiting for you.".to_owned()
            } else {
                format!("Waiting for you: {}.", listed.join(", "))
            },
            example(ACCEPT_PACT)
        ));
    };
    let by = row.proposed.by.clone();
    engine.append(
        engine
            .event_now(
                site.actor.clone(),
                EventKind::PactAccepted(PactAccepted {
                    pact_id: id.clone(),
                    by: site.persona.clone(),
                }),
            )
            .turn(site.turn_id.clone())
            .caused_by(site.called.clone()),
    )?;
    Ok((
        ToolOutcome::Ok,
        message(format!(
            "You accepted {id} with {by}. It binds only by agreement."
        )),
    ))
}

// ------------------------------------------------------------- prompts

/// A name for a coins line: one line, cut short.
fn short_name(name: &str) -> String {
    let one = one_line(name);
    let mut out: String = one.chars().take(NAME_CAP).collect();
    if one.chars().count() > NAME_CAP {
        out.push('…');
    }
    out
}

/// The wealth block of `persona`'s turn prompt, `None` when wealth is off.
pub fn prompt_block(
    engine: &Engine,
    persona: &PersonaId,
    requested: i64, // v3.1 Task 3: this turn's `turn.requested`
) -> Result<Option<String>, EngineError> {
    let trail = Trail {
        purse_room: engine.room_id.clone(),
        purse: persona.clone(),
        requested,
        seats: vec![(engine.room_id.clone(), persona.clone())],
    };
    let Some(mut out) = block(engine, persona, None, &trail)? else {
        return Ok(None);
    };
    for line in resident_lines(engine, persona, requested)? {
        out.push('\n');
        out.push_str(&line);
    }
    Ok(Some(out))
}

// v3.2 Tasks 1-4
/// A resident's lines under its coins: the end of the daily income while
/// it is announced, the jobs board, room claims settled lately, and what
/// the world desk did since its last turn.
fn resident_lines(
    engine: &Engine,
    persona: &PersonaId,
    requested: i64,
) -> Result<Vec<String>, EngineError> {
    let mut lines = vec![];
    if let Some(e) = economy(engine)?
        && let Some(n) = e.income_ends
        && e.income > 0
        && engine.day < n
    {
        lines.push(stipend_line(e.income, n));
    }
    lines.extend(crate::jobs::board_line(engine)?);
    lines.extend(crate::claims::prompt_lines(engine)?);
    let names = engine.store.lock().persona_names(&engine.room_id)?;
    let name_of = |p: &PersonaId| short_name(names.get(p).map_or(p.as_str(), String::as_str));
    lines.extend(crate::world::prompt_lines(
        engine, persona, requested, &name_of,
    )?);
    Ok(lines)
}

// v3.2 Task 1
/// The notice of the income's end.
pub fn stipend_line(income: u32, ends: u32) -> String {
    format!(
        "The daily {income} coins stop at the start of day {ends}. After that, coins come from \
         work claims, room jobs, and citations."
    )
}

// v3 Task 8 (R20)
/// A guest's wealth block: its own balance (at home) and the host
/// residents' balances, with the host's treasury and its pacts here.
pub fn guest_block(
    engine: &Engine,
    seat: &crate::envoys::Seat,
    requested: i64, // v3.1 Task 3
) -> Result<Option<String>, EngineError> {
    let own = engine
        .store
        .lock()
        .balance(&seat.home, &account(&seat.home_id))?;
    // v3.1 Task 3: its own purse (at home), since its last turn anywhere.
    let trail = Trail {
        purse_room: seat.home.clone(),
        purse: seat.home_id.clone(),
        requested,
        seats: vec![
            (engine.room_id.clone(), seat.id.clone()),
            (seat.home.clone(), seat.home_id.clone()),
        ],
    };
    block(engine, &seat.id, Some(own), &trail)
}

fn block(
    engine: &Engine,
    persona: &PersonaId,
    own: Option<i64>, // v3 Task 8: a guest's balance at home
    trail: &Trail,    // v3.1 Task 3
) -> Result<Option<String>, EngineError> {
    if !engine.society.wealth || economy(engine)?.is_none() {
        return Ok(None);
    }
    let room = &engine.room_id;
    let living = engine.store.lock().living_personas(room)?;
    // v3.1 review fix (item 3): everyone the purse's room and this room
    // ever held, so a retired or departed persona is named too; the
    // living's current names win.
    let mut names: BTreeMap<PersonaId, String> = BTreeMap::new();
    for r in [&trail.purse_room, room] {
        for (id, name) in engine.store.lock().persona_names(r)? {
            names.insert(id, short_name(&name));
        }
    }
    for p in &living {
        names.insert(p.persona_id.clone(), short_name(&p.name));
    }
    let name_of = |p: &PersonaId| {
        names
            .get(p)
            .cloned()
            .unwrap_or_else(|| short_name(p.as_str()))
    };
    let balances = engine.store.lock().balances(room)?;
    let coins = |p: &PersonaId| {
        balances
            .get(&room_store::account_key(&account(p)))
            .copied()
            .unwrap_or(0)
    };
    let treasury = balances.get("treasury").copied().unwrap_or(0);
    let list: Vec<String> = living
        .iter()
        .map(|p| format!("{} {}", name_of(&p.persona_id), coins(&p.persona_id)))
        .collect();
    let mut lines = vec![format!(
        "Coins (everyone sees everyone's): you have {}. {}. Treasury: {treasury}.",
        own.unwrap_or_else(|| coins(persona)),
        list.join(", ")
    )];
    lines.extend(trail_lines(engine, trail, &name_of)?); // v3.1 Task 3
    let all_loans = loans(engine)?;
    let mut mine: Vec<String> = vec![];
    for l in all_loans.iter().filter(|l| !l.repaid) {
        if l.made.borrower == *persona {
            mine.push(format!(
                "you owe {} {} by day {}.",
                name_of(&l.made.lender),
                owed_text(l), // v3.2 Task 5
                l.made.due_day
            ));
        } else if l.made.lender == *persona {
            mine.push(format!(
                "{} owes you {} by day {}.",
                name_of(&l.made.borrower),
                owed_text(l), // v3.2 Task 5
                l.made.due_day
            ));
        }
    }
    if !mine.is_empty() {
        lines.push(format!("Your loans: {}", mine.join(" ")));
    }
    let mut kept: Vec<String> = vec![];
    for p in pacts(engine)? {
        let other = if p.proposed.by == *persona {
            &p.proposed.with
        } else if p.proposed.with == *persona {
            &p.proposed.by
        } else {
            continue;
        };
        kept.push(format!(
            "with {} ({}, {}): {}",
            name_of(other),
            p.proposed.pact_id,
            if p.accepted { "accepted" } else { "proposed" },
            one_line(&cap(&p.proposed.terms))
        ));
    }
    if !kept.is_empty() {
        lines.push(format!("Your pacts: {}", kept.join("; ")));
    }
    let due: Vec<String> = all_loans
        .iter()
        .filter(|l| !l.repaid && l.due_recorded_on.contains(&engine.day))
        .map(|l| {
            format!(
                "{} owes {} {} coins.",
                name_of(&l.made.borrower),
                name_of(&l.made.lender),
                l.owed() // v3.2 Task 5
            )
        })
        .collect();
    if !due.is_empty() {
        lines.push(format!("Due today: {}", due.join(" ")));
    }
    Ok(Some(lines.join("\n")))
}

/// The line "How the room works" gains while wealth is on, with the rule's
/// numbers; `None` when it is off.
pub fn how_line(engine: &Engine) -> Result<Option<String>, EngineError> {
    if !engine.society.wealth {
        return Ok(None);
    }
    let Some(e) = economy(engine)? else {
        return Ok(None);
    };
    // v3.2 Task 1: the income as it is today.
    let income = match e.income_on(engine.day) {
        0 => "nobody gets a daily income".to_owned(),
        n => format!("everyone gets {n} at the start of each day"),
    };
    Ok(Some(format!(
        "Coins: {income}; when someone else cites your note on the commons you get {} (at most \
         {} a note a day). claim_work asks to be paid for work: by the room (a vote, paid from \
         the treasury) or by the world outside. Jobs the room posts and awards (post_job, \
         award_job) are paid from the treasury. pay, lend and pact move or promise coins; \
         nothing enforces a loan or a pact. propose_act puts a tax, a fine, a payment from the \
         treasury, a job or an invitation to one newcomer to a vote, and a passed one is \
         carried out (an invited newcomer comes at the next day start if the room is below its \
         population_max, with {} coins paid by the treasury). Prices: a beat beyond your free \
         ones {}, each note after the first in a beat {}, web_search {}, a letter to Mustafa \
         {}, a child {} paid by both parents. Whoever ends three days in a row with 0 coins \
         or less leaves the room with nothing, unless that would leave fewer than three.",
        e.cite,
        e.cite_cap,
        e.start, // v3.1 Task 2
        e.beat,
        e.note,
        e.web_search,
        e.email,
        e.birth
    )))
}

// ------------------------------------------------------------ v3 Task 5

// v3 Task 5
/// Consecutive days a resident must end at 0 coins or less to leave.
pub const BROKE_DAYS: u32 = 3;
// v3 Task 5
/// A broke retirement happens only while more than this many live.
pub const BROKE_FLOOR: usize = 3;
// v3 Task 5
/// At most this many broke retirements a day.
pub const BROKE_RETIREMENTS_PER_DAY: usize = 1;
// v3 Task 5
/// `persona.retired.reason` of a broke retirement.
pub const BROKE_REASON: &str = "broke: left the room with nothing";

// v3 Task 5
/// Consecutive days, ending `today`, on which `persona` ended with a
/// balance of 0 or less, from the store alone (the report reads it too).
/// `today` is read as of now unless its `day.ended` exists; an earlier day
/// as of its `day.ended`. A day before the persona's first ledger row, or
/// one that never ended, ends the streak.
pub fn streak_in(
    store: &room_store::Store,
    room: &room_core::id::RoomId,
    persona: &PersonaId,
    today: u32,
) -> Result<u32, room_store::StoreError> {
    let key = room_store::account_key(&account(persona));
    let mut n = 0;
    let mut day = today;
    while day >= 1 {
        let seq = match store.day_ended_seq(room, day)? {
            Some(seq) => seq,
            None if day == today => i64::MAX,
            None => break,
        };
        match store.balances_before(room, seq)?.get(&key) {
            Some(b) if *b <= 0 => n += 1,
            _ => break,
        }
        day -= 1;
    }
    Ok(n)
}

// v3 Task 5
/// [`streak_in`] for the engine's room.
pub fn broke_streak(engine: &Engine, persona: &PersonaId, today: u32) -> Result<u32, EngineError> {
    Ok(streak_in(
        &engine.store.lock(),
        &engine.room_id,
        persona,
        today,
    )?)
}

// v3 Task 5
/// Retires the resident who has been broke longest, if any has been broke
/// [`BROKE_DAYS`] days: at most [`BROKE_RETIREMENTS_PER_DAY`] a day (read
/// from the log, so a resumed tick keeps it) and only while more than
/// [`BROKE_FLOOR`] live. Longest streak first, then the lower balance, then
/// seat order. Returns who left.
pub fn broke_retirement(engine: &mut Engine) -> Result<Option<PersonaId>, EngineError> {
    if !engine.society.wealth || economy(engine)?.is_none() {
        return Ok(None);
    }
    let (room, day) = (engine.room_id.clone(), engine.day);
    let already = engine
        .store
        .lock()
        .events_on_day(&room, &["persona.retired"], day)?
        .iter()
        .filter(|e| matches!(&e.body, EventKind::PersonaRetired(r) if r.reason == BROKE_REASON))
        .count();
    if already >= BROKE_RETIREMENTS_PER_DAY {
        return Ok(None);
    }
    let living = engine.store.lock().living_personas(&room)?;
    if living.len() <= BROKE_FLOOR {
        return Ok(None);
    }
    let mut broke: Vec<(u32, i64, usize, PersonaId)> = vec![];
    for (seat, p) in living.iter().enumerate() {
        let streak = broke_streak(engine, &p.persona_id, day)?;
        if streak >= BROKE_DAYS {
            broke.push((
                streak,
                try_balance(engine, &p.persona_id)?,
                seat,
                p.persona_id.clone(),
            ));
        }
    }
    broke.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let Some((_, _, _, who)) = broke.into_iter().next() else {
        return Ok(None);
    };
    engine.append(system(
        engine,
        EventKind::PersonaRetired(room_core::kinds::PersonaRetired {
            persona_id: who.clone(),
            reason: BROKE_REASON.into(),
            day,
        }),
    ))?;
    Ok(Some(who))
}

// v3 Task 5
/// A retired persona's coins: equally (floor) to its living children in
/// this room, the remainder (or all) to the treasury, one
/// `wealth.inherited` caused by the retirement. Nothing when it holds no
/// coins, so a second call (a resumed tick) records nothing. Children are
/// `Child` births naming it as a parent; a clone is not one.
pub fn on_retired(
    engine: &mut Engine,
    persona: &PersonaId,
    cause: &EventId,
) -> Result<(), EngineError> {
    if !engine.society.wealth || economy(engine)?.is_none() {
        return Ok(());
    }
    let held = try_balance(engine, persona)?;
    if held <= 0 {
        return Ok(());
    }
    let amount = u32::try_from(held)
        .map_err(|_| EngineError::Rules(format!("{persona} holds an impossible {held} coins")))?;
    let room = engine.room_id.clone();
    let mut kids: Vec<PersonaId> = vec![];
    let living = engine.store.lock().living_personas(&room)?;
    for p in living {
        let row = engine.store.lock().persona_row(&room, &p.persona_id)?;
        if row.is_some_and(|r| {
            r.birth_kind == room_core::kinds::BirthKind::Child && r.parents.contains(persona)
        }) {
            kids.push(p.persona_id);
        }
    }
    let share = u32::try_from(kids.len())
        .ok()
        .filter(|n| *n > 0)
        .map_or(0, |n| amount / n);
    let children: BTreeMap<PersonaId, u32> = if share > 0 {
        kids.into_iter().map(|k| (k, share)).collect()
    } else {
        BTreeMap::new()
    };
    let given = share * u32::try_from(children.len()).unwrap_or(0);
    engine.append(
        system(
            engine,
            EventKind::WealthInherited(room_core::kinds::WealthInherited {
                from: persona.clone(),
                amount,
                children,
                treasury: amount - given,
            }),
        )
        .caused_by(cause.clone()),
    )?;
    Ok(())
}

// v3 Task 5
/// [`on_retired`] for every retired persona still holding coins: finishes
/// an inheritance a crash cut off, and runs after each retirement.
pub fn settle_inheritance(engine: &mut Engine) -> Result<(), EngineError> {
    if !engine.society.wealth {
        return Ok(());
    }
    let retired = engine.store.lock().retired_personas(&engine.room_id)?;
    for r in retired {
        on_retired(engine, &r.persona_id, &r.event_id)?;
    }
    Ok(())
}

// ------------------------------------------------------------ v3.1 Task 3

// v3.1 Task 3
/// Whose coins a turn's trail follows, and from when.
pub struct Trail {
    /// The room whose ledger holds the purse (a guest's home).
    pub purse_room: RoomId,
    /// The purse's persona id in that room.
    pub purse: PersonaId,
    /// The `seq` of this turn's `turn.requested`.
    pub requested: i64,
    /// `(room, persona)` whose earlier `turn.requested` ends the window's
    /// start: the persona's previous turn (a guest's here or at home).
    pub seats: Vec<(RoomId, PersonaId)>,
}

// v3.1 Task 3
/// The most causes a trail line names; the rest are counted.
pub const TRAIL_GROUPS: usize = 6;

/// One cause of a trail line: its signed total and how many moves.
struct Group {
    label: String,
    sum: i64,
    count: u32,
    /// Spends behind a treasury `fees` group, by what they bought.
    bought: BTreeMap<SpendOn, u32>,
}

fn spend_label(on: SpendOn, n: u32) -> String {
    let (one, many) = match on {
        SpendOn::Beat => ("extra beat", "extra beats"),
        SpendOn::Note => ("extra note", "extra notes"),
        SpendOn::WebSearch => ("web_search", "web_searches"),
        SpendOn::Email => ("letter to Mustafa", "letters to Mustafa"),
        SpendOn::Birth => ("child", "children"),
        SpendOn::Founding => ("founding", "foundings"),
    };
    if n == 1 {
        one.to_owned()
    } else {
        many.to_owned()
    }
}

/// ` (vote X)` when `cause` is a passed act's `act.passed`.
fn vote_of(engine: &Engine, cause: Option<&room_core::id::EventId>) -> Result<String, EngineError> {
    let Some(id) = cause else {
        return Ok(String::new());
    };
    Ok(match engine.store.lock().event_by_id(id)? {
        Some(e) => match e.body {
            EventKind::ActPassed(p) => format!(" (vote {})", p.vote_id),
            _ => String::new(),
        },
        None => String::new(),
    })
}

/// What moved a persona's coins, as a group label.
fn persona_cause(
    engine: &Engine,
    e: &room_core::event::Event,
    delta: i64,
    name_of: &dyn Fn(&PersonaId) -> String,
) -> Result<(String, Option<SpendOn>), EngineError> {
    Ok(match &e.body {
        EventKind::WealthMinted(m) => match m.why {
            MintWhy::Seed => ("start coins".to_owned(), None),
            MintWhy::Income => ("income".to_owned(), None),
            MintWhy::Citation => {
                let note = m
                    .note_id
                    .as_deref()
                    .map_or(String::new(), |n| format!(" of {}", one_line(&cap(n))));
                let by = m
                    .cited_by
                    .as_ref()
                    .map_or(String::new(), |p| format!(" by {}", name_of(p)));
                (format!("citation{note}{by}"), None)
            }
        },
        EventKind::WealthSpent(s) => (spend_label(s.on, 1), Some(s.on)),
        EventKind::WealthPaid(p) => {
            let other = if delta > 0 { &p.from } else { &p.to };
            let (dir, who) = match other {
                Account::Treasury => (
                    if delta > 0 { "from" } else { "to" },
                    format!("the treasury{}", vote_of(engine, e.caused_by.as_ref())?),
                ),
                Account::Persona(o) => (if delta > 0 { "from" } else { "to" }, name_of(o)),
                // v4 Task 1
                Account::Room(r) => (if delta > 0 { "from" } else { "to" }, r.to_string()),
            };
            (format!("{dir} {who}"), None)
        }
        EventKind::WealthTaxed(_) => (if delta > 0 { "tax share" } else { "tax" }.to_owned(), None),
        EventKind::WealthFined(f) => (format!("fine (vote {})", f.vote_id), None),
        EventKind::WealthInherited(i) => (format!("inheritance from {}", name_of(&i.from)), None),
        EventKind::LoanMade(l) => (
            if delta > 0 {
                format!("loan from {}", name_of(&l.lender))
            } else {
                format!("loan to {}", name_of(&l.borrower))
            },
            None,
        ),
        EventKind::LoanRepaid(_) => ("loan repaid".to_owned(), None),
        EventKind::PersonaDeparted(_) | EventKind::PersonaArrived(_) => {
            ("moving rooms".to_owned(), None)
        }
        // v3.2 Task 2
        EventKind::ClaimSettled(c) => (
            match c.to {
                room_core::kinds::ClaimTo::Room => format!("claim {} (room vote)", c.claim_id),
                room_core::kinds::ClaimTo::World => {
                    format!("claim {} paid by the world", c.claim_id)
                }
            },
            None,
        ),
        other => (other.name().to_owned(), None),
    })
}

/// What moved the treasury, as a group label (`fees` for every spend).
fn treasury_cause(
    engine: &Engine,
    e: &room_core::event::Event,
    delta: i64,
    name_of: &dyn Fn(&PersonaId) -> String,
) -> Result<(String, Option<SpendOn>), EngineError> {
    Ok(match &e.body {
        EventKind::WealthSpent(s) => ("fees".to_owned(), Some(s.on)),
        EventKind::WealthPaid(p) => {
            let other = if delta > 0 { &p.from } else { &p.to };
            let who = match other {
                Account::Treasury => "the treasury".to_owned(),
                Account::Persona(o) => name_of(o),
                Account::Room(r) => r.to_string(), // v4 Task 1
            };
            let dir = if delta > 0 { "from" } else { "paid to" };
            (
                format!("{dir} {who}{}", vote_of(engine, e.caused_by.as_ref())?),
                None,
            )
        }
        EventKind::WealthTaxed(_) => ("tax".to_owned(), None),
        EventKind::WealthFined(f) => (format!("fine of {}", name_of(&f.persona)), None),
        EventKind::WealthInherited(i) => (format!("inheritance from {}", name_of(&i.from)), None),
        // v3.2 Tasks 2 and 4
        EventKind::ClaimSettled(c) => (
            format!("paid to {} for claim {}", name_of(&c.claimant), c.claim_id),
            None,
        ),
        EventKind::WorldProfit(_) => ("from the world".to_owned(), None),
        EventKind::WorldLoss(_) => ("lost to the world".to_owned(), None),
        _ => return persona_cause(engine, e, delta, name_of),
    })
}

/// `"<head> since your last turn: +2 income, … 8 → 10."` over `moves`.
fn trail_line(head: &str, since: &str, moves: Vec<Group>, before: i64, after: i64) -> String {
    if moves.is_empty() {
        return format!("{head} {since}: no change ({after}).");
    }
    let total = moves.len();
    let mut parts: Vec<String> = moves
        .iter()
        .take(TRAIL_GROUPS)
        .map(|g| {
            if g.bought.is_empty() {
                let times = if g.count > 1 {
                    format!(" ({} times)", g.count)
                } else {
                    String::new()
                };
                format!("{:+} {}{times}", g.sum, g.label)
            } else {
                let what: Vec<String> = g
                    .bought
                    .iter()
                    .map(|(on, n)| format!("{n} {}", spend_label(*on, *n)))
                    .collect();
                if g.label == "fees" {
                    format!("{:+} fees ({})", g.sum, what.join(", "))
                } else {
                    let n: u32 = g.bought.values().sum();
                    format!(
                        "{:+} {}",
                        g.sum,
                        spend_label(*g.bought.keys().next().unwrap_or(&SpendOn::Beat), n)
                    )
                }
            }
        })
        .collect();
    if total > TRAIL_GROUPS {
        parts.push(format!("and {} more", total - TRAIL_GROUPS));
    }
    format!("{head} {since}: {}. {before} → {after}.", parts.join(", "))
}

type Cause<'a> = &'a dyn Fn(
    &Engine,
    &room_core::event::Event,
    i64,
    &dyn Fn(&PersonaId) -> String,
) -> Result<(String, Option<SpendOn>), EngineError>;

/// `account`'s moves in `room` after `after`, grouped by cause in order of
/// first appearance.
fn groups(
    engine: &Engine,
    room: &RoomId,
    acct: &Account,
    after: i64,
    cause: Cause<'_>,
    name_of: &dyn Fn(&PersonaId) -> String,
) -> Result<Vec<Group>, EngineError> {
    let moves = engine.store.lock().account_moves(room, acct, after)?;
    let mut out: Vec<Group> = vec![];
    // A row of 0 coins (a tax that took nothing) moved nothing.
    for (delta, e) in moves.into_iter().filter(|(d, _)| *d != 0) {
        let (label, on) = cause(engine, &e, delta, name_of)?;
        let i = match out.iter().position(|g| g.label == label) {
            Some(i) => i,
            None => {
                out.push(Group {
                    label,
                    sum: 0,
                    count: 0,
                    bought: BTreeMap::new(),
                });
                out.len() - 1
            }
        };
        out[i].sum += delta;
        out[i].count += 1;
        if let Some(on) = on {
            *out[i].bought.entry(on).or_default() += 1;
        }
    }
    Ok(out)
}

// v3.1 Task 3
/// The two trail lines: the turn's own purse, then the treasury of the
/// room it is in, since its previous turn (or since it arrived).
fn trail_lines(
    engine: &Engine,
    trail: &Trail,
    name_of: &dyn Fn(&PersonaId) -> String,
) -> Result<Vec<String>, EngineError> {
    let seats: Vec<(&RoomId, &PersonaId)> = trail.seats.iter().map(|(r, p)| (r, p)).collect();
    let prev = engine
        .store
        .lock()
        .prev_turn_requested(&seats, trail.requested)?;
    let (after, since) = match prev {
        Some(seq) => (seq, "since your last turn"),
        None => (0, "since you arrived"),
    };
    // v3.1 review fix (item 1): with no earlier turn the treasury window
    // starts at the persona's own birth or arrival in this room, not at
    // the room's first coin (the purse holds no rows before it anyway).
    let t_after = match prev {
        Some(seq) => seq,
        None => {
            let me = trail.seats.first().map(|(_, p)| p.clone());
            match me {
                Some(p) => engine
                    .store
                    .lock()
                    .persona_row_seq(&engine.room_id, &p)?
                    .unwrap_or(trail.requested),
                None => trail.requested,
            }
        }
    };
    let purse = account(&trail.purse);
    let mine = groups(
        engine,
        &trail.purse_room,
        &purse,
        after,
        &persona_cause,
        name_of,
    )?;
    let (before, now) = {
        let s = engine.store.lock();
        (
            s.balance_upto(&trail.purse_room, &purse, after)?,
            s.balance(&trail.purse_room, &purse)?,
        )
    };
    let room = &engine.room_id;
    let treasury = groups(
        engine,
        room,
        &Account::Treasury,
        t_after,
        &treasury_cause,
        name_of,
    )?;
    let (t_before, t_now) = {
        let s = engine.store.lock();
        (
            s.balance_upto(room, &Account::Treasury, t_after)?,
            s.balance(room, &Account::Treasury)?,
        )
    };
    Ok(vec![
        trail_line("Your coins", since, mine, before, now),
        trail_line("Treasury", since, treasury, t_before, t_now),
    ])
}
