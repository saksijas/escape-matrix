//! The router: outer hard caps, recording and pricing for every model call
//! (spec §13, §15.2 rule 2; plan Decisions 7, 13).
//!
//! Caps come from `room.toml` at construction and have no setter: agent
//! code cannot raise them.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

use room_core::config::{Caps, ModelRef, Pool, Reasoning}; // v2 Task 1: Pool
use room_core::event::{Actor, Cost};
use room_core::id::{EventId, GroupId, PersonaId, RoomId, SessionId, TurnId, prefix};
use room_core::json::{Embedding, Finite};
use room_core::kinds::{
    BudgetCounter, BudgetScope, CallOutcome, EventKind, KillPulled, ModelPurpose, ModelRequest,
    ModelResponse,
};
use room_core::time::{Clock, Timestamp};
use room_store::{SharedStore, Store, StoreError};
use room_tools::KillSwitch;

use crate::adapter::{Adapter, AdapterError};
use crate::gate::{BudgetGate, GateError, Reservation}; // v1 Task 2
use crate::http::{CallKey, CallKind, HttpRequest, HttpTransport, redact};
use crate::price::{Price, PriceTable};
use crate::secrets::ApiKey;
use crate::types::{ChatRequest, ChatResponse, Usage};

// Final review I1 (ruling D39): retrying transient provider failures.
/// The first backoff wait; each later one doubles.
pub const FIRST_WAIT_MS: i64 = 2_000;
/// The ceiling on one wait, `Retry-After` included.
pub const MAX_WAIT_MS: i64 = 120_000;
/// The most the waits of one call may add up to (~10 minutes); past it
/// the call fails with the provider's last error.
pub const RETRY_WINDOW_MS: i64 = 600_000;
// Final whole-branch review C1
/// The drift auditor's actor id (`system/auditor`). Its calls fail soft
/// (`audit.failed`), so they neither start nor end a room's failure
/// streak ([`Store::failure_streak`]).
pub const AUDITOR_ACTOR: &str = "auditor";
// Chronicler
/// The chronicler's actor id (`system/chronicler`). Like the auditor's,
/// its calls fail soft (`chronicle.failed`) and stay out of the streak.
pub const CHRONICLER_ACTOR: &str = "chronicler";
// v2 Task 4 (design v2 §5.4, D50)
/// The supervisor's actor id (`system/supervisor`). Like the auditor's,
/// its calls fail soft (`supervisor.failed`, no retirement) and stay out
/// of the streak.
pub const SUPERVISOR_ACTOR: &str = "supervisor";
/// The system actors whose calls never start or end a room's failure
/// streak.
const SOFT_ACTORS: &[&str] = &[AUDITOR_ACTOR, CHRONICLER_ACTOR, SUPERVISOR_ACTOR]; // v2 Task 4

// Final whole-branch review M4
/// A process's halt signal (R12): set once, to the room that failed. The
/// engine's `Halt` is this type; [`Router::watch_halt`] makes retry waits
/// observe it.
pub type HaltSignal = Arc<OnceLock<RoomId>>;

// Token budget
/// The `retry_reason` of a request re-sent at a larger `max_tokens`
/// because the reply it is `caused_by` was cut off.
pub const RETRY_TRUNCATED: &str = "truncated";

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
    /// room must pause.
    #[error("hard cap reached: {scope:?} {counter:?}")]
    Clamped {
        scope: BudgetScope,
        counter: BudgetCounter,
        // v0 Task 14 (ruling D22): the clamped call's pre-call estimate, so
        // a waiting process can ask [`BudgetGate::cap_room`] when it fits.
        est_usd: f64,
        est_tokens: u64,
        /// v1 Task 2 (D34): no wait frees it (the estimate alone is over
        /// the cap); the room parks.
        permanent: bool,
    },
    /// v1 Task 2: a gated call names no room (`session_id`).
    #[error("a model call needs a room (session_id)")]
    NoRoom,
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
    /// Final whole-branch review M4: another room of the process failed
    /// (R12) while this call waited to retry; nothing more was sent. The
    /// engine records its `room.paused "halted: …"`.
    #[error("halted: another room of the process failed")]
    Halted,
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
    /// Final whole-branch review M4: the halt of the run using this router.
    halt: Mutex<Option<HaltSignal>>,
    /// v2 Task 1 (D47): `[models.pool]`, every entry backed and priced
    /// ([`Router::with_pool`]). `None`: v1, no genes.
    pool: Option<Pool>,
}

