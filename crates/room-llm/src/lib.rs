//! Model providers, router, embedder and mock provider (v0 Task 5).
//!
//! Adapters are pure: they build an [`HttpRequest`] and parse a response
//! body. An [`HttpTransport`] sends it. The [`Router`] checks the kill
//! switch, reserves through the shared [`BudgetGate`] (v1 Task 2), records
//! every call as `model.request` / `model.response` (headers redacted) and
//! prices it.

mod adapter;
// v1 Task 2
mod gate;
mod http;
mod mock;
mod price;
mod router;
mod secrets;
mod types;

pub use adapter::{Adapter, AdapterError, Anthropic, OpenAiCompatible};
pub use http::{
    CallKey, CallKind, HttpGet, HttpRequest, HttpResponse, HttpTransport, ReqwestTransport,
    TransportError, redact,
};
pub use mock::{
    KeyPart, MockChat, MockEmbedding, MockEmbeddingFailure, MockFixture, MockTransport,
    mock_embedding,
}; // v1 Task 5: MockEmbedding, MockEmbeddingFailure
pub use price::{Price, PriceError, PriceTable, SearchPrice};
pub use router::CapRoom; // v0 Task 14
// v1 Task 2
pub use gate::{BudgetGate, Clamped, GATE_ACTOR, GateCaps, GateError, Reservation};
// Final review I1
pub use router::RETRY_TRUNCATED; // token budget
pub use router::scrub; // v1 Task 8
pub use router::{AUDITOR_ACTOR, CHRONICLER_ACTOR, HaltSignal, SUPERVISOR_ACTOR}; // v2 Task 4: SUPERVISOR_ACTOR // final whole-branch review C1, M4; chronicler
pub use router::{
    Backend, CallContext, ChatOutcome, EmbedOutcome, EmbeddingRoute, Router, RouterConfig,
    RouterError,
};
pub use router::{FALLBACK_ROLE, Route}; // v2 Task 1
pub use router::{FIRST_WAIT_MS, MAX_WAIT_MS, RETRY_WINDOW_MS, backoff_ms, is_transient};
pub use router::{GENE_NOT_IN_POOL, GENE_PROVIDER_UNCONFIGURED, GENE_UNPRICED, GeneFallback}; // v2 Task 3
pub use secrets::{ApiKey, Secrets};
pub use types::{ChatRequest, ChatResponse, Message, Role, ToolCall, ToolSpec, Usage};

// retarget Task 3: building the router from `room.toml`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use room_core::config::{OuterConfig, ProviderKind};
use room_tools::KillSwitch;

/// A `base_url` with this scheme names a mock fixture file instead of a
/// host: `mock://tests/e2e/fixtures/day.mock.json`.
pub const MOCK_SCHEME: &str = room_core::config::MOCK_SCHEME; // chronicler: one definition
/// The backend name embeddings are routed and priced under
/// (`seeds/prices.json` has `openai/text-embedding-3-small`).
pub const EMBEDDINGS_PROVIDER: &str = "openai";
/// Whole-request timeout for the real transport.
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(120);

fn adapter_for(kind: ProviderKind) -> Arc<dyn Adapter> {
    match kind {
        ProviderKind::OpenAiCompatible => Arc::new(OpenAiCompatible),
        ProviderKind::Anthropic => Arc::new(Anthropic),
    }
}

/// Transports shared across backends: one real client, one mock per
/// fixture file (so two providers on the same file share its queues).
#[derive(Default)]
struct Transports {
    real: Option<Arc<ReqwestTransport>>,
    mocks: BTreeMap<String, Arc<MockTransport>>,
}

