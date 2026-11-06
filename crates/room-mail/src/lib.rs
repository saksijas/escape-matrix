//! v1 Task 8 (design v1 §5.5 D30, §9 D36): the service's outbound mail.
//!
//! Non-agent code only: the service's outbox (`room_engine::outbox`) is
//! the one caller; no persona, tool or engine turn reaches it. A
//! [`Mailer`] takes an [`OutgoingMail`] the outbox built and hands it to a
//! server once; it never retries. [`SmtpMailer`] speaks SMTP through
//! `lettre` over rustls (ring provider, the OS's root certificates; no
//! OpenSSL), STARTTLS by default or implicit TLS, always authenticated,
//! never plain text. [`FakeMailer`] records what it is given, for tests.
//!
//! Credentials: [`SmtpSettings::from_lookup`] reads the env vars
//! `[smtp]` names, once, at service start. The password lives only in the
//! settings and the transport; `Debug` prints neither, and
//! [`SmtpSettings::secrets`] lists what an error must be scrubbed of
//! before it is recorded.

use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::time::Duration;

use lettre::message::{Mailbox, header::ContentType};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use room_core::config::{SmtpConfig, SmtpTls, is_single_address};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// How long one SMTP exchange may take before it fails (connect, TLS,
/// auth and data together count against lettre's per-command timeout).
pub const SMTP_TIMEOUT: Duration = Duration::from_secs(30);

/// One mail, built by non-agent code. There is exactly one recipient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingMail {
    /// `[contact] to`, and nothing else (the outbox fills it).
    pub to: String,
    /// One line.
    pub subject: String,
    pub body: String,
    /// The left part of the `Message-ID` (`act_0001.room_1`); the mailer
    /// adds `@<sender's domain>`.
    pub id_left: String,
}

/// A send that did not go through. The text may quote the server, so the
/// caller scrubs it before recording it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct MailError(pub String);

/// Hands a mail to a server, once.
pub trait Mailer: Send + Sync {
    /// The `Message-ID` the mail went out with, or why it did not.
    fn send<'a>(&'a self, mail: &'a OutgoingMail) -> BoxFuture<'a, Result<String, MailError>>;
}

/// The SMTP password. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password([redacted])")
    }
}

/// Why the SMTP settings are unusable. Names env vars, never a value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SettingsError {
    #[error("env var {0} is not set")]
    Missing(String),
    #[error("env var {0} is not a port number")]
    Port(String),
    #[error("the sender ({0}) is not one plain email address")]
    From(String),
}

/// `[smtp]` resolved from env at service start.
#[derive(Debug, Clone)]
pub struct SmtpSettings {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub pass: Password,
    /// The `From` address: `from_env`'s value, else the user.
    pub from: String,
    pub tls: SmtpTls,
}

impl SmtpSettings {
    /// Reads exactly the env vars `cfg` names (once; the service calls it
    /// at start). A missing or empty var refuses, naming the var.
    pub fn from_lookup(
        cfg: &SmtpConfig,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, SettingsError> {
        let get = |name: &str| {
            lookup(name)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
                .ok_or_else(|| SettingsError::Missing(name.to_owned()))
        };
        let host = get(&cfg.host_env)?;
        let port = get(&cfg.port_env)?
            .parse::<u16>()
            .map_err(|_| SettingsError::Port(cfg.port_env.clone()))?;
        let user = get(&cfg.user_env)?;
        // The password is used as given (spaces may be part of it).
        let pass = lookup(&cfg.pass_env)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| SettingsError::Missing(cfg.pass_env.clone()))?;
        let (from, from_name) = match &cfg.from_env {
            Some(name) => (get(name)?, name.clone()),
            None => (user.clone(), cfg.user_env.clone()),
        };
        if !is_single_address(&from) {
            return Err(SettingsError::From(from_name));
        }
        Ok(Self {
            host,
            port,
            user,
            pass: Password(pass),
            from,
            tls: cfg.tls,
        })
    }

    /// What an error must be scrubbed of before it is recorded: the
    /// password and the user name, and (final whole-branch review I1) the
    /// forms lettre puts on the wire, which a server's reply (quoted in
    /// lettre's error text) may echo: `AUTH PLAIN`'s base64 of
    /// `"\0user\0pass"` and `AUTH LOGIN`'s base64 of each, standard
    /// alphabet, padded and unpadded. Longest first, so a shorter value
    /// never splits a longer one before it is replaced.
    pub fn secrets(&self) -> Vec<String> {
        use base64::Engine as _;
        use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
        let (user, pass) = (self.user.as_str(), self.pass.0.as_str());
        let plain = format!("\0{user}\0{pass}");
        let mut out = vec![pass.to_owned(), user.to_owned()];
        for raw in [plain.as_str(), user, pass] {
            out.push(STANDARD.encode(raw));
            out.push(STANDARD_NO_PAD.encode(raw));
        }
        out.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        out.dedup();
        out
    }
}

