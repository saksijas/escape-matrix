//! Web search boundary (plan Decision 2). Task 6's Brave adapter and the
//! Task 12a fake both implement [`WebSearch`].
//!
//! Results are untrusted data: callers store `raw` verbatim and delimit
//! hits as untrusted when they put them in a prompt.

use std::future::Future;
use std::pin::Pin;

use serde::{Deserialize, Serialize};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchRequest {
    pub query: String,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchResponse {
    pub provider: String,
    /// The provider's response body, verbatim.
    pub raw: String,
    pub hits: Vec<SearchHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// Messages must never contain the API key or request headers.
#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("search rate limit reached")]
    RateLimited,
    #[error("search provider returned HTTP {status}")]
    Http { status: u16, body: String },
    #[error("search request failed: {0}")]
    Transport(String),
    #[error("search response did not parse: {0}")]
    Malformed(String),
}

pub trait WebSearch: Send + Sync {
    fn search<'a>(
        &'a self,
        req: &'a SearchRequest,
    ) -> BoxFuture<'a, Result<SearchResponse, SearchError>>;
}
