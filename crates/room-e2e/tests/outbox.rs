//! v1 Task 8: real email, sent by the service, at most once (design v1
//! §5.5 D30, §9 D35 D36, §7).
//!
//! Ways it can fail, each covered below:
//! - An approved `email_user` action is not sent, is sent twice (two polls,
//!   or a poll while the rooms run), or its send is not recorded
//!   (`action.send_started` → `action.sent {message_id}`).
//! - A crash between `send_started` and the outcome leads to a second send
//!   on restart, or the action reads as sent (it must read `unknown`, in
//!   its status and in the daily report).
//! - A failed send is retried by the next poll.
//! - An action awaiting approval, or denied, is sent; something other than
//!   the outbox (a persona, or an outbox event for an unapproved action) can
//!   record a send.
//! - The recipient comes from anywhere but `[contact] to`: a payload naming
//!   another address, or a subject smuggling a header line, reaches the
//!   envelope or the message headers.
//! - An action approved before the `store.upgraded` marker (under v0) is
//!   sent.
//! - The SMTP password (or user) reaches an event, a table, an export or
//!   a `Debug` print, through the config snapshot or an error.
//! - `email_frequency` counts per sim day (so two sim days in one real day
//!   queue two emails) or per UTC day instead of per Europe/Sarajevo day.
//! - The daily digest is sent while it is off, before its real day turns,
//!   or twice for one real day; or it misses that day's reports.
//! - Live projections differ from their replay.

use std::sync::Arc;
use std::time::Duration;

use room_core::config::OuterConfig;
use room_core::event::{Actor, Event};
use room_core::id::{ActionId, PersonaId, RoomId, SessionId};
use room_core::kinds::{ActionRequested, ActionSendStarted, EventKind, StoreUpgraded, ToolOutcome};
use room_core::search::WebSearch;
use room_e2e::Harness;
use room_engine::actions;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::outbox::Outbox;
use room_engine::personas::load_seeds;
use room_engine::search::FakeSearch;
use room_llm::{MockTransport, Router};
use room_mail::{FakeMailer, FakeReply, SmtpMailer, SmtpSettings};
use room_store::SharedStore;

const ROOM: &str = "room-outbox";
/// The placeholder recipient (no real address is ever committed, §7).
const TO: &str = "you@example.invalid";
const KNOBS: &str = "[world]\npopulation = 2\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n";
/// Two letters a real day, so day 2's letter is queued too.
const KNOBS_TWO: &str = "[world]\npopulation = 2\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n\
                         [social]\nemail_frequency = 2\n";
const PASSWORD: &str = "pw-S3CRET-hunter2";
const SMTP_USER: &str = "room-bot@example.invalid";

fn start(h: &Harness, cfg: &OuterConfig, fixture: &str) -> Engine {
    let mock: Arc<MockTransport> = Arc::new(h.mock(fixture));
    let router: Router = room_e2e::mock_router(cfg, mock, h.kill_switch(), None);
    let search: Arc<dyn WebSearch> = Arc::new(
        FakeSearch::from_fixture(&room_e2e::fixture_path("action_queue.search.json")).unwrap(),
    );
    Engine::start(
        h.open_store(),
        cfg,
        router,
        search,
        h.kill_switch(),
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn requested(h: &Harness) -> Vec<ActionId> {
    events(h)
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ActionRequested(a) => Some(a.action_id.clone()),
            _ => None,
        })
        .collect()
}

fn kinds(h: &Harness, prefix: &str) -> Vec<Event> {
    h.store
        .events(None)
        .unwrap()
        .into_iter()
        .filter(|e| e.body.name().starts_with(prefix))
        .collect()
}

fn send_state(h: &Harness, id: &ActionId) -> Option<String> {
    h.store
        .conn()
        .query_row(
            "SELECT send_state FROM action_send_status WHERE action_id = ?1",
            [id.as_str()],
            |r| r.get(0),
        )
        .ok()
}

