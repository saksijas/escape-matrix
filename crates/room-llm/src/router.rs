//! The router: outer hard caps, recording and pricing for every model call
//! (spec §13, §15.2 rule 2; plan Decisions 7, 13).
//!
//! Caps come from `room.toml` at construction and have no setter: agent
//! code cannot raise them.

use std::collections::BTreeMap;
use std::sync::Arc;

use room_core::config::{Caps, ModelRef};
use room_core::event::{Actor, Cost};
use room_core::id::{EventId, GroupId, PersonaId, SessionId, TurnId, prefix};
use room_core::json::{Embedding, Finite};
use room_core::kinds::{
    BudgetClamped, BudgetCounter, BudgetScope, CallOutcome, EventKind, KillPulled, ModelPurpose,
    ModelRequest, ModelResponse,
};
use room_store::{Store, StoreError};
use room_tools::KillSwitch;

use room_core::time::Clock as _;

use crate::adapter::{Adapter, AdapterError};
use crate::http::{CallKey, CallKind, HttpRequest, HttpTransport, redact};
use crate::price::{Price, PriceTable};
use crate::secrets::ApiKey;
use crate::types::{ChatRequest, ChatResponse, Usage};

const DAY_MS: i64 = 24 * 3600 * 1000;
// Final review I1 (ruling D39): retrying transient provider failures.
/// The first backoff wait; each later one doubles.
pub const FIRST_WAIT_MS: i64 = 2_000;
/// The ceiling on one wait, `Retry-After` included.
pub const MAX_WAIT_MS: i64 = 120_000;
/// The most the waits of one call may add up to (~10 minutes); past it
/// the call fails with the provider's last error.
pub const RETRY_WINDOW_MS: i64 = 600_000;
const WEEK_MS: i64 = 7 * DAY_MS;
/// Conservative bytes-per-token for the pre-call estimate.
const BYTES_PER_TOKEN: u64 = 3;

#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddingRoute {
    pub provider: String,
    pub model: String,
    pub dimensions: u32,
}

#[derive(Debug, Clone)]
pub struct RouterConfig {
    pub caps: Caps,
    /// Role (`moderator`, `persona`, …) → model.
    pub roles: BTreeMap<String, ModelRef>,
    pub embeddings: Option<EmbeddingRoute>,
    /// retarget Task 3: `world.cost_pressure_usd_per_day`, the daily soft
    /// cap, over the same rolling 24 h window as `caps.usd_per_day` (the
    /// hard ceiling). It clamps as `BudgetScope::DaySoft`; the ceiling as
    /// `BudgetScope::Day`.
    pub day_soft_cap_usd: Option<f64>,
    /// retarget Task 3: checked before the caps on every attempt.
    pub kill: Arc<KillSwitch>,
}

pub struct Backend {
    pub adapter: Arc<dyn Adapter>,
    pub transport: Arc<dyn HttpTransport>,
    pub base_url: String,
    pub key: Option<ApiKey>,
}

/// Who is calling, for the envelope and the mock fixture key
/// `(persona, day, round, slot, kind)`. `day` and `round` also go in the
/// envelope of every event the call writes.
#[derive(Debug, Clone)]
pub struct CallContext {
    pub actor: Actor,
    pub session_id: Option<SessionId>,
    pub group_id: Option<GroupId>,
    pub turn_id: Option<TurnId>,
    pub caused_by: Option<EventId>,
    pub persona: Option<PersonaId>,
    pub day: u32,
    pub round: u32,
    /// Position within the round.
    pub slot: u32,
    pub kind: CallKind,
}