// v2 Task 1 (design v2 §5.3, D48, D51)
/// Where a chat call goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// A configured role (`moderator`, `persona`, …): every system call,
    /// and a persona call without a gene.
    Role(String),
    /// A persona's gene, still in the pool, backed and priced.
    Gene(ModelRef),
    /// A persona whose gene left the pool (or its provider or price): it
    /// runs on `role` and keeps its gene (D51). v2 Task 3 fix round 1
    /// (V-R10): `role` is the persona's own, `moderator` for the Moderator
    /// and `persona` for every other persona.
    Fallback { gene: ModelRef, role: String },
}

/// The role a [`Route::Fallback`] runs on for every persona but the
/// Moderator (D51; V-R10).
pub const FALLBACK_ROLE: &str = "persona";

// v2 Task 3 fix round 1 (V-R10, V-R11)
/// A persona-owned call that cannot go to its gene: the model it runs on
/// instead (its role's) and why. The one predicate behind both routing
/// ([`Router::persona_route`]) and the recorded `persona.model_fallback`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneFallback {
    pub using: ModelRef,
    pub reason: &'static str,
}

// v2 Task 3 (D51): why a gene cannot be called, as recorded on
// `persona.model_fallback`.
/// The gene's provider is not configured (no backend).
pub const GENE_PROVIDER_UNCONFIGURED: &str = "provider not configured";
/// The price table has no row for the gene.
pub const GENE_UNPRICED: &str = "not priced";
/// The gene is not in `[models.pool]` (or there is no pool).
pub const GENE_NOT_IN_POOL: &str = "not in the pool";