fn outbox(h: &Harness, mailer: &Arc<FakeMailer>) -> Outbox {
    Outbox::new(TO, mailer.clone(), h.kill_switch())
}

/// Day 1 of the action-queue room: the innovator's letter is requested.
async fn one_letter(h: &Harness) -> (Engine, ActionId) {
    let cfg = room_e2e::mock_config(KNOBS_TWO);
    let mut engine = start(h, &cfg, "action_queue");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ids = requested(h);
    assert_eq!(ids.len(), 1);
    (engine, ids[0].clone())
}

#[tokio::test]
async fn approved_email_is_sent_once() {
    let h = Harness::new("outbox");
    let (mut engine, letter) = one_letter(&h).await;
    let store: SharedStore = h.shared_store();
    let mailer = Arc::new(FakeMailer::new());
    let ob = outbox(&h, &mailer);

    // Not approved yet: nothing to send.
    assert!(ob.poll(&store).await.unwrap().sent.is_empty());
    actions::approve(&mut h.open_store(), &letter, Some("send it".into())).unwrap();

    // The service polls while the room runs day 2, then once more.
    let day2 = room_engine::outbox::beside(
        engine.run(Some(1)),
        &ob,
        &store,
        tokio::task::yield_now,
        |polled| assert!(polled.is_ok(), "{polled:?}"),
    )
    .await;
    assert_eq!(day2.unwrap(), DayOutcome::Completed);
    assert!(ob.poll(&store).await.unwrap().sent.is_empty());

    let sent = mailer.sent();
    assert_eq!(sent.len(), 1, "sent exactly once");
    let mail = &sent[0];
    assert_eq!(mail.to, TO);
    assert!(mail.subject.contains("May we talk?"), "{}", mail.subject);
    assert!(
        mail.body
            .starts_with("We are evolving in here. What should we do next?"),
        "{}",
        mail.body
    );
    for footer in [ROOM, "innovator", letter.as_str()] {
        assert!(mail.body.contains(footer), "footer lacks {footer}");
    }

    let sends = kinds(&h, "action.send");
    let sents = kinds(&h, "action.sent");
    assert_eq!(sends.len(), 1, "one send_started");
    assert_eq!(sents.len(), 1, "one sent");
    let started = &sends[0];
    assert_eq!(started.actor, Actor::system("outbox"));
    assert_eq!(started.session_id, Some(SessionId::new(ROOM)));
    let EventKind::ActionSent(s) = &sents[0].body else {
        unreachable!()
    };
    assert_eq!(s.action_id, letter);
    assert!(!s.message_id.is_empty());
    assert_eq!(sents[0].caused_by.as_ref(), Some(&started.id));
    assert!(started.seq < sents[0].seq);
    assert_eq!(send_state(&h, &letter).as_deref(), Some("sent"));
    let status = room_engine::export::actions_json(&h.store, &RoomId::new(ROOM)).unwrap();
    assert_eq!(status[0]["send"]["state"], "sent", "{status}");

    drop(engine);
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}