#[derive(Debug, thiserror::Error)]
pub enum RouterError {
    #[error("no model configured for role {0}")]
    UnknownRole(String),
    #[error("no backend for provider {0}")]
    UnknownProvider(String),
    #[error("no price for {provider}/{model}; refusing an uncapped call")]
    NoPrice { provider: String, model: String },
    #[error("{0}")]
    Adapter(#[from] AdapterError),
    /// A hard cap would be exceeded; `budget.clamped` was recorded and the
    /// group must pause.
    #[error("hard cap reached: {scope:?} {counter:?}")]
    Clamped {
        scope: BudgetScope,
        counter: BudgetCounter,
        // v0 Task 14 (ruling D22): the clamped call's pre-call estimate, so
        // a waiting process can ask [`Router::cap_room`] when it fits.
        est_usd: f64,
        est_tokens: u64,
    },
    #[error("provider returned HTTP {status}")]
    Http { status: u16 },
    #[error("{0}")]
    Transport(String),
    #[error("response malformed after retry: {0}")]
    Malformed(String),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("cost is not finite")]
    Cost,
    /// retarget Task 3: the kill file exists; `kill.pulled` was recorded
    /// and nothing was sent.
    #[error("kill switch pulled")]
    Killed,
    /// retarget Task 3: `Router::from_config` could not build a backend.
    /// Names env vars and paths, never key values.
    #[error("router config: {0}")]
    Config(String),
}

#[derive(Debug, Clone)]
pub struct ChatOutcome {
    pub response: ChatResponse,
    pub request_event: EventId,
    pub response_event: EventId,
}

#[derive(Debug, Clone)]
pub struct EmbedOutcome {
    pub embeddings: Vec<Embedding>,
    pub request_event: EventId,
    pub response_event: EventId,
}

pub struct Router {
    cfg: RouterConfig,
    prices: PriceTable,
    backends: BTreeMap<String, Backend>,
}

struct Route<'a> {
    provider: &'a str,
    model: &'a str,
    price: &'a Price,
    backend: &'a Backend,
}

impl Router {
    pub fn new(cfg: RouterConfig, prices: PriceTable, backends: BTreeMap<String, Backend>) -> Self {
        Self {
            cfg,
            prices,
            backends,
        }
    }

    pub fn caps(&self) -> &Caps {
        &self.cfg.caps
    }

