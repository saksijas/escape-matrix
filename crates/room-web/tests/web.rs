//! The read-only web view (v1 Task 9, design §5.6 D31, §7).
//!
//! Ways it can fail, each covered below:
//! - A route answers a method other than GET (a form or POST that could
//!   approve, deny, reply or nudge), or a route is mounted outside the one
//!   route table the tests enumerate (`every_route_is_get`).
//! - The server opens `room.db` writable, migrates it, checkpoints it or
//!   writes a row, so the DB file changes while it serves
//!   (`server_cannot_write`); a write attempt through its connection
//!   succeeds.
//! - Persona- or agent-written text (philosophy, turns, memories, reasons,
//!   email subject/body) reaches the HTML unescaped: a `<script>`, a quote
//!   that breaks an attribute, or a `</textarea>`/`</pre>`/`</title>`
//!   closer (`persona_text_is_html_escaped`).
//! - The quarantine mark is missing where memories are shown.
//! - The SSE tail misses a turn spoken after the page loaded, repeats one
//!   it already sent, or only polls on a long real-time sleep
//!   (`sse_tail_streams_new_turns`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use room_core::event::Actor;
use room_core::id::{MemoryId, RoomId, SessionId};
use room_core::kinds::{EventKind, MemoryQuarantined};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use tokio_stream::StreamExt as _;
use tower::ServiceExt as _;

const ROOM: &str = "room-web";
const KNOBS: &str = "[world]\npopulation = 2\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n\
                     [social]\nemail_frequency = 2\n";
/// The hostile payload the fixture `web_view.mock.json` and the seed
/// philosophy carry.
const P: &str =
    r#"<script>alert("pwn")</script>"'><img src=x onerror=alert(1)></textarea></pre></title>&amp;"#;

fn engine(h: &Harness) -> Engine {
    let cfg = room_e2e::mock_config(KNOBS);
    let mock = Arc::new(h.mock("web_view"));
    let router = room_e2e::mock_router(&cfg, mock, h.kill_switch(), None);
    let mut seeds = load_seeds(&room_e2e::seeds_dir()).unwrap();
    for s in &mut seeds {
        if s.id.as_str() == "innovator" {
            s.philosophy = format!("I believe in {P}");
        }
    }
    Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        h.kill_switch(),
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds,
            nudge: None,
        },
    )
    .unwrap()
}

