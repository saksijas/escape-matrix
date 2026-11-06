use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use room_core::search::BoxFuture;
use serde::Deserialize;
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
    /// Final review I1 (D39): the `Retry-After` header in whole seconds,
    /// when the provider sent one in that form (an HTTP-date is ignored).
    pub retry_after: Option<u64>,
}

// Final review I1
/// `Retry-After` as delay-seconds; `None` when absent or not a number.
pub fn retry_after_secs(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("transport: {0}")]
pub struct TransportError(pub String);

// retarget Task 3: the five-part call key (design §5.11).

/// What a model call is for. Part of the mock fixture key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallKind {
    #[default]
    Turn,
    Challenge,
    Reflect,
    Distill,
    Blend,
    Mutate,
    Vote,
    // v1 Task 7: the drift auditor's call.
    Audit,
    // Chronicler: the daily story's call.
    Chronicle,
    // v2 Task 4 (design v2 §5.4): the supervisor's verdict on a nominee.
    Judge,
}

impl CallKind {
    pub const ALL: [CallKind; 10] = [
        CallKind::Turn,
        CallKind::Challenge,
        CallKind::Reflect,
        CallKind::Distill,
        CallKind::Blend,
        CallKind::Mutate,
        CallKind::Vote,
        CallKind::Audit,     // v1 Task 7
        CallKind::Chronicle, // chronicler
        CallKind::Judge,     // v2 Task 4
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            CallKind::Turn => "turn",
            CallKind::Challenge => "challenge",
            CallKind::Reflect => "reflect",
            CallKind::Distill => "distill",
            CallKind::Blend => "blend",
            CallKind::Mutate => "mutate",
            CallKind::Vote => "vote",
            CallKind::Audit => "audit",         // v1 Task 7
            CallKind::Chronicle => "chronicle", // chronicler
            CallKind::Judge => "judge",         // v2 Task 4
        }
    }
}

impl CallKind {
    // v2 Task 1 (design v2 §5.3, D48)
    /// Whether a persona's call of this kind goes to its gene. Persona-owned
    /// calls do: its turns (and challenge turns), its end-of-day reflection
    /// (which carries the philosophy rewrite) and its own forced tools
    /// (`reflect`; `vote` if it ever gets its own call). System calls keep
    /// their roles: distillation, the auditor, the birth blend and the
    /// random mutation (a `system/mutation` act on the persona, not its own
    /// call). Embeddings never go through a chat route.
    pub fn uses_gene(self) -> bool {
        match self {
            CallKind::Turn | CallKind::Challenge | CallKind::Reflect | CallKind::Vote => true,
            CallKind::Distill | CallKind::Blend | CallKind::Mutate | CallKind::Audit => false,
            // Rebase onto main (V-R8): the chronicler is a system call on
            // the moderator role, never a gene.
            CallKind::Chronicle => false,
            // v2 Task 4 (D46, D48): the supervisor's call on its own role,
            // never the nominee's gene, which it must not even see.
            CallKind::Judge => false,
        }
    }
}

impl fmt::Display for CallKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Which persona, day, round, slot and kind a call belongs to. Real
/// transports ignore it; the mock uses it to pick a canned response.
/// `slot` is the position within the round, so a challenge turn in the same
/// round does not collide.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CallKey {
    pub persona: Option<String>,
    pub day: u32,
    pub round: u32,
    pub slot: u32,
    pub kind: CallKind,
    /// v2 Task 1 (design v2 §5.3): the model the call goes to, so a mock
    /// can answer two models differently. Left out of [`fmt::Display`], so
    /// a recorded "no fixture" error reads as before.
    pub model: Option<String>,
}

impl fmt::Display for CallKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "persona={} day={} round={} slot={} kind={}",
            self.persona.as_deref().unwrap_or("<none>"),
            self.day,
            self.round,
            self.slot,
            self.kind
        )
    }
}

/// POSTs JSON.
pub trait HttpTransport: Send + Sync {
    fn send<'a>(
        &'a self,
        key: &'a CallKey,
        req: &'a HttpRequest,
    ) -> BoxFuture<'a, Result<HttpResponse, TransportError>>;
}

// v0 Task 11
/// GETs a URL (web search). Separate from [`HttpTransport`], which POSTs
/// JSON for model calls.
pub trait HttpGet: Send + Sync {
    fn get<'a>(
        &'a self,
        url: &'a str,
        headers: &'a BTreeMap<String, String>,
    ) -> BoxFuture<'a, Result<HttpResponse, TransportError>>;
}

const SECRET_HEADERS: [&str; 7] = [
    "authorization",
    "x-api-key",
    "api-key",
    "x-goog-api-key",
    "proxy-authorization",
    "cookie",
    // v0 Task 12: Brave search's auth header.
    "x-subscription-token",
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

// retarget Task 3: the real transport.

/// POSTs over HTTPS with `reqwest` (rustls, `ring` provider). Proxies from
/// the environment are ignored: calls go straight to the configured
/// `base_url`.
pub struct ReqwestTransport {
    client: reqwest::Client,
}

impl ReqwestTransport {
    /// `timeout` bounds each whole request (connect + send + body).
    pub fn new(timeout: Duration) -> Result<Self, TransportError> {
        // Process-wide default; an `Err` means one is already installed.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .no_proxy()
            .build()
            .map_err(|e| TransportError(format!("build http client: {e}")))?;
        Ok(Self { client })
    }
}

impl HttpTransport for ReqwestTransport {
    fn send<'a>(
        &'a self,
        _key: &'a CallKey,
        req: &'a HttpRequest,
    ) -> BoxFuture<'a, Result<HttpResponse, TransportError>> {
        Box::pin(async move {
            let body = serde_json::to_vec(&req.body)
                .map_err(|e| TransportError(format!("encode body: {e}")))?;
            let mut builder = self.client.post(&req.url).body(body);
            for (k, v) in &req.headers {
                builder = builder.header(k, v);
            }
            let resp = builder
                .send()
                .await
                .map_err(|e| TransportError(e.to_string()))?;
            let status = resp.status().as_u16();
            let retry_after = retry_after_secs(resp.headers());
            let body = resp
                .text()
                .await
                .map_err(|e| TransportError(e.to_string()))?;
            Ok(HttpResponse {
                status,
                body,
                retry_after,
            })
        })
    }
}

// v0 Task 11
impl HttpGet for ReqwestTransport {
    fn get<'a>(
        &'a self,
        url: &'a str,
        headers: &'a BTreeMap<String, String>,
    ) -> BoxFuture<'a, Result<HttpResponse, TransportError>> {
        Box::pin(async move {
            let mut builder = self.client.get(url);
            for (k, v) in headers {
                builder = builder.header(k, v);
            }
            let resp = builder
                .send()
                .await
                .map_err(|e| TransportError(e.to_string()))?;
            let status = resp.status().as_u16();
            let retry_after = retry_after_secs(resp.headers());
            let body = resp
                .text()
                .await
                .map_err(|e| TransportError(e.to_string()))?;
            Ok(HttpResponse {
                status,
                body,
                retry_after,
            })
        })
    }
}