    fn route<'a>(&'a self, provider: &'a str, model: &'a str) -> Result<Route<'a>, RouterError> {
        let price = self
            .prices
            .get(provider, model)
            .ok_or_else(|| RouterError::NoPrice {
                provider: provider.to_owned(),
                model: model.to_owned(),
            })?;
        let backend = self
            .backends
            .get(provider)
            .ok_or_else(|| RouterError::UnknownProvider(provider.to_owned()))?;
        Ok(Route {
            provider,
            model,
            price,
            backend,
        })
    }

    pub async fn chat(
        &self,
        store: &mut Store,
        ctx: &CallContext,
        role: &str,
        mut req: ChatRequest,
    ) -> Result<ChatOutcome, RouterError> {
        let m = self
            .cfg
            .roles
            .get(role)
            .ok_or_else(|| RouterError::UnknownRole(role.to_owned()))?;
        let route = self.route(&m.provider, &m.model)?;
        req.max_tokens = req.max_tokens.min(self.cfg.caps.max_tokens_per_call);
        let http = route.backend.adapter.chat_request(
            &route.backend.base_url,
            route.backend.key.as_ref(),
            route.model,
            &req,
        )?;
        let estimate = Usage {
            input_tokens: body_tokens(&http),
            cached_tokens: 0,
            output_tokens: u64::from(req.max_tokens),
        };
        let adapter = route.backend.adapter.clone();
        let (response, request_event, response_event) = self
            .run(
                store,
                ctx,
                ModelPurpose::Chat,
                &route,
                http,
                estimate,
                |body| {
                    let r = adapter.parse_chat(body)?;
                    let usage = r.usage;
                    Ok((r, usage))
                },
            )
            .await?;
        Ok(ChatOutcome {
            response,
            request_event,
            response_event,
        })
    }

    pub async fn embed(
        &self,
        store: &mut Store,
        ctx: &CallContext,
        texts: &[String],
    ) -> Result<EmbedOutcome, RouterError> {
        let e = self
            .cfg
            .embeddings
            .as_ref()
            .ok_or_else(|| RouterError::UnknownRole("embeddings".into()))?;
        let route = self.route(&e.provider, &e.model)?;
        let http = route.backend.adapter.embed_request(
            &route.backend.base_url,
            route.backend.key.as_ref(),
            route.model,
            texts,
            Some(e.dimensions),
        )?;
        let estimate = Usage {
            input_tokens: body_tokens(&http),
            cached_tokens: 0,
            output_tokens: 0,
        };
        let adapter = route.backend.adapter.clone();
        let model = route.model.to_owned();
        let expected = texts.len();
        let (embeddings, request_event, response_event) = self
            .run(
                store,
                ctx,
                ModelPurpose::Embedding,
                &route,
                http,
                estimate,
                |body| {
                    let (vectors, usage) = adapter.parse_embeddings(body)?;
                    if vectors.len() != expected {
                        return Err(AdapterError::Malformed(format!(
                            "{} embeddings for {expected} inputs",
                            vectors.len()
                        )));
                    }
                    let embeddings = vectors
                        .into_iter()
                        .map(|v| Embedding::new(model.clone(), v))
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|e| AdapterError::Malformed(e.to_string()))?;
                    Ok((embeddings, usage))
                },
            )
            .await?;
        Ok(EmbedOutcome {
            embeddings,
            request_event,
            response_event,
        })
    }

    /// Every attempt re-runs the kill check and the cap check, then is
    /// recorded as a request/response pair (a failed one at its pre-call
    /// estimate). A malformed body is retried once. Final review I1
    /// (ruling D39): a transient failure (HTTP 408, 425, 429, 5xx, or a
    /// transport error) is retried with exponential backoff
    /// ([`backoff_ms`]: 2 s, 4 s, 8 s … at most [`MAX_WAIT_MS`] per wait,
    /// or the provider's `Retry-After` when longer, D42) while the waits
    /// add up to at most [`RETRY_WINDOW_MS`]; then the last error returns.
    /// Waits use the injected clock: real time on a real clock (in slices,
    /// so a pulled kill switch is seen within a second), an instant
    /// [`Clock::skip_millis`] on a fake one. Any other 4xx returns at once.
    #[allow(clippy::too_many_arguments)]
    async fn run<T>(
        &self,
        store: &mut Store,
        ctx: &CallContext,
        purpose: ModelPurpose,
        route: &Route<'_>,
        http: HttpRequest,
        estimate: Usage,
        parse: impl Fn(&str) -> Result<(T, Usage), AdapterError>,
    ) -> Result<(T, EventId, EventId), RouterError> {
        let secrets: Vec<&str> = route.backend.key.iter().map(ApiKey::expose).collect();
        let headers = redact(&http.headers, &secrets);
        let key = CallKey {
            persona: ctx.persona.as_ref().map(|p| p.as_str().to_owned()),
            day: ctx.day,
            round: ctx.round,
            slot: ctx.slot,
            kind: ctx.kind,
        };
        let scrub = |s: &str| scrub(s, &secrets);
        let mut malformed_retried = false;
        let mut transient_retries: u32 = 0;
        let mut waited_ms: i64 = 0;
        loop {
            self.check_kill(store, ctx)?; // retarget Task 3
            let est_usd = route.price.usd(&estimate).map_err(|_| RouterError::Cost)?;
            self.check_caps(store, ctx, est_usd, estimate)?;

            let call_id = store.ids().next_id(prefix::CALL);
            let request = store.append(self.envelope(
                store,
                ctx,
                EventKind::ModelRequest(ModelRequest {
                    call_id: call_id.clone(),
                    purpose,
                    provider: route.provider.to_owned(),
                    model: route.model.to_owned(),
                    url: http.url.clone(),
                    headers: headers.clone(),
                    body: http.body.clone(),
                }),
                ctx.caused_by.clone(),
            ))?;
            let before = store.clock().now();
            let sent = route.backend.transport.send(&key, &http).await;
            let latency_ms =
                u64::try_from(store.clock().now().unix_millis() - before.unix_millis())
                    .unwrap_or(0);

            // A provider that echoes the key back (body or error) must not
            // put it in the log: scrub every recorded string.
            let (outcome, status, raw, parsed) = match &sent {
                Err(_) => (CallOutcome::TransportError, None, String::new(), None),
                Ok(r) if r.status >= 400 => {
                    (CallOutcome::HttpError, Some(r.status), scrub(&r.body), None)
                }
                Ok(r) => match parse(&r.body) {
                    Ok(v) => (CallOutcome::Ok, Some(r.status), scrub(&r.body), Some(Ok(v))),
                    Err(e) => (
                        CallOutcome::Malformed,
                        Some(r.status),
                        scrub(&r.body),
                        Some(Err(scrub(&e.to_string()))),
                    ),
                },
            };
            let error = match (&sent, &parsed) {
                (Err(e), _) => Some(scrub(&e.0)),
                (_, Some(Err(e))) => Some(e.clone()),
                (Ok(r), None) => Some(match r.retry_after {
                    Some(s) => format!("HTTP {} (retry after {s} s)", r.status),
                    None => format!("HTTP {}", r.status),
                }),
                _ => None,
            };
            // Reported usage when the body parsed; otherwise the pre-call
            // estimate, flagged, so the caps still count a call the
            // provider may have billed (retarget Task 3).
            let (usage, estimated) = match &parsed {
                Some(Ok((_, u))) => (*u, false),
                _ => (estimate, true),
            };
            let cost = Some(Cost {
                input_tokens: usage.input_tokens,
                cached_tokens: usage.cached_tokens,
                output_tokens: usage.output_tokens,
                usd: route.price.usd(&usage).map_err(|_| RouterError::Cost)?,
                estimated,
            });
            let mut response_new = self.envelope(
                store,
                ctx,
                EventKind::ModelResponse(ModelResponse {
                    call_id,
                    provider: route.provider.to_owned(),
                    model: route.model.to_owned(),
                    outcome,
                    status,
                    raw,
                    latency_ms,
                    error: error.clone(),
                }),
                Some(request.id.clone()),
            );
            response_new.cost = cost;
            let response = store.append(response_new)?;

            // Final review I1: what failed, and whether it is transient.
            let (failure, transient, retry_after) = match (sent, parsed) {
                (_, Some(Ok((value, _)))) => return Ok((value, request.id, response.id)),
                (_, Some(Err(e))) => {
                    if malformed_retried {
                        return Err(RouterError::Malformed(e));
                    }
                    malformed_retried = true;
                    continue;
                }
                (Err(e), _) => (RouterError::Transport(scrub(&e.0)), true, None),
                (Ok(r), None) => (
                    RouterError::Http { status: r.status },
                    is_transient(r.status),
                    r.retry_after,
                ),
            };
            if !transient {
                return Err(failure);
            }
            let wait = backoff_ms(transient_retries, retry_after);
            if waited_ms + wait > RETRY_WINDOW_MS {
                return Err(failure);
            }
            self.wait(store, wait).await;
            waited_ms += wait;
            transient_retries += 1;
        }
    }

    // Final review I1
    /// Waits `ms` on the store's clock: real time on a real clock, in
    /// one-second slices that end early once the kill switch is pulled
    /// (the next attempt's kill check then records it); an instant skip on
    /// a fake clock.
    async fn wait(&self, store: &Store, ms: i64) {
        let clock = store.clock();
        if !clock.is_real_time() {
            clock.skip_millis(ms);
            return;
        }
        let mut left = u64::try_from(ms).unwrap_or(0);
        while left > 0 && !self.cfg.kill.is_pulled() {
            let slice = left.min(1000);
            tokio::time::sleep(std::time::Duration::from_millis(slice)).await;
            left -= slice;
        }
    }

    fn envelope(
        &self,
        store: &Store,
        ctx: &CallContext,
        body: EventKind,
        caused_by: Option<EventId>,
    ) -> room_core::event::NewEvent {
        let mut new = store.new_event(ctx.actor.clone(), body);
        new.session_id = ctx.session_id.clone();
        new.group_id = ctx.group_id.clone();
        new.turn_id = ctx.turn_id.clone();
        new.day = Some(ctx.day);
        new.round = Some(ctx.round);
        new.caused_by = caused_by;
        new
    }

    // v0 Task 11
    /// The walls in front of a web search (design §5.5): the kill switch,
    /// then the same USD caps as a model call (week, day, day soft cap,
    /// session) with the search's per-call price as the estimate. Returns
    /// that price, which the caller records as the search's cost. Over a
    /// cap: `budget.clamped` and [`RouterError::Clamped`]; no price for
    /// `provider`: [`RouterError::NoPrice`] (an uncapped call is refused).
    pub fn check_search(
        &self,
        store: &mut Store,
        ctx: &CallContext,
        provider: &str,
    ) -> Result<Finite, RouterError> {
        self.check_kill(store, ctx)?;
        let usd = self
            .prices
            .search_cost(provider)
            .ok_or_else(|| RouterError::NoPrice {
                provider: provider.to_owned(),
                model: "search".to_owned(),
            })?;
        let usd = Finite::new(usd).map_err(|_| RouterError::Cost)?;
        let none = Usage {
            input_tokens: 0,
            cached_tokens: 0,
            output_tokens: 0,
        };
        self.check_caps(store, ctx, usd, none)?;
        Ok(usd)
    }

    /// retarget Task 3: a pulled kill switch records `kill.pulled` from the
    /// router and stops the call before anything is sent.
    fn check_kill(&self, store: &mut Store, ctx: &CallContext) -> Result<(), RouterError> {
        if !self.cfg.kill.is_pulled() {
            return Ok(());
        }
        let new = self.envelope(
            store,
            ctx,
            EventKind::KillPulled(KillPulled {
                source: "kill_file".to_owned(),
                reason: None,
            }),
            ctx.caused_by.clone(),
        );
        store.append(room_core::event::NewEvent {
            actor: Actor::system("router"),
            ..new
        })?;
        Err(RouterError::Killed)
    }

    /// Week (rolling 7 days), day (rolling 24 h), the daily soft cap and,
    /// when configured, the lifetime session USD and token caps. Over a cap: `budget.clamped`
    /// with `paused: true`, and nothing is sent.
    fn check_caps(
        &self,
        store: &mut Store,
        ctx: &CallContext,
        est_usd: Finite,
        estimate: Usage,
    ) -> Result<(), RouterError> {
        let est_tokens = estimate.input_tokens + estimate.output_tokens;
        let checks = self.cap_checks(store, ctx.session_id.as_ref(), est_usd.get(), est_tokens)?;
        for c in checks {
            if c.attempted > c.limit {
                let finite = |x: f64| Finite::new(x).map_err(|_| RouterError::Cost);
                let new = self.envelope(
                    store,
                    ctx,
                    EventKind::BudgetClamped(BudgetClamped {
                        scope: c.scope,
                        counter: c.counter,
                        limit: finite(c.limit)?,
                        attempted: finite(c.attempted)?,
                        paused: true,
                    }),
                    ctx.caused_by.clone(),
                );
                let new = room_core::event::NewEvent {
                    actor: Actor::system("router"),
                    ..new
                };
                store.append(new)?;
                return Err(RouterError::Clamped {
                    scope: c.scope,
                    counter: c.counter,
                    est_usd: est_usd.get(),
                    est_tokens,
                });
            }
        }
        Ok(())
    }

    // v0 Task 14 (ruling D22)
    /// Every hard cap with what a call of this estimate would bring it to,
    /// in the order they are checked (week, day, day soft, then the
    /// configured lifetime session usd and tokens). Reads only.
    fn cap_checks(
        &self,
        store: &Store,
        session: Option<&SessionId>,
        est: f64,
        est_tokens: u64,
    ) -> Result<Vec<CapCheck>, StoreError> {
        let caps = &self.cfg.caps;
        let now = store.clock().now();
        let since = |ms: i64| {
            now.checked_add_millis(-ms)
                .map(|t| t.to_rfc3339())
                .unwrap_or_default()
        };
        let spent_since = |cutoff: String| -> Result<f64, StoreError> {
            Ok(store.conn().query_row(
                "SELECT COALESCE(SUM(usd), 0.0) FROM events WHERE ts > ?1",
                [cutoff],
                |r| r.get(0),
            )?)
        };
        let day_spent = spent_since(since(DAY_MS))? + est;
        let check = |scope, counter, limit, attempted| CapCheck {
            scope,
            counter,
            limit,
            attempted,
            est: if counter == BudgetCounter::Tokens {
                est_tokens as f64
            } else {
                est
            },
        };
        let mut checks = vec![
            check(
                BudgetScope::Week,
                BudgetCounter::Usd,
                caps.weekly_usd_cap,
                spent_since(since(WEEK_MS))? + est,
            ),
            check(
                BudgetScope::Day,
                BudgetCounter::Usd,
                caps.usd_per_day,
                day_spent,
            ),
        ];
        // retarget Task 3: the soft cap, checked after the hard ceiling so
        // `Day` is recorded whenever the ceiling itself binds.
        if let Some(soft) = self.cfg.day_soft_cap_usd.filter(|s| *s < caps.usd_per_day) {
            checks.push(check(
                BudgetScope::DaySoft,
                BudgetCounter::Usd,
                soft,
                day_spent,
            ));
        }
        // Final review C1 (ruling D38): the session caps are lifetime caps
        // on the room; each is checked only when configured.
        if let Some(session) = session {
            if let Some(limit) = caps.usd_per_session {
                let usd: f64 = store.conn().query_row(
                    "SELECT COALESCE(SUM(usd), 0.0) FROM events WHERE session_id = ?1",
                    [session.as_str()],
                    |r| r.get(0),
                )?;
                checks.push(check(
                    BudgetScope::Session,
                    BudgetCounter::Usd,
                    limit,
                    usd + est,
                ));
            }
            if let Some(limit) = caps.max_tokens_per_session {
                let tokens: i64 = store.conn().query_row(
                    "SELECT COALESCE(SUM(COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0)), 0) \
                     FROM model_calls WHERE session_id = ?1",
                    [session.as_str()],
                    |r| r.get(0),
                )?;
                checks.push(check(
                    BudgetScope::Session,
                    BudgetCounter::Tokens,
                    limit as f64,
                    tokens as f64 + est_tokens as f64,
                ));
            }
        }
        Ok(checks)
    }

    // v0 Task 14 (ruling D22)
    /// Whether a call of this estimate fits every hard cap now, without
    /// recording anything or sending anything. A cap over a rolling window
    /// (week, day, day soft) frees as older spend leaves the window:
    /// [`CapRoom::Wait`]. A session cap never frees, nor does a cap the
    /// estimate alone exceeds: [`CapRoom::Never`] (only the operator,
    /// raising the cap in room.toml and resuming, can go on).
    pub fn cap_room(
        &self,
        store: &Store,
        session: Option<&SessionId>,
        est_usd: f64,
        est_tokens: u64,
    ) -> Result<CapRoom, RouterError> {
        let mut wait = None;
        for c in self.cap_checks(store, session, est_usd, est_tokens)? {
            if c.attempted <= c.limit {
                continue;
            }
            if c.scope == BudgetScope::Session || c.est > c.limit {
                return Ok(CapRoom::Never {
                    scope: c.scope,
                    counter: c.counter,
                    limit: c.limit,
                    attempted: c.attempted,
                });
            }
            wait.get_or_insert(CapRoom::Wait {
                scope: c.scope,
                counter: c.counter,
            });
        }
        Ok(wait.unwrap_or(CapRoom::Fits))
    }
}