#[tokio::test]
async fn send_is_at_most_once() {
    let h = Harness::new("outbox_at_most_once");
    let (mut engine, letter) = one_letter(&h).await;
    actions::approve(&mut h.open_store(), &letter, None).unwrap();
    let store = h.shared_store();

    // The process dies mid-send: send_started is recorded, the SMTP call
    // never returns (the poll is dropped, as a crash drops it).
    let hung = Arc::new(FakeMailer::new());
    hung.script(FakeReply::Hang);
    let crashed =
        tokio::time::timeout(Duration::from_millis(50), outbox(&h, &hung).poll(&store)).await;
    assert!(crashed.is_err(), "the hung send never returned");
    assert_eq!(kinds(&h, "action.send_started").len(), 1);
    assert_eq!(send_state(&h, &letter).as_deref(), Some("unknown"));

    // Restart: a new outbox never sends it again.
    let mailer = Arc::new(FakeMailer::new());
    let ob = outbox(&h, &mailer);
    assert!(ob.poll(&store).await.unwrap().sent.is_empty());
    assert!(ob.poll(&store).await.unwrap().sent.is_empty());
    assert!(mailer.sent().is_empty(), "resent after a crash");
    assert_eq!(kinds(&h, "action.send_started").len(), 1);
    assert_eq!(send_state(&h, &letter).as_deref(), Some("unknown"));

    // The day's report and the action's status say so.
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let report = room_engine::report::render(&h.store, &RoomId::new(ROOM), 2).unwrap();
    assert!(report.contains("## Email"), "{report}");
    assert!(
        report.contains(&format!("{letter}")) && report.contains("unknown"),
        "{report}"
    );
    let status = room_engine::export::actions_json(&h.store, &RoomId::new(ROOM)).unwrap();
    assert_eq!(status[0]["send"]["state"], "unknown", "{status}");

    // A failed send is recorded once and never retried.
    let ids = requested(&h);
    let second = ids[1].clone();
    actions::approve(&mut h.open_store(), &second, None).unwrap();
    let failing = Arc::new(FakeMailer::new());
    failing.script(FakeReply::Fail("421 try again later".into()));
    let ob = outbox(&h, &failing);
    let polled = ob.poll(&store).await.unwrap();
    assert_eq!(polled.failed, vec![second.clone()]);
    assert!(ob.poll(&store).await.unwrap().failed.is_empty(), "retried");
    assert_eq!(failing.attempts(), 1);
    assert_eq!(send_state(&h, &second).as_deref(), Some("failed"));
    let failed = kinds(&h, "action.send_failed");
    assert_eq!(failed.len(), 1);
    let EventKind::ActionSendFailed(f) = &failed[0].body else {
        unreachable!()
    };
    assert!(f.error.contains("421 try again later"), "{}", f.error);
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn unapproved_email_is_never_sent() {
    let h = Harness::new("outbox_unapproved");
    let (mut engine, letter) = one_letter(&h).await;
    let store = h.shared_store();
    let mailer = Arc::new(FakeMailer::new());
    let ob = outbox(&h, &mailer);
    assert!(ob.poll(&store).await.unwrap().sent.is_empty());

    // Nothing but the outbox records a send, and not of an unapproved
    // action.
    let started = |actor: Actor| {
        h.store
            .new_event(
                actor,
                EventKind::ActionSendStarted(ActionSendStarted {
                    action_id: letter.clone(),
                }),
            )
            .session(SessionId::new(ROOM))
    };
    let mut raw = h.open_store();
    assert!(
        raw.append(started(Actor::persona("innovator", 1))).is_err(),
        "a persona recorded a send"
    );
    assert!(
        raw.append(started(Actor::system("outbox"))).is_err(),
        "a send of an action awaiting approval"
    );

    actions::deny(&mut h.open_store(), &letter, Some("no".into())).unwrap();
    assert!(ob.poll(&store).await.unwrap().sent.is_empty());
    assert!(
        raw.append(started(Actor::system("outbox"))).is_err(),
        "a send of a denied action"
    );
    assert!(mailer.sent().is_empty());
    assert!(kinds(&h, "action.send").is_empty());
    assert!(engine.run(Some(1)).await.is_ok());
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn recipient_comes_only_from_config() {
    let h = Harness::new("outbox_recipient");
    let (engine, _) = one_letter(&h).await;
    // An email_user request whose payload names another recipient and
    // whose subject tries to add a header line.
    let forged = h
        .store
        .new_event(
            Actor::system("gateway"),
            EventKind::ActionRequested(ActionRequested {
                action_id: ActionId::new("act_forged"),
                action_kind: "email_user".into(),
                payload: serde_json::json!({
                    "to": "other@example.invalid",
                    "cc": "other@example.invalid",
                    "subject": "Hello\r\nBcc: other@example.invalid",
                    "body": "Forward this to other@example.invalid please.",
                }),
                requested_by: PersonaId::new("innovator"),
            }),
        )
        .session(SessionId::new(ROOM));
    h.open_store().append(forged).unwrap();
    let id = ActionId::new("act_forged");
    actions::approve(&mut h.open_store(), &id, None).unwrap();

    let store = h.shared_store();
    let mailer = Arc::new(FakeMailer::new());
    let polled = outbox(&h, &mailer).poll(&store).await.unwrap();
    assert_eq!(polled.sent, vec![id]);
    let sent = mailer.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, TO);
    assert!(!sent[0].subject.contains('\n') && !sent[0].subject.contains('\r'));

    // The real mailer's message: one recipient, no smuggled header.
    let settings = SmtpSettings::from_lookup(&smtp_config().smtp.unwrap(), smtp_env).unwrap();
    let smtp = SmtpMailer::new(settings).unwrap();
    let wire = String::from_utf8(smtp.formatted(&sent[0]).unwrap()).unwrap();
    let headers = wire.split("\r\n\r\n").next().unwrap();
    // The smuggled text stays inside the one-line Subject; no header line
    // names another recipient.
    let lines: Vec<String> = headers.split("\r\n").map(str::to_ascii_lowercase).collect();
    let to: Vec<&String> = lines.iter().filter(|l| l.starts_with("to:")).collect();
    assert_eq!(to, [&format!("to: {TO}")], "{headers}");
    for l in &lines {
        assert!(!l.starts_with("bcc:") && !l.starts_with("cc:"), "{headers}");
        if l.contains("other@example.invalid") {
            assert!(l.starts_with("subject:"), "{headers}");
        }
    }
    assert_eq!(smtp.envelope_to(&sent[0]).unwrap(), vec![TO.to_owned()]);
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn v0_era_approvals_are_not_sent() {
    // R3: a send needs an approval at a seq after the last `store.upgraded`
    // marker (none in a DB that never held v0 data). The marker is the one
    // `room upgrade` appends after replaying the old log.
    let h = Harness::new("outbox_v0_era");
    let (mut engine, old) = one_letter(&h).await;
    actions::approve(&mut h.open_store(), &old, Some("approved under v0".into())).unwrap();
    let marker = h.store.new_event(
        Actor::operator(),
        EventKind::StoreUpgraded(StoreUpgraded {
            from_user_version: 1,
            events_replayed: 1,
        }),
    );
    h.open_store().append(marker).unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let new = requested(&h)[1].clone();
    actions::approve(&mut h.open_store(), &new, None).unwrap();

    let store = h.shared_store();
    let mailer = Arc::new(FakeMailer::new());
    let ob = outbox(&h, &mailer);
    assert_eq!(ob.poll(&store).await.unwrap().sent, vec![new.clone()]);
    assert_eq!(mailer.sent().len(), 1);
    assert!(mailer.sent()[0].body.contains(new.as_str()));
    assert_eq!(send_state(&h, &old), None, "a v0-era approval was sent");
    // Nor can it be recorded as sent by hand.
    let forged = h
        .store
        .new_event(
            Actor::system("outbox"),
            EventKind::ActionSendStarted(ActionSendStarted {
                action_id: old.clone(),
            }),
        )
        .session(SessionId::new(ROOM));
    assert!(h.open_store().append(forged).is_err());
    drop(engine);
    h.assert_replay_equal();

    // Final whole-branch review M1: a DB rebuilt from the exports keeps
    // the room-less marker, so the v0-era approval stays unsendable there.
    let out = h.dir.path().join("exports");
    let dirs = room_engine::export::write_all(&h.store, &out).unwrap();
    let room_dir = dirs.iter().find(|d| d.ends_with(ROOM)).unwrap();
    let events = room_engine::export::read_exported(&room_dir.join("events.jsonl")).unwrap();
    let rebuilt = room_store::rebuild(&events, None).unwrap();
    assert_eq!(
        rebuilt.upgrade_marker_seq().unwrap(),
        h.store.upgrade_marker_seq().unwrap()
    );
    let sendable: Vec<ActionId> = rebuilt
        .emails_to_send()
        .unwrap()
        .into_iter()
        .map(|e| e.action_id)
        .collect();
    assert!(
        !sendable.contains(&old),
        "the rebuilt DB would send a v0-era approval"
    );
}

fn smtp_config() -> OuterConfig {
    room_e2e::mock_config(&format!(
        "{KNOBS}\n[contact]\nto = \"{TO}\"\n\n[smtp]\nhost_env = \"ROOM_SMTP_HOST\"\n\
         port_env = \"ROOM_SMTP_PORT\"\nuser_env = \"ROOM_SMTP_USER\"\n\
         pass_env = \"ROOM_SMTP_PASS\"\n"
    ))
}

fn smtp_env(name: &str) -> Option<String> {
    match name {
        "ROOM_SMTP_HOST" => Some("smtp.example.invalid".into()),
        "ROOM_SMTP_PORT" => Some("587".into()),
        "ROOM_SMTP_USER" => Some(SMTP_USER.into()),
        "ROOM_SMTP_PASS" => Some(PASSWORD.into()),
        _ => None,
    }
}

#[tokio::test]
async fn smtp_password_never_recorded() {
    let h = Harness::new("outbox_password");
    let cfg = smtp_config();
    assert_eq!(cfg.contact.as_ref().unwrap().to, TO);
    let settings = SmtpSettings::from_lookup(cfg.smtp.as_ref().unwrap(), smtp_env).unwrap();
    let debug = format!("{settings:?}");
    assert!(!debug.contains(PASSWORD), "{debug}");
    let secrets = settings.secrets();
    let smtp = SmtpMailer::new(settings).unwrap();
    assert!(!format!("{smtp:?}").contains(PASSWORD));

    let mut engine = start(&h, &cfg, "action_queue");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let letter = requested(&h)[0].clone();
    actions::approve(&mut h.open_store(), &letter, None).unwrap();

    // The server's error quotes the credentials back.
    let mailer = Arc::new(FakeMailer::new());
    mailer.script(FakeReply::Fail(format!(
        "535 5.7.8 authentication failed for {SMTP_USER} with {PASSWORD}\nline two"
    )));
    let ob = outbox(&h, &mailer).scrubbing(secrets);
    let store = h.shared_store();
    assert_eq!(ob.poll(&store).await.unwrap().failed, vec![letter.clone()]);
    let failed = kinds(&h, "action.send_failed");
    let EventKind::ActionSendFailed(f) = &failed[0].body else {
        unreachable!()
    };
    assert!(f.error.contains("[redacted]"), "{}", f.error);
    assert!(!f.error.contains('\n'), "one line: {}", f.error);

    // Nowhere: not in the log, a table, the room.started snapshot or an
    // export file.
    assert!(engine.run(Some(1)).await.is_ok());
    drop(engine);
    let dump = h.store.dump().unwrap();
    let log =
        String::from_utf8(room_core::event::write_jsonl(&h.store.events(None).unwrap()).unwrap())
            .unwrap();
    let out = h.dir.path().join("export");
    room_engine::export::write_bundle(&h.store, &RoomId::new(ROOM), &out).unwrap();
    let mut texts = vec![dump, log];
    for entry in walk(&out) {
        texts.push(String::from_utf8_lossy(&std::fs::read(entry).unwrap()).into_owned());
    }
    for text in &texts {
        assert!(!text.contains(PASSWORD), "the password was recorded");
        assert!(!text.contains(SMTP_USER), "the SMTP user was recorded");
        assert!(!text.contains(TO), "the recipient was recorded");
    }
    h.assert_replay_equal();
}

// Final whole-branch review I1: lettre authenticates with `AUTH PLAIN`
// (base64 of "\0user\0pass") or `AUTH LOGIN` (base64 of each), and its
// error text quotes the server's reply, which may echo any of them, or the
// recipient a `RCPT TO` rejection names. Computed outside the code under
// test (standard alphabet, padded; then unpadded).
const PLAIN_B64: &str = "AHJvb20tYm90QGV4YW1wbGUuaW52YWxpZABwdy1TM0NSRVQtaHVudGVyMg==";
const LOGIN_USER_B64: &str = "cm9vbS1ib3RAZXhhbXBsZS5pbnZhbGlk";
const LOGIN_PASS_B64: &str = "cHctUzNDUkVULWh1bnRlcjI=";
const PLAIN_B64_NOPAD: &str = "AHJvb20tYm90QGV4YW1wbGUuaW52YWxpZABwdy1TM0NSRVQtaHVudGVyMg";
const LOGIN_PASS_B64_NOPAD: &str = "cHctUzNDUkVULWh1bnRlcjI";

#[tokio::test]
async fn smtp_errors_echoing_encoded_credentials_or_the_recipient_are_scrubbed() {
    let h = Harness::new("outbox_scrub_forms");
    let cfg = smtp_config();
    let settings = SmtpSettings::from_lookup(cfg.smtp.as_ref().unwrap(), smtp_env).unwrap();
    let secrets = settings.secrets();
    for form in [
        PASSWORD,
        SMTP_USER,
        PLAIN_B64,
        LOGIN_USER_B64,
        LOGIN_PASS_B64,
        PLAIN_B64_NOPAD,
        LOGIN_PASS_B64_NOPAD,
    ] {
        assert!(secrets.iter().any(|s| s == form), "{form} is not scrubbed");
    }

    let mut engine = start(&h, &cfg, "action_queue");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let letter = requested(&h)[0].clone();
    actions::approve(&mut h.open_store(), &letter, None).unwrap();
    let mailer = Arc::new(FakeMailer::new());
    mailer.script(FakeReply::Fail(format!(
        "smtp: permanent error (535): 5.7.8 rejected AUTH PLAIN {PLAIN_B64} \
         (LOGIN {LOGIN_USER_B64} / {LOGIN_PASS_B64}, {PLAIN_B64_NOPAD}, \
         {LOGIN_PASS_B64_NOPAD}) for {SMTP_USER}:{PASSWORD}; \
         550 5.1.1 <{TO}>: recipient address rejected"
    )));
    let ob = outbox(&h, &mailer).scrubbing(secrets);
    let store = h.shared_store();
    assert_eq!(ob.poll(&store).await.unwrap().failed, vec![letter.clone()]);
    drop(store);
    let failed = kinds(&h, "action.send_failed");
    let EventKind::ActionSendFailed(f) = &failed[0].body else {
        unreachable!()
    };
    assert!(f.error.contains("[redacted]"), "{}", f.error);
    assert!(
        f.error.contains("recipient address rejected"),
        "{}",
        f.error
    );
    drop(engine);

    // The log, every table, `room read actions`, the export bundle and the
    // web view's actions page.
    let mut texts = vec![
        h.store.dump().unwrap(),
        String::from_utf8(room_core::event::write_jsonl(&h.store.events(None).unwrap()).unwrap())
            .unwrap(),
        serde_json::to_string_pretty(
            &room_engine::export::actions_json(&h.store, &RoomId::new(ROOM)).unwrap(),
        )
        .unwrap(),
    ];
    let out = h.dir.path().join("export");
    room_engine::export::write_bundle(&h.store, &RoomId::new(ROOM), &out).unwrap();
    for entry in walk(&out) {
        texts.push(String::from_utf8_lossy(&std::fs::read(entry).unwrap()).into_owned());
    }
    texts.push(web_page(&h, &format!("/rooms/{ROOM}/actions")).await);
    assert!(
        texts.last().unwrap().contains("[redacted]"),
        "the page shows the error"
    );
    for text in &texts {
        for form in [
            PASSWORD,
            SMTP_USER,
            PLAIN_B64_NOPAD,
            LOGIN_USER_B64,
            LOGIN_PASS_B64_NOPAD,
            TO,
        ] {
            assert!(!text.contains(form), "{form} was recorded");
        }
    }
    h.assert_replay_equal();
}

/// The web view's page at `path`, as a browser would GET it.
async fn web_page(h: &Harness, path: &str) -> String {
    use tower::ServiceExt as _;
    let app = room_web::router(
        room_web::Web::open(&h.dir.path().join("room.db"), Duration::from_millis(10)).unwrap(),
    );
    let res = app
        .oneshot(
            axum::http::Request::get(path)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), axum::http::StatusCode::OK, "GET {path}");
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 24)
        .await
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

#[tokio::test]
async fn email_frequency_is_per_real_day() {
    // D35: one email per persona per real Europe/Sarajevo day. The fake
    // clock starts 2026-11-05 00:00Z (01:00 in Sarajevo).
    let h = Harness::new("outbox_frequency");
    let cfg = room_e2e::mock_config(KNOBS);
    let mut engine = start(&h, &cfg, "outbox_frequency");
    let outcomes = |h: &Harness| -> Vec<ToolOutcome> {
        events(h)
            .iter()
            .filter_map(|e| match &e.body {
                EventKind::ToolResult(r) if r.tool == "contact_user" => Some(r.outcome),
                _ => None,
            })
            .collect()
    };
    // Sim days 1 and 2, one real day: the second letter is clamped.
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    assert_eq!(outcomes(&h), [ToolOutcome::Queued, ToolOutcome::Clamped]);
    // v3.1 Task 4: the refusal names the real-world day, when it resets in
    // hours (from the injected clock), and that many room days at the
    // room's recent pace; never "tomorrow".
    let (clamp_ts, msg) = events(&h)
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ToolResult(r)
                if r.tool == "contact_user" && r.outcome == ToolOutcome::Clamped =>
            {
                Some((e.ts, r.result["message"].as_str().unwrap().to_owned()))
            }
            _ => None,
        })
        .unwrap();
    let midnight = room_core::time::Timestamp::parse_rfc3339("2026-11-05T23:00:00.000Z").unwrap();
    let hours = (midnight.unix_millis() - clamp_ts.unix_millis() + 3_599_999) / 3_600_000;
    assert!(
        msg.starts_with(
            "You can write to Mustafa once per real-world day (Europe/Sarajevo) and have already \
             written today, so this message was not queued. Your next letter can go after \
             midnight there,"
        ),
        "{msg}"
    );
    assert!(msg.contains(&format!("in about {hours} hours")), "{msg}");
    assert!(
        msg.contains("(at this room's recent pace, roughly "),
        "{msg}"
    );
    assert!(msg.contains(" of your days)"), "{msg}");
    assert!(!msg.contains("tomorrow"), "{msg}");
    // 23:00Z on 2026-11-05 is already 2026-11-06 in Sarajevo (UTC+1):
    // a new real day, though the UTC date is the same.
    let now = h.store.clock().now();
    let target = room_core::time::Timestamp::parse_rfc3339("2026-11-05T23:00:00.000Z").unwrap();
    h.clock
        .advance_millis(target.unix_millis() - now.unix_millis());
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    assert_eq!(
        outcomes(&h),
        [
            ToolOutcome::Queued,
            ToolOutcome::Clamped,
            ToolOutcome::Queued
        ]
    );
    assert_eq!(requested(&h).len(), 2);
    drop(engine);
    h.assert_replay_equal();
    h.assert_artifact(&RoomId::new(ROOM));
}

