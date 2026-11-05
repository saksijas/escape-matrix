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
    BudgetClamped, BudgetCounter, BudgetScope, CallOutcome, EventKind, ModelPurpose, ModelRequest,
    ModelResponse,
};
use room_store::{Store, StoreError};

use crate::adapter::{Adapter, AdapterError};
use crate::http::{CallKey, HttpRequest, HttpTransport, redact};
use crate::price::{Price, PriceTable};
use crate::secrets::ApiKey;
use crate::types::{ChatRequest, ChatResponse, Usage};

const DAY_MS: i64 = 24 * 3600 * 1000;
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
}

pub struct Backend {
    pub adapter: Arc<dyn Adapter>,
    pub transport: Arc<dyn HttpTransport>,
    pub base_url: String,
    pub key: Option<ApiKey>,
}

/// Who is calling, for the envelope and the mock fixture key.
#[derive(Debug, Clone)]
pub struct CallContext {
    pub actor: Actor,
    pub session_id: Option<SessionId>,
    pub group_id: Option<GroupId>,
    pub turn_id: Option<TurnId>,
    pub caused_by: Option<EventId>,
    pub persona: Option<PersonaId>,
    pub turn_index: Option<u32>,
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

    /// Cap check, then up to two attempts (one retry on a malformed body),
    /// each recorded as a request/response pair.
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
            turn_index: ctx.turn_index,
        };
        let mut last_error = String::new();
        for _attempt in 0..2 {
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

            let (outcome, status, raw, parsed) = match &sent {
                Err(_) => (CallOutcome::TransportError, None, String::new(), None),
                Ok(r) if r.status >= 400 => {
                    (CallOutcome::HttpError, Some(r.status), r.body.clone(), None)
                }
                Ok(r) => match parse(&r.body) {
                    Ok(v) => (CallOutcome::Ok, Some(r.status), r.body.clone(), Some(Ok(v))),
                    Err(e) => (
                        CallOutcome::Malformed,
                        Some(r.status),
                        r.body.clone(),
                        Some(Err(e.to_string())),
                    ),
                },
            };
            let error = match (&sent, &parsed) {
                (Err(e), _) => Some(e.0.clone()),
                (_, Some(Err(e))) => Some(e.clone()),
                (Ok(r), None) => Some(format!("HTTP {}", r.status)),
                _ => None,
            };
            let usage = match &parsed {
                Some(Ok((_, u))) => Some(*u),
                _ => None,
            };
            let cost = usage
                .map(|u| {
                    route.price.usd(&u).map(|usd| Cost {
                        input_tokens: u.input_tokens,
                        cached_tokens: u.cached_tokens,
                        output_tokens: u.output_tokens,
                        usd,
                    })
                })
                .transpose()
                .map_err(|_| RouterError::Cost)?;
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

            match (sent, parsed) {
                (Err(e), _) => return Err(RouterError::Transport(e.0)),
                (Ok(r), None) => return Err(RouterError::Http { status: r.status }),
                (_, Some(Ok((value, _)))) => return Ok((value, request.id, response.id)),
                (_, Some(Err(e))) => last_error = e,
            }
        }
        Err(RouterError::Malformed(last_error))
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
        new.caused_by = caused_by;
        new
    }

    /// Week (rolling 7 days), day (rolling 24 h) and session spend, plus
    /// session tokens, against the hard caps. Over a cap: `budget.clamped`
    /// with `paused: true`, and nothing is sent.
    fn check_caps(
        &self,
        store: &mut Store,
        ctx: &CallContext,
        est_usd: Finite,
        estimate: Usage,
    ) -> Result<(), RouterError> {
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
        let est = est_usd.get();
        let mut checks = vec![
            (
                BudgetScope::Week,
                BudgetCounter::Usd,
                caps.weekly_usd_cap,
                spent_since(since(WEEK_MS))? + est,
            ),
            (
                BudgetScope::Day,
                BudgetCounter::Usd,
                caps.usd_per_day,
                spent_since(since(DAY_MS))? + est,
            ),
        ];
        if let Some(session) = &ctx.session_id {
            let usd: f64 = store
                .conn()
                .query_row(
                    "SELECT COALESCE(SUM(usd), 0.0) FROM events WHERE session_id = ?1",
                    [session.as_str()],
                    |r| r.get(0),
                )
                .map_err(StoreError::from)?;
            let tokens: i64 = store.conn().query_row(
                "SELECT COALESCE(SUM(COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0)), 0) \
                 FROM model_calls WHERE session_id = ?1",
                [session.as_str()],
                |r| r.get(0),
            ).map_err(StoreError::from)?;
            checks.push((
                BudgetScope::Session,
                BudgetCounter::Usd,
                caps.usd_per_session,
                usd + est,
            ));
            checks.push((
                BudgetScope::Session,
                BudgetCounter::Tokens,
                caps.max_tokens_per_session as f64,
                tokens as f64 + (estimate.input_tokens + estimate.output_tokens) as f64,
            ));
        }
        for (scope, counter, limit, attempted) in checks {
            if attempted > limit {
                let finite = |x: f64| Finite::new(x).map_err(|_| RouterError::Cost);
                let new = self.envelope(
                    store,
                    ctx,
                    EventKind::BudgetClamped(BudgetClamped {
                        scope,
                        counter,
                        limit: finite(limit)?,
                        attempted: finite(attempted)?,
                        paused: true,
                    }),
                    ctx.caused_by.clone(),
                );
                let new = room_core::event::NewEvent {
                    actor: Actor::system("router"),
                    ..new
                };
                store.append(new)?;
                return Err(RouterError::Clamped { scope, counter });
            }
        }
        Ok(())
    }
}

fn body_tokens(http: &HttpRequest) -> u64 {
    let bytes = http.body.to_string().len() as u64;
    bytes.div_ceil(BYTES_PER_TOKEN)
}