// v0 Task 14
struct CapCheck {
    scope: BudgetScope,
    counter: BudgetCounter,
    limit: f64,
    attempted: f64,
    /// The call's own share of `attempted`.
    est: f64,
}

// v0 Task 14 (ruling D22)
/// [`Router::cap_room`]'s answer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CapRoom {
    /// Every cap has room for the estimate.
    Fits,
    /// A rolling-window cap is full; it frees as older spend leaves it.
    Wait {
        scope: BudgetScope,
        counter: BudgetCounter,
    },
    /// No wait frees it (a configured lifetime session cap, or the
    /// estimate alone is over a cap). Final review C1: with the cap's
    /// `limit` and what the call would have brought it to.
    Never {
        scope: BudgetScope,
        counter: BudgetCounter,
        limit: f64,
        attempted: f64,
    },
}

impl CapRoom {
    // Final review C1
    /// One line for the operator naming the cap and its numbers; empty
    /// for [`CapRoom::Fits`].
    pub fn describe(&self) -> String {
        match self {
            CapRoom::Fits => String::new(),
            CapRoom::Wait { scope, counter } => {
                format!(
                    "the {} {} cap is full for now",
                    serde_name(scope),
                    serde_name(counter)
                )
            }
            CapRoom::Never {
                scope,
                counter,
                limit,
                attempted,
            } => {
                let num = |x: f64| match counter {
                    BudgetCounter::Tokens => format!("{x:.0} tokens"),
                    _ => format!("${x:.4}"),
                };
                let lifetime = if *scope == BudgetScope::Session {
                    " (a lifetime cap on the room)"
                } else {
                    ""
                };
                format!(
                    "the {} {} cap{lifetime} is {}; the next call would bring it to {}",
                    serde_name(scope),
                    serde_name(counter),
                    num(*limit),
                    num(*attempted)
                )
            }
        }
    }
}