struct Backed<'a> {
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
            halt: Mutex::new(None),
            pool: None, // v2 Task 1
        }
    }

    // v2 Task 1 (D47)
    /// This router with `pool` (`None`: no pool, v1). Refuses an entry the
    /// router cannot call: no backend for its provider, or no price row
    /// (boot refuses, so no gene is ever drawn that cannot be paid for).
    pub fn with_pool(mut self, pool: Option<Pool>) -> Result<Self, RouterError> {
        if let Some(p) = &pool {
            for e in &p.entries {
                self.route(&e.model.provider, &e.model.model)?;
            }
        }
        self.pool = pool;
        Ok(self)
    }

    /// The pool genes are drawn from, if one is configured.
    pub fn pool(&self) -> Option<&Pool> {
        self.pool.as_ref()
    }

    // v2 Task 1 (D48, D51)
    /// Where a persona-owned call goes: its gene while that is in the pool
    /// and callable; [`Route::Fallback`] when the gene left the pool, its
    /// provider or its price; the `persona` role when it has no gene.
    /// v2 Task 3 fix round 1 (V-R10): `role` is the persona's own role
    /// (`moderator` for the Moderator, else `persona`): what a persona
    /// without a gene runs on, and what an uncallable gene falls back to.
    pub fn persona_route(&self, gene: Option<&ModelRef>, role: &str) -> Route {
        let Some(g) = gene else {
            return Route::Role(role.to_owned());
        };
        // v2 Task 3: one predicate for routing and for the recorded
        // fallback.
        match self.gene_fallback(g, role) {
            None => Route::Gene(g.clone()),
            Some(_) => Route::Fallback {
                gene: g.clone(),
                role: role.to_owned(),
            },
        }
    }

    // v2 Task 3 fix round 1 (V-R10, V-R11)
    /// Whether a persona-owned call with `gene` falls back, and to what:
    /// `None` when the gene can be called, and also (V-R11) when `role`'s
    /// model is the gene itself (same provider, model and reasoning), since
    /// the call is then exactly the gene's. `None` too when `role` is not
    /// configured: the call then fails on the gene, not silently elsewhere.
    pub fn gene_fallback(&self, gene: &ModelRef, role: &str) -> Option<GeneFallback> {
        let reason = self.gene_unavailable(gene)?;
        let using = self.cfg.roles.get(role)?;
        (using != gene).then(|| GeneFallback {
            using: using.clone(),
            reason,
        })
    }

    // v2 Task 3 (D51)
    /// Why `gene` cannot be called now, or `None` when it can: its provider
    /// has no backend ([`GENE_PROVIDER_UNCONFIGURED`]), it has no price
    /// ([`GENE_UNPRICED`]) or it is not in the pool ([`GENE_NOT_IN_POOL`]),
    /// checked in that order (a pool entry is always backed and priced, so
    /// the first two name the more specific cause).
    pub fn gene_unavailable(&self, gene: &ModelRef) -> Option<&'static str> {
        if !self.backends.contains_key(&gene.provider) {
            return Some(GENE_PROVIDER_UNCONFIGURED);
        }
        if self.prices.get(&gene.provider, &gene.model).is_none() {
            return Some(GENE_UNPRICED);
        }
        if !self.pool.as_ref().is_some_and(|p| p.contains(gene)) {
            return Some(GENE_NOT_IN_POOL);
        }
        None
    }

    // v2 Task 3 (D51, D52)
    /// The model a role routes to (`[models] <role>`), if configured.
    pub fn role_model(&self, role: &str) -> Option<&ModelRef> {
        self.cfg.roles.get(role)
    }

    // Final whole-branch review M4
    /// Makes every call observe `halt` (R12): a retry wait ends early once
    /// it is set, and no attempt is sent after it ([`RouterError::Halted`]).
    /// Replaces the halt of an earlier run.
    pub fn watch_halt(&self, halt: HaltSignal) {
        *self
            .halt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(halt);
    }

    /// Whether the watched halt is set.
    fn halted(&self) -> bool {
        self.halt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|h| h.get().is_some())
    }

    pub fn caps(&self) -> &Caps {
        &self.cfg.caps
    }

    // v1 Task 5 (design v1 §5.3, D28)
    /// The embeddings model, when embedding is on: a route is configured
    /// (`[embeddings]` present, its key in env or a mock), its backend
    /// exists and the price table prices it. `None` means v0 retrieval
    /// (word overlap only) and no embed call.
    pub fn embeddings_model(&self) -> Option<&str> {
        let e = self.cfg.embeddings.as_ref()?;
        self.route(&e.provider, &e.model)
            .ok()
            .map(|_| e.model.as_str())
    }

    // v1 Task 3 fix round 1 (R12)
    /// `s` with every provider key this router holds replaced by
    /// `[redacted]`: for text outside a call (an error recorded in the
    /// log) that might quote one.
    pub fn scrub_secrets(&self, s: &str) -> String {
        let keys: Vec<&str> = self
            .backends
            .values()
            .filter_map(|b| b.key.as_ref().map(|k| k.expose()))
            .collect();
        scrub(s, &keys)
    }

    fn route<'a>(&'a self, provider: &'a str, model: &'a str) -> Result<Backed<'a>, RouterError> {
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
        Ok(Backed {
            provider,
            model,
            price,
            backend,
        })
    }

    /// v1 Task 2 (R4): every attempt reserves through `gate` and records
    /// through its shared store; the provider is called with no lock held.
    pub async fn chat(
        &self,
        gate: &BudgetGate,
        ctx: &CallContext,
        role: &str,
        req: ChatRequest,
    ) -> Result<ChatOutcome, RouterError> {
        self.chat_route(gate, ctx, &Route::Role(role.to_owned()), req)
            .await
    }

    // v2 Task 1 (D48)
    /// [`Router::chat`] to `route`: a role, a gene (priced at the gene's
    /// own price, through the same gate) or a fallback.
    pub async fn chat_route(
        &self,
        gate: &BudgetGate,
        ctx: &CallContext,
        route: &Route,
        mut req: ChatRequest,
    ) -> Result<ChatOutcome, RouterError> {
        let role = |r: &str| {
            self.cfg
                .roles
                .get(r)
                .ok_or_else(|| RouterError::UnknownRole(r.to_owned()))
        };
        let m = match route {
            Route::Role(r) => role(r)?,
            Route::Gene(g) => g,
            Route::Fallback { role: r, .. } => role(r)?, // v2 Task 3 fix round 1 (V-R10)
        };
        let route = self.route(&m.provider, &m.model)?;
        let cap = self.cfg.caps.max_tokens_per_call;
        req.max_tokens = req.max_tokens.min(cap);
        let first = self
            .chat_once(gate, ctx, &route, m.reasoning, &req, None)
            .await?;
        // Token budget: a reply cut off at its budget is sent once more at
        // double the budget (at most the per-call cap), as its own gated
        // and recorded attempt caused by the cut-off reply. Once per call.
        let Some(larger) = escalation(&req, &first.response, cap) else {
            return Ok(first);
        };
        req.max_tokens = larger;
        let retry_ctx = CallContext {
            caused_by: Some(first.response_event.clone()),
            ..ctx.clone()
        };
        let escalated = self
            .chat_once(
                gate,
                &retry_ctx,
                &route,
                m.reasoning,
                &req,
                Some(RETRY_TRUNCATED),
            )
            .await;
        match escalated {
            Ok(o) => Ok(o),
            // Review of PR #12: the cut-off reply is recorded and billed;
            // when the larger attempt cannot be had (a cap, a provider
            // failure, a malformed body twice) it comes back, still
            // `truncated`, so the caller fails the call cleanly instead of
            // pausing the room and paying for the base call again. The
            // failed attempt and any `budget.clamped` stay in the log.
            Err(
                RouterError::Clamped { .. }
                | RouterError::Malformed(_)
                | RouterError::Http { .. }
                | RouterError::Transport(_),
            ) => Ok(first),
            Err(e) => Err(e),
        }
    }

    /// One chat request through [`Router::run`]: built by the adapter (with
    /// the model's reasoning level, when set), estimated at its
    /// `max_tokens`, reserved, sent and recorded.
    async fn chat_once(
        &self,
        gate: &BudgetGate,
        ctx: &CallContext,
        route: &Backed<'_>,
        reasoning: Option<Reasoning>,
        req: &ChatRequest,
        retry_reason: Option<&str>,
    ) -> Result<ChatOutcome, RouterError> {
        let mut http = route.backend.adapter.chat_request(
            &route.backend.base_url,
            route.backend.key.as_ref(),
            route.model,
            req,
        )?;
        if let Some(level) = reasoning {
            // token budget
            route
                .backend
                .adapter
                .apply_reasoning(&route.backend.base_url, &mut http.body, level);
        }
        let estimate = Usage {
            input_tokens: body_tokens(&http),
            cached_tokens: 0,
            output_tokens: u64::from(req.max_tokens),
        };
        let adapter = route.backend.adapter.clone();
        let (response, request_event, response_event) = self
            .run(
                gate,
                ctx,
                ModelPurpose::Chat,
                route,
                http,
                estimate,
                retry_reason,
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
        gate: &BudgetGate,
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
                gate,
                ctx,
                ModelPurpose::Embedding,
                &route,
                http,
                estimate,
                None,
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

    /// Every attempt re-runs the kill check, then reserves its estimate
    /// through the gate (v1 Task 2: `budget.reserved`, or `budget.clamped`
    /// and [`RouterError::Clamped`]), then is recorded as a request/response
    /// pair (a failed one at its pre-call estimate) with the response and
    /// its `budget.settled` in one transaction. The store lock is held only
    /// while appending, never across the provider call. A malformed body is
    /// retried once. Final review I1 (ruling D39): a transient failure (HTTP
    /// 408, 425, 429, 5xx, or a transport error) is retried with
    /// exponential backoff ([`backoff_ms`]: 2 s, 4 s, 8 s … at most
    /// [`MAX_WAIT_MS`] per wait, or the provider's `Retry-After` when
    /// longer, D42) while the waits add up to at most [`RETRY_WINDOW_MS`];
    /// then the last error returns. Waits use the injected clock: real time
    /// on a real clock (in slices, so a pulled kill switch is seen within a
    /// second), an instant [`Clock::skip_millis`] on a fake one. Any other
    /// 4xx returns at once.
    ///
    /// Final whole-branch review C1: a room's chat calls (every kind but
    /// the auditor's) also share the room's failure streak, read from the
    /// log ([`Store::failure_streak`]): the time since its first failed
    /// chat response after its last ok one. A budget pause does not reset
    /// it and a restart keeps it. A retry wait that would take the streak
    /// past [`RETRY_WINDOW_MS`] returns the last error instead, and so does
    /// a reservation that clamps once the streak is past the window (the
    /// room fails rather than pausing again; R12 then halts the others).
    /// M4: no attempt is sent once the watched halt is set.
    #[allow(clippy::too_many_arguments)]
    async fn run<T>(
        &self,
        gate: &BudgetGate,
        ctx: &CallContext,
        purpose: ModelPurpose,
        route: &Backed<'_>,
        http: HttpRequest,
        estimate: Usage,
        retry_reason: Option<&str>,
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
            model: Some(route.model.to_owned()), // v2 Task 1
        };
        let scrub = |s: &str| scrub(s, &secrets);
        let est_tokens = estimate.input_tokens + estimate.output_tokens;
        let clock = gate.store().lock().clock().clone();
        let mut malformed_retried = false;
        let mut transient_retries: u32 = 0;
        let mut waited_ms: i64 = 0;
        // Final whole-branch review C1: this call shares the room's streak.
        // Chronicler: nor does the chronicler's.
        let streaked = purpose == ModelPurpose::Chat
            && !matches!(
                ctx.kind,
                CallKind::Audit | CallKind::Chronicle | CallKind::Judge // v2 Task 4
            );
        let mut last_transient: Option<RouterError> = None;
        loop {
            self.check_kill(gate.store(), ctx)?; // retarget Task 3
            if self.halted() {
                return Err(RouterError::Halted); // M4
            }
            let est_usd = route.price.usd(&estimate).map_err(|_| RouterError::Cost)?;
            // v1 Task 2: the atomic reserve (sum + compare + append).
            let reservation = match gate.reserve(ctx, est_usd) {
                Ok(r) => r,
                Err(e) => {
                    let e = gate_error(e, est_tokens);
                    // C1: a clamp past the streak's window fails the room.
                    if streaked && matches!(e, RouterError::Clamped { .. }) {
                        if let Some(f) =
                            self.past_window(gate, ctx, &clock, last_transient.take())?
                        {
                            return Err(f);
                        }
                    }
                    return Err(e);
                }
            };

            let request = {
                let mut store = gate.store().lock();
                let call_id = store.ids().next_id(prefix::CALL);
                let new = self.envelope(
                    &store,
                    ctx,
                    EventKind::ModelRequest(ModelRequest {
                        call_id: call_id.clone(),
                        purpose,
                        provider: route.provider.to_owned(),
                        model: route.model.to_owned(),
                        url: http.url.clone(),
                        headers: headers.clone(),
                        body: http.body.clone(),
                        retry_reason: retry_reason.map(str::to_owned), // token budget
                    }),
                    ctx.caused_by.clone(),
                );
                (store.append(new)?, call_id)
            };
            let (request, call_id) = request;
            // No lock held from here to the response: other rooms' calls
            // reserve and go out meanwhile.
            let before = clock.now();
            let sent = route.backend.transport.send(&key, &http).await;
            let latency_ms =
                u64::try_from(clock.now().unix_millis() - before.unix_millis()).unwrap_or(0);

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
            let mut response_new = {
                let store = gate.store().lock();
                self.envelope(
                    &store,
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
                )
            };
            response_new.cost = cost;
            // v1 Task 2: the response carries the spend; its settle is
            // appended with it, in the same transaction.
            let (response, _settled) = gate.settle_with(reservation, response_new)?;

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
            // C1: the room's streak, not only this call's waits.
            let spent = if streaked {
                waited_ms.max(self.streak_ms(gate, ctx, &clock)?)
            } else {
                waited_ms
            };
            if spent + wait > RETRY_WINDOW_MS {
                return Err(failure);
            }
            self.wait(&clock, wait).await;
            waited_ms += wait;
            transient_retries += 1;
            last_transient = Some(failure);
        }
    }

    // Final whole-branch review C1
    /// How long the room of `ctx` has been failing (0: its latest chat
    /// response is ok, or it has none).
    fn streak_ms(
        &self,
        gate: &BudgetGate,
        ctx: &CallContext,
        clock: &Arc<dyn Clock>,
    ) -> Result<i64, RouterError> {
        let Some(room) = ctx.session_id.as_ref() else {
            return Ok(0);
        };
        let streak = gate
            .store()
            .lock()
            .failure_streak(room.as_str(), SOFT_ACTORS)?;
        let Some(s) = streak else {
            return Ok(0);
        };
        let since = Timestamp::parse_rfc3339(&s.since_ts).map_err(|e| {
            StoreError::Corrupt(format!(
                "model.response at an unreadable time {:?}: {e}",
                s.since_ts
            ))
        })?;
        Ok((clock.now().unix_millis() - since.unix_millis()).max(0))
    }

    // Final whole-branch review C1
    /// When the room's streak is past [`RETRY_WINDOW_MS`]: the error to
    /// fail with instead of a clamp, `in_call` (this call's last transient
    /// failure) or else the room's last failure from the log, when that
    /// was transient. `None`: the clamp stands (the room pauses).
    fn past_window(
        &self,
        gate: &BudgetGate,
        ctx: &CallContext,
        clock: &Arc<dyn Clock>,
        in_call: Option<RouterError>,
    ) -> Result<Option<RouterError>, RouterError> {
        if self.streak_ms(gate, ctx, clock)? < RETRY_WINDOW_MS {
            return Ok(None);
        }
        if in_call.is_some() {
            return Ok(in_call);
        }
        let Some(room) = ctx.session_id.as_ref() else {
            return Ok(None);
        };
        let streak = gate
            .store()
            .lock()
            .failure_streak(room.as_str(), SOFT_ACTORS)?;
        Ok(streak.and_then(|s| match s.last_status {
            None => Some(RouterError::Transport(s.last_error.unwrap_or_default())),
            Some(status) if is_transient(status) => Some(RouterError::Http { status }),
            Some(_) => None,
        }))
    }

    // Final review I1
    /// Waits `ms` on `clock`: real time on a real clock, in one-second
    /// slices that end early once the kill switch is pulled (the next
    /// attempt's kill check then records it) or, final whole-branch review
    /// M4, the watched halt is set (the next attempt returns
    /// [`RouterError::Halted`]); an instant skip on a fake clock. No store
    /// lock is held.
    async fn wait(&self, clock: &Arc<dyn Clock>, ms: i64) {
        if !clock.is_real_time() {
            clock.skip_millis(ms);
            return;
        }
        let mut left = u64::try_from(ms).unwrap_or(0);
        while left > 0 && !self.cfg.kill.is_pulled() && !self.halted() {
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

    // v0 Task 11; v1 Task 2: reserves through the gate.
    /// The walls in front of a web search (design §5.5): the kill switch,
    /// then the gate's USD caps (week, day, room day, room soft cap) with
    /// the search's per-call price as the estimate. Returns the
    /// reservation and that price, which the caller records as the
    /// search's cost and settles with [`BudgetGate::settle_with`]. Over a
    /// cap: `budget.clamped` and [`RouterError::Clamped`]; no price for
    /// `provider`: [`RouterError::NoPrice`] (an uncapped call is refused).
    pub fn reserve_search(
        &self,
        gate: &BudgetGate,
        ctx: &CallContext,
        provider: &str,
    ) -> Result<(Reservation, Finite), RouterError> {
        self.check_kill(gate.store(), ctx)?;
        let usd = self
            .prices
            .search_cost(provider)
            .ok_or_else(|| RouterError::NoPrice {
                provider: provider.to_owned(),
                model: "search".to_owned(),
            })?;
        let usd = Finite::new(usd).map_err(|_| RouterError::Cost)?;
        let reservation = gate.reserve(ctx, usd).map_err(|e| gate_error(e, 0))?;
        Ok((reservation, usd))
    }

    /// retarget Task 3: a pulled kill switch records `kill.pulled` from the
    /// router and stops the call before anything is sent.
    fn check_kill(&self, store: &SharedStore, ctx: &CallContext) -> Result<(), RouterError> {
        if !self.cfg.kill.is_pulled() {
            return Ok(());
        }
        let mut store = store.lock();
        let new = self.envelope(
            &store,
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
}

// Token budget
/// The larger `max_tokens` to resend `req` at, when `resp` was cut off at
/// its budget and is unusable: a forced tool call that is missing or whose
/// arguments do not parse, or (no forced tool) anything cut off. Double
/// the budget, at most `cap`; `None` at the cap.
fn escalation(req: &ChatRequest, resp: &ChatResponse, cap: u32) -> Option<u32> {
    if !resp.truncated {
        return None;
    }
    if let Some(tool) = &req.tool_choice {
        let whole = resp
            .tool_calls
            .iter()
            .any(|c| &c.name == tool && c.arguments.is_some());
        if whole {
            return None;
        }
    }
    let larger = req.max_tokens.saturating_mul(2).min(cap);
    (larger > req.max_tokens).then_some(larger)
}

// v1 Task 2
/// A gate refusal as the router's error.
fn gate_error(e: GateError, est_tokens: u64) -> RouterError {
    match e {
        GateError::Clamped(c) => RouterError::Clamped {
            scope: c.scope,
            counter: BudgetCounter::Usd,
            est_usd: c.est_usd,
            est_tokens,
            permanent: c.permanent,
        },
        GateError::NoRoom => RouterError::NoRoom,
        GateError::Cost => RouterError::Cost,
        GateError::Store(e) => RouterError::Store(e),
    }
}

// v0 Task 14 (ruling D22)
/// [`BudgetGate::cap_room`]'s answer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CapRoom {
    /// Every cap has room for the estimate.
    Fits,
    /// A rolling-window cap is full; it frees as older spend leaves it.
    Wait {
        scope: BudgetScope,
        counter: BudgetCounter,
    },
    /// No wait frees it: the estimate alone is over a cap (v1 Task 2:
    /// the room parks). Final review C1: with the cap's `limit` and what
    /// the call would have brought it to.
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
                format!(
                    "the {} {} cap is {}; the next call would bring it to {}",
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

/// Replaces every non-empty secret in `s` with `[redacted]`. v1 Task 8:
/// public, so the outbox scrubs SMTP errors with the same code.
pub fn scrub(s: &str, secrets: &[&str]) -> String {
    secrets
        .iter()
        .filter(|k| !k.is_empty())
        .fold(s.to_owned(), |acc, k| acc.replace(k, "[redacted]"))
}

fn body_tokens(http: &HttpRequest) -> u64 {
    let bytes = http.body.to_string().len() as u64;
    bytes.div_ceil(BYTES_PER_TOKEN)
}