impl Transports {
    /// `Ok(None)` when the backend is real and its key is not in env.
    fn backend(
        &mut self,
        kind: ProviderKind,
        base_url: &str,
        key_env: &str,
        secrets: &Secrets,
    ) -> Result<Option<Backend>, RouterError> {
        if let Some(path) = base_url.strip_prefix(MOCK_SCHEME) {
            let mock = match self.mocks.get(path) {
                Some(m) => m.clone(),
                None => {
                    let json = std::fs::read_to_string(path)
                        .map_err(|e| RouterError::Config(format!("mock fixture {path}: {e}")))?;
                    let m =
                        Arc::new(MockTransport::from_fixture_json(&json).map_err(|e| {
                            RouterError::Config(format!("mock fixture {path}: {e}"))
                        })?);
                    self.mocks.insert(path.to_owned(), m.clone());
                    m
                }
            };
            // The mock speaks OpenAI format whatever the provider's kind, and
            // never sees a key, so none can reach a fixture.
            return Ok(Some(Backend {
                adapter: Arc::new(OpenAiCompatible),
                transport: mock,
                base_url: base_url.to_owned(),
                key: None,
            }));
        }
        let Some(key) = secrets.get(key_env) else {
            return Ok(None);
        };
        let real = match &self.real {
            Some(r) => r.clone(),
            None => {
                let r = Arc::new(
                    ReqwestTransport::new(HTTP_TIMEOUT)
                        .map_err(|e| RouterError::Config(e.to_string()))?,
                );
                self.real = Some(r.clone());
                r
            }
        };
        Ok(Some(Backend {
            adapter: adapter_for(kind),
            transport: real,
            base_url: base_url.to_owned(),
            key: Some(key.clone()),
        }))
    }
}

impl Router {
    /// The router `room start` runs: caps and roles from `room.toml` (v1
    /// Task 2: the spend caps live in the [`BudgetGate`]), keys from
    /// `secrets`. A `mock://<path>` `base_url` serves that fixture file
    /// through the OpenAI-compatible adapter (the mock's reply format),
    /// whatever the provider's `kind`.
    ///
    /// A provider a model role uses must have its key in env (the error
    /// names the env var, never a value); unused keyless providers are
    /// skipped. Embeddings are routed under [`EMBEDDINGS_PROVIDER`] and left
    /// off when their key is missing (v0 does not embed).
    pub fn from_config(
        cfg: &OuterConfig,
        secrets: &Secrets,
        prices: PriceTable,
        kill: Arc<KillSwitch>,
    ) -> Result<Router, RouterError> {
        let mut transports = Transports::default();
        let mut backends = BTreeMap::new();
        for (name, p) in &cfg.providers {
            match transports.backend(p.kind, &p.base_url, &p.api_key_env, secrets)? {
                Some(b) => {
                    backends.insert(name.clone(), b);
                }
                None => {
                    if let Some(role) = cfg.models.iter().find(|(_, m)| &m.provider == name) {
                        return Err(RouterError::Config(format!(
                            "models.{} uses provider {name}, but env var {} is not set",
                            role.0, p.api_key_env
                        )));
                    }
                    // v2 Task 1: a pool entry's provider needs its key too.
                    let mut pool = cfg.pool.iter().flat_map(|p| &p.entries);
                    if let Some(e) = pool.find(|e| &e.model.provider == name) {
                        return Err(RouterError::Config(format!(
                            "models.pool entry {name}/{} uses provider {name}, but env var {} \
                             is not set",
                            e.model.model, p.api_key_env
                        )));
                    }
                }
            }
        }
        if cfg.providers.contains_key(EMBEDDINGS_PROVIDER) {
            return Err(RouterError::Config(format!(
                "providers.{EMBEDDINGS_PROVIDER} collides with the embeddings backend name"
            )));
        }
        // v1 Task 5: no `[embeddings]`, no route (retrieval stays lexical).
        let embeddings = match &cfg.embeddings {
            None => None,
            Some(e) => match transports.backend(e.kind, &e.base_url, &e.api_key_env, secrets)? {
                Some(b) => {
                    backends.insert(EMBEDDINGS_PROVIDER.to_owned(), b);
                    Some(EmbeddingRoute {
                        provider: EMBEDDINGS_PROVIDER.to_owned(),
                        model: e.model.clone(),
                        dimensions: e.dimensions,
                    })
                }
                None => None,
            },
        };
        Router::new(
            RouterConfig {
                caps: cfg.caps.clone(),
                roles: cfg.models.clone(),
                embeddings,
                kill,
            },
            prices,
            backends,
        )
        .with_pool(cfg.pool.clone()) // v2 Task 1: refuses an unpriced entry
    }
}
