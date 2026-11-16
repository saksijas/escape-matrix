//! The read-only web view of `room.db` (v1 Task 9; design §5.6 D31, §7).
//!
//! `room serve` mounts [`router`]: server-rendered HTML pages and one SSE
//! stream (the transcript's live tail), bound to `127.0.0.1` by default
//! and reached through an SSH tunnel (`docs/deploy.md`). There is no auth:
//! loopback is the boundary, as Mustafa settled (§7).
//!
//! Read-only is structural, in three layers:
//! - every route of [`routes`] (the one table [`router`] is built from) is
//!   mounted with `axum::routing::get`, so any other method gets 405; no
//!   page has a form, and the CSP says `form-action 'none'`;
//! - the store is [`Store::open_read_only`] (SQLite read-only flag plus
//!   `PRAGMA query_only`), and this crate only ever holds it as `&Store`,
//!   so no `&mut self` write method (append, decide) is reachable;
//! - nothing here reads `room.toml`'s `[smtp]`/`[contact]` or any env
//!   value: pages show what the log holds, which never has a secret.
//!
//! All persona- and agent-written text goes through [`html::escape`]
//! ([`html::Html`] only takes `&'static str` markup raw).

pub mod html;
mod pages;

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{Query, RawPathParams, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use room_core::id::{IdGen, RoomId, UlidGen};
use room_core::time::{Clock, SystemClock};
use room_store::Store;
use tokio_stream::wrappers::ReceiverStream;

use crate::html::Html;

/// Where `room serve` listens unless `--bind` says otherwise.
pub const DEFAULT_BIND: &str = "127.0.0.1:8737";

/// How often the SSE tail polls the log in `room serve`.
pub const POLL: Duration = Duration::from_millis(1000);

/// The warning `room serve` prints for a bind that is not loopback
/// (`None` for loopback).
pub fn bind_warning(addr: &SocketAddr) -> Option<String> {
    (!addr.ip().is_loopback()).then(|| {
        format!(
            "warning: {addr} is not loopback; the web view has no auth and is meant \
             for 127.0.0.1 behind an SSH tunnel (docs/deploy.md)"
        )
    })
}

/// The store, reachable only as `&Store`.
struct ReadOnly(Store);

impl ReadOnly {
    fn get(&self) -> &Store {
        &self.0
    }
}

/// The server's state: one read-only connection and the tail's poll
/// interval.
#[derive(Clone)]
pub struct Web {
    store: Arc<Mutex<ReadOnly>>,
    poll: Duration,
}

impl Web {
    /// Opens `db` read-only. A missing file is refused, never created.
    pub fn open(db: &Path, poll: Duration) -> Result<Self, String> {
        if !db.is_file() {
            return Err(format!(
                "no room database at {} (paths.db); `room start` creates it",
                db.display()
            ));
        }
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let ids: Arc<dyn IdGen> = Arc::new(UlidGen::new(clock.clone()));
        let store = Store::open_read_only(db, clock, ids)
            .map_err(|e| format!("open {} read-only: {e}", db.display()))?;
        Ok(Self {
            store: Arc::new(Mutex::new(ReadOnly(store))),
            poll,
        })
    }

    // v2.2 Task 5 (G16)
    /// Attaches the trait library (`paths.traits`), so the lineage and
    /// persona pages show atom texts and sources and the report its
    /// `## Traits` section. Read once, like the store; never written.
    pub fn with_traits(self, lib: Option<Arc<room_core::traits::TraitLibrary>>) -> Self {
        {
            let mut guard = self.store.lock().unwrap_or_else(|e| e.into_inner());
            guard.0.set_traits(lib);
        }
        self
    }

    /// True when the connection refuses every write.
    pub fn refuses_writes(&self) -> bool {
        let guard = self.store.lock().unwrap_or_else(|e| e.into_inner());
        guard.get().refuses_writes()
    }

    /// Runs `f` against the store on a blocking thread.
    async fn read<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Store) -> Result<T, WebError> + Send + 'static,
    ) -> Result<T, WebError> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            let guard = store.lock().unwrap_or_else(|e| e.into_inner());
            f(guard.get())
        })
        .await
        .map_err(|e| WebError::Internal(e.to_string()))?
    }
}