/// SMTP via `lettre` (async, tokio, rustls).
pub struct SmtpMailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
    domain: String,
}

impl fmt::Debug for SmtpMailer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SmtpMailer")
            .field("from", &self.from.email.to_string())
            .finish_non_exhaustive()
    }
}

impl SmtpMailer {
    /// Builds the transport. It does not connect: the first send does.
    pub fn new(s: SmtpSettings) -> Result<Self, MailError> {
        let builder = match s.tls {
            SmtpTls::Starttls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&s.host),
            SmtpTls::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(&s.host),
        }
        .map_err(|e| MailError(format!("smtp host: {e}")))?;
        let transport = builder
            .port(s.port)
            .credentials(Credentials::new(s.user, s.pass.0))
            .timeout(Some(SMTP_TIMEOUT))
            .build();
        let from: Mailbox = s
            .from
            .parse()
            .map_err(|_| MailError("the sender is not an email address".into()))?;
        let domain = from.email.domain().to_owned();
        Ok(Self {
            transport,
            from,
            domain,
        })
    }

    /// The message `mail` goes out as: one `From`, one `To`, the subject,
    /// a `Message-ID` and a plain-text UTF-8 body. Nothing else.
    pub fn message(&self, mail: &OutgoingMail) -> Result<Message, MailError> {
        let to: Mailbox = mail
            .to
            .parse()
            .map_err(|_| MailError("the recipient is not an email address".into()))?;
        Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject(mail.subject.as_str())
            .message_id(Some(self.message_id(mail)))
            .date_now()
            .header(ContentType::TEXT_PLAIN)
            .body(mail.body.clone())
            .map_err(|e| MailError(format!("cannot build the message: {e}")))
    }

    /// The message's bytes as they would go on the wire (tests read the
    /// headers).
    pub fn formatted(&self, mail: &OutgoingMail) -> Result<Vec<u8>, MailError> {
        Ok(self.message(mail)?.formatted())
    }

    /// The SMTP envelope's recipients (`RCPT TO`).
    pub fn envelope_to(&self, mail: &OutgoingMail) -> Result<Vec<String>, MailError> {
        Ok(self
            .message(mail)?
            .envelope()
            .to()
            .iter()
            .map(ToString::to_string)
            .collect())
    }

    fn message_id(&self, mail: &OutgoingMail) -> String {
        format!("<{}@{}>", mail.id_left, self.domain)
    }
}

impl Mailer for SmtpMailer {
    fn send<'a>(&'a self, mail: &'a OutgoingMail) -> BoxFuture<'a, Result<String, MailError>> {
        Box::pin(async move {
            let message = self.message(mail)?;
            self.transport
                .send(message)
                .await
                .map_err(|e| MailError(format!("smtp: {e}")))?;
            Ok(self.message_id(mail))
        })
    }
}

/// What a [`FakeMailer`] does with its next mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeReply {
    /// Accept it (the default once the script is empty).
    Ok,
    /// Refuse it with this server text.
    Fail(String),
    /// Never answer (a crash mid-send, once the caller gives up).
    Hang,
}

/// A mailer for tests: records every accepted mail, follows a script.
#[derive(Debug, Default)]
pub struct FakeMailer {
    sent: Mutex<Vec<OutgoingMail>>,
    script: Mutex<VecDeque<FakeReply>>,
    attempts: Mutex<u32>,
}

impl FakeMailer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues what the next unscripted send does.
    pub fn script(&self, reply: FakeReply) {
        self.script.lock().expect("fake mailer").push_back(reply);
    }

    /// The mails accepted so far, in order.
    pub fn sent(&self) -> Vec<OutgoingMail> {
        self.sent.lock().expect("fake mailer").clone()
    }

    /// How many sends were attempted (accepted, failed or hung).
    pub fn attempts(&self) -> u32 {
        *self.attempts.lock().expect("fake mailer")
    }
}

impl Mailer for FakeMailer {
    fn send<'a>(&'a self, mail: &'a OutgoingMail) -> BoxFuture<'a, Result<String, MailError>> {
        *self.attempts.lock().expect("fake mailer") += 1;
        let reply = self
            .script
            .lock()
            .expect("fake mailer")
            .pop_front()
            .unwrap_or(FakeReply::Ok);
        Box::pin(async move {
            match reply {
                FakeReply::Ok => {
                    self.sent.lock().expect("fake mailer").push(mail.clone());
                    Ok(format!("<{}@fake.invalid>", mail.id_left))
                }
                FakeReply::Fail(text) => Err(MailError(text)),
                FakeReply::Hang => std::future::pending().await,
            }
        })
    }
}
