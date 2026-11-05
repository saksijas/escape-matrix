use std::collections::BTreeMap;

use room_core::search::BoxFuture;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct HttpRequest {
    pub url: String,
    /// May hold an API key; record only [`redact`]ed copies.
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("transport: {0}")]
pub struct TransportError(pub String);

/// Which persona and turn a call belongs to. Real transports ignore it; the
/// mock uses it to pick a canned response.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CallKey {
    pub persona: Option<String>,
    pub turn_index: Option<u32>,
}

/// POSTs JSON. A real (reqwest) transport arrives with `room start`.
pub trait HttpTransport: Send + Sync {
    fn send<'a>(
        &'a self,
        key: &'a CallKey,
        req: &'a HttpRequest,
    ) -> BoxFuture<'a, Result<HttpResponse, TransportError>>;
}

const SECRET_HEADERS: [&str; 6] = [
    "authorization",
    "x-api-key",
    "api-key",
    "x-goog-api-key",
    "proxy-authorization",
    "cookie",
];

/// A copy safe to record: auth headers, and any header whose value
/// contains one of `secrets`, become `[redacted]`.
pub fn redact(headers: &BTreeMap<String, String>, secrets: &[&str]) -> BTreeMap<String, String> {
    headers
        .iter()
        .map(|(k, v)| {
            let secret = SECRET_HEADERS.contains(&k.to_ascii_lowercase().as_str())
                || secrets.iter().any(|s| !s.is_empty() && v.contains(s));
            let v = if secret {
                "[redacted]".to_owned()
            } else {
                v.clone()
            };
            (k.clone(), v)
        })
        .collect()
}
