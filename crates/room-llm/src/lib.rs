//! Model providers, router, embedder and mock provider (v0 Task 5).
//!
//! Adapters are pure: they build an [`HttpRequest`] and parse a response
//! body. An [`HttpTransport`] sends it. The [`Router`] checks the outer
//! hard caps, records every call as `model.request` / `model.response`
//! (headers redacted) and prices it.

mod adapter;
mod http;
mod mock;
mod price;
mod router;
mod secrets;
mod types;

pub use adapter::{Adapter, AdapterError, Anthropic, OpenAiCompatible};
pub use http::{CallKey, HttpRequest, HttpResponse, HttpTransport, TransportError, redact};
pub use mock::{MockFixture, MockTransport, mock_embedding};
pub use price::{Price, PriceError, PriceTable};
pub use router::{
    Backend, CallContext, ChatOutcome, EmbedOutcome, EmbeddingRoute, Router, RouterConfig,
    RouterError,
};
pub use secrets::{ApiKey, Secrets};
pub use types::{ChatRequest, ChatResponse, Message, Role, ToolCall, ToolSpec, Usage};