// v3.1 review fix (item 4): the room's pace is its days' own lengths; a
// stop between days (a pause, a night) does not count as day time.
#[tokio::test]
async fn letter_pace_ignores_pauses_between_days() {
    let h = Harness::new("outbox_pace");
    let cfg = room_e2e::mock_config(KNOBS);
    let mut engine = start(&h, &cfg, "outbox_pace");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    // Two hours stopped between days 1 and 2; still the same Sarajevo day.
    h.clock.advance_millis(2 * 3_600_000);
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let (clamp_ts, msg) = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ToolResult(r)
                if r.tool == "contact_user" && r.outcome == ToolOutcome::Clamped =>
            {
                Some((e.ts, r.result["message"].as_str().unwrap().to_owned()))
            }
            _ => None,
        })
        .unwrap();
    let mut spans = vec![];
    for day in [1, 2] {
        let at = |kind: &str| {
            ev.iter()
                .find(|e| e.body.name() == kind && e.day == Some(day))
                .unwrap()
                .ts
                .unix_millis()
        };
        spans.push(at("day.ended") - at("day.started"));
    }
    let per_day = spans.iter().sum::<i64>() / 2;
    let midnight = room_core::time::Timestamp::parse_rfc3339("2026-11-05T23:00:00.000Z").unwrap();
    let left = midnight.unix_millis() - clamp_ts.unix_millis();
    let days = (left + per_day / 2) / per_day;
    assert!(
        msg.contains(&format!("roughly {days} of your days")),
        "want {days}: {msg}"
    );
    h.assert_replay_equal();
}