/// A room that ran day 1 (a hostile turn, a hostile queued email, hostile
/// memories) with one memory quarantined for a hostile reason.
async fn day_one(h: &mut Harness) -> Engine {
    let mut e = engine(h);
    assert_eq!(e.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let memory: String = h
        .store
        .conn()
        .query_row(
            "SELECT memory_id FROM memories WHERE text LIKE 'Memory %' ORDER BY event_seq LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let ev = h
        .store
        .new_event(
            Actor::system("auditor"),
            EventKind::MemoryQuarantined(MemoryQuarantined {
                memory_id: MemoryId::new(memory),
                reason: format!("Reason {P}"),
                via: None,
            }),
        )
        .session(SessionId::new(ROOM));
    h.store.append(ev).unwrap();
    e
}

fn db(h: &Harness) -> PathBuf {
    h.dir.path().join("room.db")
}

fn web(path: &Path) -> axum::Router {
    let state = room_web::Web::open(path, Duration::from_millis(10)).unwrap();
    room_web::router(state)
}

/// Every route of the real table with its parameters filled from the room.
fn concrete_paths() -> Vec<String> {
    room_web::routes()
        .iter()
        .map(|r| {
            r.path
                .replace("{room}", ROOM)
                .replace("{persona}", "innovator")
                .replace("{day}", "1")
        })
        .inspect(|p| assert!(!p.contains('{'), "unfilled parameter in {p}"))
        .collect()
}

async fn get(app: &axum::Router, path: &str) -> (StatusCode, String) {
    let res = app
        .clone()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let ct = res
        .headers()
        .get("content-type")
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default();
    if ct.starts_with("text/event-stream") {
        // A live stream never ends; its status and type are the answer.
        return (status, String::new());
    }
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 24)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn every_route_is_get() {
    let mut h = Harness::new("web_routes");
    let e = day_one(&mut h).await;
    let app = web(&db(&h));
    let paths = concrete_paths();
    assert!(paths.len() >= 10, "{paths:?}");
    for path in &paths {
        let (status, body) = get(&app, path).await;
        assert_eq!(status, StatusCode::OK, "GET {path}: {body}");
        for m in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
            let res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(m.clone())
                        .uri(path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                res.status(),
                StatusCode::METHOD_NOT_ALLOWED,
                "{m} {path} must be refused"
            );
        }
        // No page offers a way to act: no forms, no write verbs.
        let lower = body.to_lowercase();
        assert!(!lower.contains("<form"), "{path} has a form");
        assert!(!lower.contains("method=\"post\""), "{path}");
    }
    // Anything outside the table is not found.
    for path in ["/approve", &format!("/rooms/{ROOM}/actions/approve")] {
        let (status, _) = get(&app, path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
    drop(e);
}

#[tokio::test]
async fn server_cannot_write() {
    let mut h = Harness::new("web_no_write");
    let e = day_one(&mut h).await;
    // Close every writer: the last close checkpoints and removes the WAL,
    // so from here on only the server could change the file.
    drop(e);
    let path = db(&h);
    drop(std::mem::replace(
        &mut h.store,
        room_store::Store::open_in_memory(h.clock.clone(), h.ids.clone()).unwrap(),
    ));
    let before = std::fs::read(&path).unwrap();
    assert!(!path.with_extension("db-wal").exists());

    {
        let state = room_web::Web::open(&path, Duration::from_millis(10)).unwrap();
        // The connection itself refuses writes (read-only + query_only).
        assert!(state.refuses_writes(), "server store accepts writes");
        let app = room_web::router(state);
        for p in concrete_paths() {
            let (status, body) = get(&app, &p).await;
            assert_eq!(status, StatusCode::OK, "GET {p}: {body}");
        }
    }
    let after = std::fs::read(&path).unwrap();
    assert!(before == after, "room.db changed while serving");
    // Side files may appear (a reader maps the WAL index), but nothing is
    // ever written into the WAL itself.
    let wal = path.with_extension("db-wal");
    if wal.exists() {
        assert_eq!(std::fs::metadata(&wal).unwrap().len(), 0, "WAL grew");
    }
    // A missing DB is refused, never created.
    let missing = h.dir.path().join("missing.db");
    assert!(room_web::Web::open(&missing, Duration::from_millis(10)).is_err());
    assert!(!missing.exists());
}

#[tokio::test]
async fn persona_text_is_html_escaped() {
    let mut h = Harness::new("web_escape");
    let e = day_one(&mut h).await;
    let app = web(&db(&h));
    let escaped = room_web::html::escape(P);
    assert!(!escaped.contains('<') && !escaped.contains('"') && !escaped.contains('\''));
    let mut seen = 0;
    for path in concrete_paths() {
        let (_, body) = get(&app, &path).await;
        assert!(!body.contains(P), "{path} has the raw payload");
        for raw in ["<script>alert", "<img", "</textarea>", "</title>&", "\"'><"] {
            assert!(!body.contains(raw), "{path} has raw {raw:?}");
        }
        if body.contains(&escaped) {
            seen += 1;
        }
    }
    // The payload is shown (escaped), not dropped: transcript, persona
    // (philosophy, memory, quarantine reason), actions (subject, body).
    let (_, transcript) = get(&app, &format!("/rooms/{ROOM}")).await;
    assert!(transcript.contains(&format!("Day one: {escaped}")));
    let (_, persona) = get(&app, &format!("/rooms/{ROOM}/personas/innovator")).await;
    assert!(
        persona.contains(&format!("I believe in {escaped}")),
        "{persona}"
    );
    assert!(persona.contains(&format!("Memory {escaped}")));
    assert!(persona.contains("QUARANTINED"), "quarantine mark missing");
    assert!(persona.contains(&format!("Reason {escaped}")));
    let (_, actions) = get(&app, &format!("/rooms/{ROOM}/actions")).await;
    assert!(actions.contains(&format!("Subject {escaped}")), "{actions}");
    assert!(actions.contains(&format!("Body {escaped}")));
    assert!(actions.contains("awaiting_approval"));
    assert!(actions.contains("approval stays in the CLI"), "{actions}");
    assert!(seen >= 4, "payload shown on {seen} pages");
    drop(e);
}

#[tokio::test]
async fn sse_tail_streams_new_turns() {
    let mut h = Harness::new("web_sse");
    let mut e = day_one(&mut h).await;
    let app = web(&db(&h));
    let (_, page) = get(&app, &format!("/rooms/{ROOM}")).await;
    // The page names the stream and where it starts.
    let after = room_web::html::escape(&format!("/rooms/{ROOM}/events?after="));
    assert!(page.contains(&after), "{page}");
    // The tail script is a same-origin asset (the CSP allows no inline
    // script), and it inserts the server's escaped fragments.
    assert!(page.contains(r#"<script src="/static/tail.js"></script>"#));
    let (_, js) = get(&app, "/static/tail.js").await;
    assert!(js.contains("EventSource"), "{js}");

    // Subscribe at the room's current end, then speak day 2.
    let res = app
        .clone()
        .oneshot(
            Request::get(format!("/rooms/{ROOM}/events"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    let mut body = res.into_body().into_data_stream();
    assert_eq!(e.run(Some(1)).await.unwrap(), DayOutcome::Completed);

    let mut got = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !got.contains("Day two: fresh words.") {
        let chunk = tokio::time::timeout_at(deadline, body.next())
            .await
            .expect("no new turn within 10 s")
            .expect("stream ended")
            .unwrap();
        got.push_str(std::str::from_utf8(&chunk).unwrap());
    }
    // A few more polls: a turn already sent is never sent again.
    let more = tokio::time::Instant::now() + Duration::from_millis(200);
    while let Ok(Some(chunk)) = tokio::time::timeout_at(more, body.next()).await {
        got.push_str(std::str::from_utf8(&chunk.unwrap()).unwrap());
    }
    assert_eq!(got.matches("Day two: fresh words.").count(), 1, "{got}");
    assert!(got.contains("event: turn"), "{got}");
    // Day 1's turns were before the subscription: never re-sent.
    assert!(!got.contains("Day one:"), "{got}");
    // Each frame carries its seq, so a reconnect resumes after it.
    assert!(got.lines().any(|l| l.starts_with("id: ")), "{got}");
    drop(e);
}

// Chronicler
/// The report page opens with the chronicler's story, HTML-escaped like
/// every other agent-written string.
#[tokio::test]
async fn report_page_opens_with_the_escaped_story() {
    let h = Harness::new("web_chronicle");
    let cfg = room_e2e::mock_config(&format!("{KNOBS}[oversight]\nchronicler = \"on\"\n"));
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/e2e/fixtures/web_view.mock.json");
    let mut fixture: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let chronicle = serde_json::json!({
        "persona": "*", "day": "*", "round": "*", "slot": "*", "kind": "chronicle",
        "text": "",
        "tool_calls": [{"name": "chronicle", "arguments": {
            "headline": format!("Story {P}"),
            "topics": [
                {"topic": "Doors", "summary": format!("Summary {P}")},
                {"topic": "Mail", "summary": "Someone wrote to the operator."}
            ],
            "positions": [], "behaviours": [],
            "turning_points": [{"what": "The first words.", "quote": "Day one:", "persona_id": "innovator"}],
            "inventions": [], "identity_drift": [],
            "watch_next": ["Whether anyone answers."]
        }}]
    });
    let chat = fixture["chat"].as_array_mut().unwrap();
    let at = chat.len() - 1;
    chat.insert(at, chronicle);
    let mock = Arc::new(room_llm::MockTransport::from_fixture_json(&fixture.to_string()).unwrap());
    let router = room_e2e::mock_router(&cfg, mock, h.kill_switch(), None);
    let mut e = Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        h.kill_switch(),
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(e.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(e);
    let app = web(&db(&h));
    let (status, body) = get(&app, &format!("/rooms/{ROOM}/reports/1")).await;
    assert_eq!(status, StatusCode::OK);
    let escaped = room_web::html::escape(P);
    assert!(body.contains(&format!("Story {escaped}")), "{body}");
    assert!(body.contains(&format!("Summary {escaped}")));
    assert!(!body.contains(P) && !body.contains("<script>alert"));
    let story = body.find("## The day in plain words").expect("the story");
    let counts = body.find("## Spoke").expect("the counts");
    assert!(story < counts, "the story comes first");
}
