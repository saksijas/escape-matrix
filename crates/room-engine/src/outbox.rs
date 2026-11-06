//! v1 Task 8 (design v1 §5.5 D30, §9 D35 D36, §7): the service's outbox.
//!
//! `room run` (the service) polls it beside the rooms ([`beside`]); no
//! persona, tool, turn or engine step calls it, and it holds no handle on
//! the approve path: approving stays `room approve`, the operator's alone,
//! and approving sends nothing. The outbox only reads what was approved
//! and mails it.
//!
//! **At most once.** For each sendable action (an `email_user` action
//! approved after the last `store.upgraded` marker, not yet started; see
//! `room_store::emails_to_send`) the outbox appends `action.send_started`
//! (re-checking, inside the same `BEGIN IMMEDIATE` transaction, that it
//! is still sendable), then hands the mail to the [`Mailer`], then appends
//! `action.sent {message_id}` or `action.send_failed {error}`. An action
//! with a `send_started` is never sent again: a crash after it leaves the
//! action `unknown` (its status and the daily report say so), and a
//! failure is final. There is no automatic retry.
//!
//! **One recipient.** The mail's only recipient is `[contact] to`, given
//! to [`Outbox::new`] by the service from `room.toml`. The payload's
//! `subject` and `body` are the only fields read from the action; any
//! other field (a `to`, a `cc`) is ignored. Subject and body are cleaned
//! (no control characters; the subject is one line) and capped, and a
//! footer names the room, persona and action.
//!
//! **Daily digest** (`oversight.email_daily_report`, off by default): once
//! the real Europe/Sarajevo day has turned, one mail of the previous day's
//! daily reports (every room's, rendered from the log), recorded as
//! `digest.send_started` → `digest.sent` | `digest.send_failed`, at most
//! once per date. A day without reports sends nothing.
//!
//! **Brakes.** Nothing is sent while the kill switch is pulled. Every error
//! is scrubbed of the SMTP credentials ([`Outbox::scrubbing`]) and, final
//! whole-branch review I1, of the recipient (`[contact] to`, which a
//! server's `RCPT TO` rejection echoes), and recorded as one line.

use std::cell::Cell;
use std::future::Future;
use std::sync::Arc;

use room_core::event::{Actor, NewEvent};
use room_core::id::{ActionId, SessionId};
use room_core::kinds::{
    ActionSendFailed, ActionSendStarted, ActionSent, DigestSendFailed, DigestSendStarted,
    DigestSent, EventKind,
};
use room_core::time::{sarajevo_day, sarajevo_day_before, sarajevo_day_bounds};
use room_mail::{Mailer, OutgoingMail};
use room_store::{EmailToSend, OUTBOX_ACTOR, SharedStore, digest_started, emails_to_send};
use room_tools::KillSwitch;
use serde_json::Value;

use crate::engine::EngineError;

/// How often the service polls the outbox (real seconds).
pub const POLL_SECONDS: u64 = 30;
/// A subject's cap, in characters (before the `[room/persona]` prefix).
pub const SUBJECT_MAX_CHARS: usize = 200;
/// A body's cap, in characters (before the footer).
pub const BODY_MAX_CHARS: usize = 20_000;
/// A recorded error's cap, in characters.
pub const ERROR_MAX_CHARS: usize = 500;

/// The service's outbox: one recipient, one mailer.
pub struct Outbox {
    to: String,
    mailer: Arc<dyn Mailer>,
    kill: Arc<KillSwitch>,
    digest: bool,
    scrub: Vec<String>,
}

/// What one poll did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Polled {
    /// Actions the server accepted.
    pub sent: Vec<ActionId>,
    /// Actions whose send failed (never retried).
    pub failed: Vec<ActionId>,
    /// The Sarajevo date whose digest was handed to the server (sent or
    /// failed), if any.
    pub digest: Option<String>,
}

impl Outbox {
    /// `to` is `[contact] to`: the only recipient there is.
    pub fn new(to: impl Into<String>, mailer: Arc<dyn Mailer>, kill: Arc<KillSwitch>) -> Self {
        Self {
            to: to.into(),
            mailer,
            kill,
            digest: false,
            scrub: vec![],
        }
    }