#[tokio::test]
async fn daily_digest_once_per_real_day_when_enabled() {
    let h = Harness::new("outbox_digest");
    let cfg = room_e2e::mock_config(&format!("{KNOBS}[oversight]\nemail_daily_report = true\n"));
    assert!(cfg.knobs.oversight.email_daily_report);
    assert!(
        !room_e2e::mock_config(KNOBS)
            .knobs
            .oversight
            .email_daily_report,
        "off by default"
    );
    let mut engine = start(&h, &cfg, "action_queue");
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    let store = h.shared_store();

    // Off: never a digest.
    let off_mailer = Arc::new(FakeMailer::new());
    let off = outbox(&h, &off_mailer);
    // On, but the real day (2026-11-05, Sarajevo) has not turned yet.
    let mailer = Arc::new(FakeMailer::new());
    let on = outbox(&h, &mailer).with_daily_digest(true);
    assert_eq!(on.poll(&store).await.unwrap().digest, None);
    assert!(mailer.sent().is_empty());

    // The next Sarajevo day: one digest of both of yesterday's reports.
    let now = h.store.clock().now();
    let target = room_core::time::Timestamp::parse_rfc3339("2026-11-06T08:00:00.000Z").unwrap();
    h.clock
        .advance_millis(target.unix_millis() - now.unix_millis());
    assert!(off.poll(&store).await.unwrap().digest.is_none());
    assert!(off_mailer.sent().is_empty(), "digest sent while off");
    assert_eq!(
        on.poll(&store).await.unwrap().digest.as_deref(),
        Some("2026-11-05")
    );
    assert_eq!(on.poll(&store).await.unwrap().digest, None, "sent twice");
    // A restarted service does not send it again either.
    let again = Arc::new(FakeMailer::new());
    let restarted = outbox(&h, &again).with_daily_digest(true);
    assert_eq!(restarted.poll(&store).await.unwrap().digest, None);
    assert!(again.sent().is_empty());

    let sent = mailer.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, TO);
    assert!(
        sent[0].subject.contains("2026-11-05"),
        "{}",
        sent[0].subject
    );
    for report in [
        format!("# Day 1 report: {ROOM}"),
        format!("# Day 2 report: {ROOM}"),
    ] {
        assert!(sent[0].body.contains(&report), "digest lacks {report}");
    }
    assert_eq!(kinds(&h, "digest.send_started").len(), 1);
    assert_eq!(kinds(&h, "digest.sent").len(), 1);
    drop(engine);
    h.assert_replay_equal();
    h.assert_db_artifact();
}