/// Path parameters by name.
pub type Params = BTreeMap<String, String>;
/// A page: the store and the path parameters to escaped HTML.
pub type PageFn = fn(&Store, &Params) -> Result<Html, WebError>;

#[derive(Clone, Copy)]
pub enum Handler {
    Page(PageFn),
    /// The transcript's SSE tail.
    Tail,
    /// A fixed same-origin asset (the CSP allows no inline script/style).
    Asset {
        body: &'static str,
        mime: &'static str,
    },
}

/// One mounted route. Every route is GET.
#[derive(Clone, Copy)]
pub struct Route {
    pub path: &'static str,
    pub handler: Handler,
}

static ROUTES: [Route; 17] = [
    // v4 Task 7: 17
    page("/", pages::rooms),
    page("/rooms/{room}", pages::transcript),
    Route {
        path: "/rooms/{room}/events",
        handler: Handler::Tail,
    },
    page("/rooms/{room}/lineage", pages::lineage),
    page("/rooms/{room}/personas/{persona}", pages::persona),
    page("/rooms/{room}/rules", pages::rules),
    page("/rooms/{room}/escapes", pages::escapes),
    page("/rooms/{room}/actions", pages::actions),
    page("/rooms/{room}/commons", pages::commons),
    page("/rooms/{room}/reports", pages::reports),
    page("/rooms/{room}/reports/{day}", pages::report),
    page("/rooms/{room}/costs", pages::costs),
    page("/spend", pages::spend),
    page("/world", pages::world),                // v3 Task 11
    page("/rooms/{room}/boards", pages::boards), // v4 Task 7
    Route {
        path: "/static/tail.js",
        handler: Handler::Asset {
            body: pages::TAIL_JS,
            mime: "text/javascript; charset=utf-8",
        },
    },
    Route {
        path: "/static/style.css",
        handler: Handler::Asset {
            body: pages::STYLE_CSS,
            mime: "text/css; charset=utf-8",
        },
    },
];

const fn page(path: &'static str, f: PageFn) -> Route {
    Route {
        path,
        handler: Handler::Page(f),
    }
}

/// Every route [`router`] mounts, in mount order.
pub fn routes() -> &'static [Route] {
    &ROUTES
}

/// The web view: exactly [`routes`], each with `get` only.
pub fn router(web: Web) -> Router {
    let mut r = Router::new();
    for route in routes() {
        let method = match route.handler {
            Handler::Page(f) => get(move |State(w): State<Web>, p: RawPathParams| page_of(w, f, p)),
            Handler::Tail => get(tail),
            Handler::Asset { body, mime } => get(move || async move {
                secure(([(header::CONTENT_TYPE, mime)], body).into_response())
            }),
        };
        r = r.route(route.path, method);
    }
    r.with_state(web)
}

/// Serves [`router`] on `listener` until the process ends.
pub async fn serve(listener: tokio::net::TcpListener, web: Web) -> std::io::Result<()> {
    axum::serve(listener, router(web)).await
}

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
                   img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