    /// `oversight.email_daily_report`.
    pub fn with_daily_digest(mut self, on: bool) -> Self {
        self.digest = on;
        self
    }

    /// Values no recorded error may contain ([`room_mail::SmtpSettings::secrets`]:
    /// the SMTP password and user, raw and base64). The recipient is always
    /// scrubbed too.
    pub fn scrubbing(mut self, secrets: Vec<String>) -> Self {
        self.scrub = secrets;
        self
    }

    /// Sends every sendable action once, then the digest when it is due.
    /// The store is never locked across a send.
    pub async fn poll(&self, store: &SharedStore) -> Result<Polled, EngineError> {
        let mut polled = Polled::default();
        if self.kill.is_pulled() {
            return Ok(polled);
        }
        let todo = store.lock().emails_to_send()?;
        for email in todo {
            if self.kill.is_pulled() {
                break;
            }
            let room = SessionId::new(email.room.as_str());
            let started = {
                let mut s = store.lock();
                let new = s
                    .new_event(
                        actor(),
                        EventKind::ActionSendStarted(ActionSendStarted {
                            action_id: email.action_id.clone(),
                        }),
                    )
                    .session(room.clone())
                    .caused_by(email.approved.clone());
                let id = email.action_id.clone();
                s.append_all_if(
                    move |c| Ok(!emails_to_send(c, Some(&id))?.is_empty()),
                    vec![new],
                )?
            };
            let Some(started) = started.and_then(|mut v| v.pop()) else {
                continue; // no longer sendable
            };
            let mail = action_mail(&self.to, &email);
            let body = match self.mailer.send(&mail).await {
                Ok(message_id) => {
                    polled.sent.push(email.action_id.clone());
                    EventKind::ActionSent(ActionSent {
                        action_id: email.action_id.clone(),
                        message_id,
                    })
                }
                Err(e) => {
                    polled.failed.push(email.action_id.clone());
                    EventKind::ActionSendFailed(ActionSendFailed {
                        action_id: email.action_id.clone(),
                        error: self.error_line(&e.0),
                    })
                }
            };
            let mut s = store.lock();
            let new = s
                .new_event(actor(), body)
                .session(room)
                .caused_by(started.id);
            s.append(new)?;
        }
        if self.digest && !self.kill.is_pulled() {
            polled.digest = self.digest(store).await?;
        }
        Ok(polled)
    }

    /// The digest of yesterday (Sarajevo), when it has reports and was
    /// never started.
    async fn digest(&self, store: &SharedStore) -> Result<Option<String>, EngineError> {
        let prepared = {
            let s = store.lock();
            let today = sarajevo_day(s.clock().now());
            let Some(date) = sarajevo_day_before(&today) else {
                return Ok(None);
            };
            let Some((from, to)) = sarajevo_day_bounds(&date) else {
                return Ok(None);
            };
            if digest_started(s.conn(), &date)? {
                return Ok(None);
            }
            let reports = s.reports_ended_between(from, to)?;
            if reports.is_empty() {
                return Ok(None);
            }
            let mut texts = vec![];
            for (room, day) in &reports {
                texts.push(crate::report::render(&s, room, *day)?);
            }
            let names: Vec<String> = reports
                .iter()
                .map(|(room, day)| format!("{room}/day-{day}"))
                .collect();
            (date, names, texts)
        };
        let (date, names, texts) = prepared;
        let started = {
            let mut s = store.lock();
            let new = s.new_event(
                actor(),
                EventKind::DigestSendStarted(DigestSendStarted {
                    date: date.clone(),
                    reports: names.clone(),
                }),
            );
            let d = date.clone();
            s.append_all_if(move |c| Ok(!digest_started(c, &d)?), vec![new])?
        };
        let Some(started) = started.and_then(|mut v| v.pop()) else {
            return Ok(None);
        };
        let mail = digest_mail(&self.to, &date, &names, &texts);
        let body = match self.mailer.send(&mail).await {
            Ok(message_id) => EventKind::DigestSent(DigestSent {
                date: date.clone(),
                message_id,
            }),
            Err(e) => EventKind::DigestSendFailed(DigestSendFailed {
                date: date.clone(),
                error: self.error_line(&e.0),
            }),
        };
        let mut s = store.lock();
        let new: NewEvent = s.new_event(actor(), body).caused_by(started.id);
        s.append(new)?;
        Ok(Some(date))
    }

