//! v3.2 Task 3 (Mustafa 2026-11-09): the room's jobs board.
//!
//! Three acts for `propose_act`, voted like every act ([`crate::acts`]):
//! - `post_job {title, price}`: at the pass, `job.posted {job_id, …}`; the
//!   job is open and listed in every resident's prompt.
//! - `award_job {job, to}`: at the pass, `job.awarded` and `wealth.paid`
//!   (treasury → `to`, the job's price), one transaction. Checked again at
//!   the close: an unknown or closed job, a `to` who is not a resident, or a
//!   treasury holding less than the price is `act.rejected` with the reason.
//! - `cancel_job {job}`: `job.cancelled`; the job closes unpaid.
//!
//! No new money: an award moves treasury coins. The board is folded from
//! the log (no table), so a replay and a resume agree.

use room_core::event::{Actor, Event};
use room_core::id::{EventId, PersonaId, VoteId, prefix};
use room_core::kinds::{
    Account, EventKind, JobAwarded, JobCancelled, JobPosted, PaySide, WealthPaid,
};

use crate::engine::{Engine, EngineError};
use crate::prompt::{cap, one_line};

/// The most characters of a job's title.
pub const TITLE_MAX: usize = 300;
/// The most a job may pay.
pub const PRICE_MAX: u32 = 1000;

/// One job as the log has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub job_id: String,
    pub title: String,
    pub price: u32,
    pub posted_day: u32,
    /// `None` while open; `Some(to)` when awarded; `Some(None)` cancelled.
    pub closed: Option<Option<PersonaId>>,
}

/// Every job of this room, in posting order.
pub fn jobs(engine: &Engine) -> Result<Vec<Job>, EngineError> {
    let events = engine.store.lock().society_events(
        &["job.posted", "job.awarded", "job.cancelled"],
        Some(&engine.room_id),
    )?;
    Ok(fold(&events))
}

fn fold(events: &[Event]) -> Vec<Job> {
    let mut out: Vec<Job> = vec![];
    for e in events {
        match &e.body {
            EventKind::JobPosted(p) => out.push(Job {
                job_id: p.job_id.clone(),
                title: p.title.clone(),
                price: p.price,
                posted_day: e.day.unwrap_or(0),
                closed: None,
            }),
            EventKind::JobAwarded(a) => {
                if let Some(j) = out.iter_mut().find(|j| j.job_id == a.job_id) {
                    j.closed = Some(Some(a.to.clone()));
                }
            }
            EventKind::JobCancelled(c) => {
                if let Some(j) = out.iter_mut().find(|j| j.job_id == c.job_id) {
                    j.closed = Some(None);
                }
            }
            _ => {}
        }
    }
    out
}

/// The open job `id`, or the refusal.
fn open_job(engine: &Engine, id: &str) -> Result<Result<Job, String>, EngineError> {
    let all = jobs(engine)?;
    Ok(match all.iter().find(|j| j.job_id == id.trim()) {
        Some(j) if j.closed.is_none() => Ok(j.clone()),
        Some(j) => Err(format!("job {} is already closed", j.job_id)),
        None => {
            let open: Vec<&str> = all
                .iter()
                .filter(|j| j.closed.is_none())
                .map(|j| j.job_id.as_str())
                .collect();
            Err(format!(
                "there is no job {} on the board{}",
                one_line(&cap(id)),
                if open.is_empty() {
                    "; no job is open".to_owned()
                } else {
                    format!("; open jobs: {}", open.join(", "))
                }
            ))
        }
    })
}

/// `post_job`'s terms hold: a title of 1..=[`TITLE_MAX`] characters and a
/// price of 1..=[`PRICE_MAX`].
pub(crate) fn check_post(title: &str, price: u32) -> Result<(), String> {
    let chars = title.trim().chars().count();
    if !(1..=TITLE_MAX).contains(&chars) {
        return Err(format!(
            "A job's title is 1 to {TITLE_MAX} characters, not {chars}"
        ));
    }
    if !(1..=PRICE_MAX).contains(&price) {
        return Err(format!("A job pays 1 to {PRICE_MAX} coins, not {price}"));
    }
    Ok(())
}