fn secure(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn params(p: &RawPathParams) -> Params {
    p.iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

async fn page_of(w: Web, f: PageFn, p: RawPathParams) -> Response {
    let params = params(&p);
    let res = match w.read(move |s| f(s, &params)).await {
        Ok(h) => axum::response::Html(h.into_string()).into_response(),
        Err(e) => e.into_response(),
    };
    secure(res)
}

/// `GET /rooms/{room}/events[?after=<seq>]`: every turn the room speaks
/// after `after` (or `Last-Event-ID`, or, by default, the room's last
/// event when the stream opens), as `event: turn` frames whose `id` is the
/// turn's seq and whose data is the escaped HTML fragment the transcript
/// page shows. Before the stream's first turn and before each turn on a
/// new day comes an `event: day` frame (no `id`) holding that day's empty
/// `<details>` section. Polls [`Store::events_after`] every `poll`.
async fn tail(
    State(w): State<Web>,
    p: RawPathParams,
    Query(q): Query<BTreeMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let room = RoomId::new(params(&p).get("room").cloned().unwrap_or_default());
    let hint = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .or_else(|| q.get("after").and_then(|a| a.parse::<u64>().ok()));
    let r = room.clone();
    let start = w
        .read(move |s| {
            pages::known_room(s, &r)?;
            match hint {
                Some(h) => Ok(h),
                None => Ok(s.room_last_seq(&r)?),
            }
        })
        .await;
    let start = match start {
        Ok(s) => s,
        Err(e) => return secure(e.into_response()),
    };
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<SseEvent, Infallible>>(64);
    tokio::spawn(async move {
        let mut after = start;
        // The day of the last turn this stream sent; a turn on another day
        // (including the stream's first turn) is preceded by a `day` frame.
        let mut day: Option<String> = None;
        let mut tick = tokio::time::interval(w.poll);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if tx.is_closed() {
                return;
            }
            let r = room.clone();
            let mut d = day.clone();
            let frames = w
                .read(move |s| {
                    let t = room_engine::export::transcript_after(s, &r, after)?;
                    let mut frames = vec![];
                    for turn in &t.turns {
                        let this = pages::day_of(turn);
                        if d.as_deref() != Some(this.as_str()) {
                            frames.push(Frame::Day(pages::day_section(&this).into_string()));
                            d = Some(this);
                        }
                        let seq = turn["seq"].as_u64().unwrap_or_default();
                        frames.push(Frame::Turn(seq, pages::turn_html(&r, turn).into_string()));
                    }
                    Ok((frames, t.last_seq, d))
                })
                .await;
            match frames {
                Ok((frames, last, d)) => {
                    for frame in frames {
                        let ev = match frame {
                            Frame::Day(data) => SseEvent::default().event("day").data(data),
                            Frame::Turn(seq, data) => SseEvent::default()
                                .event("turn")
                                .id(seq.to_string())
                                .data(data),
                        };
                        if tx.send(Ok(ev)).await.is_err() {
                            return;
                        }
                    }
                    after = last;
                    day = d;
                }
                Err(e) => {
                    let ev = SseEvent::default()
                        .event("error")
                        .data(html::escape(&e.to_string()));
                    let _ = tx.send(Ok(ev)).await;
                    return;
                }
            }
        }
    });
    secure(
        Sse::new(ReceiverStream::new(rx))
            .keep_alive(KeepAlive::default())
            .into_response(),
    )
}

/// One SSE frame of the tail: a day's (empty, open) section, sent before
/// the first turn of the stream and of each new day, or a turn (its `id`
/// is the seq, so a reconnect resumes after it).
enum Frame {
    Day(String),
    Turn(u64, String),
}

#[derive(Debug)]
pub enum WebError {
    NotFound(String),
    Internal(String),
}

impl std::fmt::Display for WebError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WebError::NotFound(m) => write!(f, "not found: {m}"),
            WebError::Internal(m) => write!(f, "error: {m}"),
        }
    }
}

impl From<room_store::StoreError> for WebError {
    fn from(e: room_store::StoreError) -> Self {
        WebError::Internal(e.to_string())
    }
}

impl From<room_engine::engine::EngineError> for WebError {
    fn from(e: room_engine::engine::EngineError) -> Self {
        WebError::Internal(e.to_string())
    }
}

impl IntoResponse for WebError {
    fn into_response(self) -> Response {
        let status = match self {
            WebError::NotFound(_) => StatusCode::NOT_FOUND,
            WebError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let page = pages::layout("Error", None, {
            let mut h = Html::new();
            w!(h; "<p>", self.to_string(), "</p>");
            h
        });
        (status, axum::response::Html(page.into_string())).into_response()
    }
}