/// The serde name of a budget enum (`session`, `tokens`).
fn serde_name<T: serde::Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(serde_json::Value::String(s)) => s,
        _ => "unknown".to_owned(),
    }
}

// Final review I1
/// HTTP statuses worth retrying: request timeout, too early, rate limited,
/// and every server error.
pub fn is_transient(status: u16) -> bool {
    matches!(status, 408 | 425 | 429) || (500..600).contains(&status)
}

// Final review I1
/// The wait before retry number `retry` (0-based): [`FIRST_WAIT_MS`]
/// doubled per retry, or the provider's `Retry-After` when that is longer
/// (D42: a `Retry-After` of 0 or 1 s never shortens the backoff); either
/// way at most [`MAX_WAIT_MS`].
pub fn backoff_ms(retry: u32, retry_after_secs: Option<u64>) -> i64 {
    let exponential = FIRST_WAIT_MS.saturating_mul(1i64 << retry.min(20));
    let ms = match retry_after_secs {
        Some(s) => i64::try_from(s.saturating_mul(1000))
            .unwrap_or(i64::MAX)
            .max(exponential),
        None => exponential,
    };
    ms.clamp(0, MAX_WAIT_MS)
}

/// Replaces every non-empty secret in `s` with `[redacted]`.
fn scrub(s: &str, secrets: &[&str]) -> String {
    secrets
        .iter()
        .filter(|k| !k.is_empty())
        .fold(s.to_owned(), |acc, k| acc.replace(k, "[redacted]"))
}

fn body_tokens(http: &HttpRequest) -> u64 {
    let bytes = http.body.to_string().len() as u64;
    bytes.div_ceil(BYTES_PER_TOKEN)
}