    /// An error as recorded: scrubbed (I1: the recipient too; longest
    /// value first), one line, capped.
    fn error_line(&self, text: &str) -> String {
        let mut secrets: Vec<&str> = self.scrub.iter().map(String::as_str).collect();
        secrets.push(self.to.as_str());
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        let line = clean_line(&room_llm::scrub(text, &secrets));
        cap(&line, ERROR_MAX_CHARS)
    }
}

fn actor() -> Actor {
    Actor::system(OUTBOX_ACTOR)
}

/// The mail of one approved action: subject and body from its payload
/// (nothing else is read from it), cleaned, plus the footer.
pub fn action_mail(to: &str, email: &EmailToSend) -> OutgoingMail {
    let field = |k: &str| email.payload.get(k).and_then(Value::as_str).unwrap_or("");
    let subject = cap(&clean_line(field("subject")), SUBJECT_MAX_CHARS);
    let subject = if subject.is_empty() {
        "(no subject)".to_owned()
    } else {
        subject
    };
    let body = cap(&clean_body(field("body")), BODY_MAX_CHARS);
    let (room, persona, action) = (&email.room, &email.requested_by, &email.action_id);
    OutgoingMail {
        to: to.to_owned(),
        subject: format!("[{room}/{persona}] {subject}"),
        body: format!(
            "{body}\n\n-- \nRoom: {room}\nPersona: {persona}\nAction: {action}\n\n\
             Sent by the room service because you approved {action}. Replies to this \
             email are not read; answer with: room reply {action} \"<text>\"\n"
        ),
        id_left: format!("{action}.{room}"),
    }
}

/// The digest mail of `date`.
fn digest_mail(to: &str, date: &str, names: &[String], texts: &[String]) -> OutgoingMail {
    OutgoingMail {
        to: to.to_owned(),
        subject: format!("[room] Daily reports for {date} (Europe/Sarajevo)"),
        body: format!(
            "{}\n\n-- \nReports: {}\nSent by the room service (oversight.email_daily_report); \
             no model wrote this mail.\n",
            texts
                .iter()
                .map(|t| clean_body(t))
                .collect::<Vec<_>>()
                .join("\n\n---\n\n"),
            names.join(", ")
        ),
        id_left: format!("digest.{date}"),
    }
}

/// One line: every control character (newlines included) becomes a space,
/// runs of whitespace collapse, ends trimmed.
pub fn clean_line(s: &str) -> String {
    s.split(|c: char| c.is_control() || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Text with `\n` line ends and no control characters but `\n` and `\t`.
pub fn clean_body(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect::<String>()
        .trim_end()
        .to_owned()
}

fn cap(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}

/// Runs `rooms` with the outbox polled beside it: once at once, then each
/// time `tick` resolves (the service sleeps [`POLL_SECONDS`]), and once
/// more after `rooms` finishes, so a send in flight completes and an
/// approval made during the run still goes out. `log` sees every poll.
/// Returns `rooms`' output.
pub async fn beside<T, F>(
    rooms: impl Future<Output = T>,
    outbox: &Outbox,
    store: &SharedStore,
    tick: impl Fn() -> F,
    log: impl Fn(Result<&Polled, &EngineError>),
) -> T
where
    F: Future<Output = ()>,
{
    let done = Cell::new(false);
    let wake = tokio::sync::Notify::new();
    let rooms = async {
        let out = rooms.await;
        done.set(true);
        wake.notify_one();
        out
    };
    let serve = async {
        loop {
            match outbox.poll(store).await {
                Ok(p) => log(Ok(&p)),
                Err(e) => log(Err(&e)),
            }
            if done.get() {
                break;
            }
            tokio::select! {
                _ = tick() => {}
                _ = wake.notified() => {}
            }
        }
    };
    let (out, ()) = tokio::join!(rooms, serve);
    out
}