/// `award_job`'s terms hold now: an open job, a resident `to`, and a
/// treasury that covers the price.
pub(crate) fn check_award(
    engine: &Engine,
    job: &str,
    to: &PersonaId,
) -> Result<Result<(), String>, EngineError> {
    let j = match open_job(engine, job)? {
        Ok(j) => j,
        Err(e) => return Ok(Err(e)),
    };
    if engine
        .store
        .lock()
        .living_persona(&engine.room_id, to)?
        .is_none()
    {
        return Ok(Err(format!(
            "there is no one in the room with the id {}",
            one_line(&cap(to.as_str()))
        )));
    }
    let treasury = engine
        .store
        .lock()
        .balance(&engine.room_id, &Account::Treasury)?;
    if treasury < i64::from(j.price) {
        return Ok(Err(format!(
            "the treasury holds {treasury} coins and job {} pays {}",
            j.job_id, j.price
        )));
    }
    Ok(Ok(()))
}

/// `cancel_job`'s terms hold now: an open job.
pub(crate) fn check_cancel(engine: &Engine, job: &str) -> Result<Result<(), String>, EngineError> {
    Ok(open_job(engine, job)?.map(|_| ()))
}

fn actor() -> Actor {
    Actor::system(crate::acts::ACTS_ACTOR)
}

/// A passed `post_job`: `job.posted`, caused by the `act.passed`.
pub(crate) fn post(
    engine: &mut Engine,
    vote_id: &VoteId,
    title: &str,
    price: u32,
    cause: &EventId,
) -> Result<(), EngineError> {
    let body = EventKind::JobPosted(JobPosted {
        job_id: engine.ids().next_id(prefix::JOB),
        vote_id: vote_id.clone(),
        title: title.trim().to_owned(),
        price,
    });
    engine.append(engine.event_now(actor(), body).caused_by(cause.clone()))?;
    Ok(())
}

/// A passed `award_job` whose terms hold (checked just before):
/// `job.awarded` and the treasury's payment, in one transaction.
pub(crate) fn award(
    engine: &mut Engine,
    vote_id: &VoteId,
    job: &str,
    to: &PersonaId,
    cause: &EventId,
) -> Result<(), EngineError> {
    let Ok(j) = open_job(engine, job)? else {
        return Ok(()); // checked by the caller
    };
    let awarded = engine
        .event_now(
            actor(),
            EventKind::JobAwarded(JobAwarded {
                job_id: j.job_id.clone(),
                vote_id: vote_id.clone(),
                to: to.clone(),
                price: j.price,
            }),
        )
        .caused_by(cause.clone());
    let paid = engine
        .event_now(
            Actor::system(crate::wealth::ACTOR),
            EventKind::WealthPaid(WealthPaid {
                transfer_id: engine.ids().next_id(prefix::TRANSFER),
                from: Account::Treasury,
                to: Account::Persona(to.clone()),
                amount: j.price,
                memo: format!("job {}: {}", j.job_id, one_line(&cap(&j.title))),
                side: PaySide::Both,
            }),
        )
        .caused_by(cause.clone());
    engine.store.lock().append_all(vec![awarded, paid])?;
    Ok(())
}

/// A passed `cancel_job`: `job.cancelled`.
pub(crate) fn cancel(
    engine: &mut Engine,
    vote_id: &VoteId,
    job: &str,
    cause: &EventId,
) -> Result<(), EngineError> {
    let Ok(j) = open_job(engine, job)? else {
        return Ok(());
    };
    let body = EventKind::JobCancelled(JobCancelled {
        job_id: j.job_id,
        vote_id: vote_id.clone(),
    });
    engine.append(engine.event_now(actor(), body).caused_by(cause.clone()))?;
    Ok(())
}

/// The jobs board line of a turn prompt, `None` without open jobs or
/// without wealth.
pub fn board_line(engine: &Engine) -> Result<Option<String>, EngineError> {
    if !engine.society.wealth {
        return Ok(None);
    }
    let open: Vec<String> = jobs(engine)?
        .into_iter()
        .filter(|j| j.closed.is_none())
        .map(|j| {
            format!(
                "{} \"{}\" pays {} coins (posted day {})",
                j.job_id,
                one_line(&cap(&j.title)).replace('"', "'"),
                j.price,
                j.posted_day
            )
        })
        .collect();
    if open.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!(
        "Jobs board (paid from the treasury when the room passes award_job): {}.",
        open.join("; ")
    )))
}
