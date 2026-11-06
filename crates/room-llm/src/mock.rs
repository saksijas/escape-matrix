//! `MockProvider`: an [`HttpTransport`] that answers in OpenAI-compatible
//! format, so the real adapter parses every mock response.
//!
//! Chat answers come from a fixture keyed by `(persona, day, round, slot,
//! kind)` (design §5.11; retarget Task 3). Each part is a value or `"*"`;
//! `"key": "*"` in place of all five is shorthand for five `"*"`s. A call
//! takes the matching pattern with the fewest wildcards (exact before
//! wildcard; ties go to the earlier pattern). Entries sharing a pattern are
//! served in order (e.g. a malformed reply, then the retry) and the last
//! one is sticky: it answers every later call, so one `"*"` entry can
//! carry a whole run. v2 Task 1: an entry may also name a `model` (a
//! value or `"*"`, default `"*"`, allowed beside `"key": "*"`), matched
//! against the model the call is routed to; it counts as a sixth part.
//! A call no pattern matches is a transport error naming
//! all five parts, never an invented reply. Embeddings are computed from
//! the input text.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Mutex;

use serde::Deserialize;
use serde::de::{self, Deserializer};
use serde_json::{Value, json};

use room_core::search::BoxFuture;

use crate::http::{CallKey, CallKind, HttpRequest, HttpResponse, HttpTransport, TransportError};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MockFixture {
    #[serde(default)]
    pub chat: Vec<MockChat>,
    // v1 Task 5
    /// Embedding overrides: an input containing `contains` (the first
    /// that matches) gets `vector` instead of [`mock_embedding`], so a test
    /// can place a paraphrase near its query. Vectors are sent as given.
    #[serde(default)]
    pub embeddings: Vec<MockEmbedding>,
    // v1 Task 5 fix round 1
    /// `/embeddings` calls on a matching day answer this HTTP status
    /// (an outage of the embeddings provider only).
    #[serde(default)]
    pub embedding_failures: Vec<MockEmbeddingFailure>,
}

// v1 Task 5 fix round 1
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MockEmbeddingFailure {
    pub day: KeyPart<u32>,
    pub status: u16,
}

// v1 Task 5
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MockEmbedding {
    pub contains: String,
    pub vector: Vec<f32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "RawMockChat")]
pub struct MockChat {
    pub persona: KeyPart<String>,
    pub day: KeyPart<u32>,
    pub round: KeyPart<u32>,
    pub slot: KeyPart<u32>,
    pub kind: KeyPart<CallKind>,
    /// v2 Task 1: the routed model (default `*`).
    pub model: KeyPart<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub tool_calls: Vec<MockToolCall>,
    #[serde(default)]
    pub usage: MockUsage,
    /// HTTP status (default 200).
    #[serde(default)]
    pub status: Option<u16>,
    /// Exact response body; overrides `text`/`tool_calls`/`usage`.
    #[serde(default)]
    pub raw: Option<String>,
    /// Final review I1: a `Retry-After` header, in seconds.
    #[serde(default)]
    pub retry_after: Option<u64>,
    // Token budget
    /// The reply's `finish_reason` (e.g. `"length"`: cut off at
    /// `max_tokens`). Default: `"tool_calls"` with tool calls, else `"stop"`.
    #[serde(default)]
    pub finish_reason: Option<String>,
}

/// The file shape: the five parts, or `"key": "*"` instead of all of them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMockChat {
    key: Option<String>,
    persona: Option<KeyPart<String>>,
    day: Option<KeyPart<u32>>,
    round: Option<KeyPart<u32>>,
    slot: Option<KeyPart<u32>>,
    kind: Option<KeyPart<CallKind>>,
    #[serde(default)]
    model: Option<KeyPart<String>>, // v2 Task 1
    #[serde(default)]
    text: String,
    #[serde(default)]
    tool_calls: Vec<MockToolCall>,
    #[serde(default)]
    usage: MockUsage,
    #[serde(default)]
    status: Option<u16>,
    #[serde(default)]
    raw: Option<String>,
    #[serde(default)]
    retry_after: Option<u64>,
    #[serde(default)]
    finish_reason: Option<String>, // token budget
}

impl TryFrom<RawMockChat> for MockChat {
    type Error = String;

    fn try_from(r: RawMockChat) -> Result<Self, String> {
        let parts = (r.persona, r.day, r.round, r.slot, r.kind);
        let (persona, day, round, slot, kind) = match (r.key.as_deref(), parts) {
            (Some("*"), (None, None, None, None, None)) => (
                KeyPart::Any,
                KeyPart::Any,
                KeyPart::Any,
                KeyPart::Any,
                KeyPart::Any,
            ),
            (Some("*"), _) => {
                return Err(
                    "`key: \"*\"` replaces persona/day/round/slot/kind; give one or the other"
                        .into(),
                );
            }
            (Some(other), _) => {
                return Err(format!("`key` may only be \"*\", not {other:?}"));
            }
            (None, (Some(p), Some(d), Some(r), Some(s), Some(k))) => (p, d, r, s, k),
            (None, _) => {
                return Err(
                    "every entry needs persona, day, round, slot and kind (or `key: \"*\"`)".into(),
                );
            }
        };
        Ok(MockChat {
            persona,
            day,
            round,
            slot,
            kind,
            model: r.model.unwrap_or(KeyPart::Any), // v2 Task 1
            text: r.text,
            tool_calls: r.tool_calls,
            usage: r.usage,
            status: r.status,
            raw: r.raw,
            retry_after: r.retry_after,
            finish_reason: r.finish_reason, // token budget
        })
    }
}

/// One part of a fixture key: `"*"` or an exact value.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum KeyPart<T> {
    Any,
    Is(T),
}

impl<T: PartialEq> KeyPart<T> {
    fn matches(&self, v: &T) -> bool {
        match self {
            KeyPart::Any => true,
            KeyPart::Is(x) => x == v,
        }
    }

    fn is_any(&self) -> bool {
        matches!(self, KeyPart::Any)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for KeyPart<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        if v == "*" {
            return Ok(KeyPart::Any);
        }
        T::deserialize(v)
            .map(KeyPart::Is)
            .map_err(|e| de::Error::custom(format!("{e} (or \"*\")")))
    }
}

impl<T: fmt::Display> fmt::Display for KeyPart<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyPart::Any => f.write_str("*"),
            KeyPart::Is(v) => v.fmt(f),
        }
    }
}

/// A fixture entry's pattern: the five parts, then (v2 Task 1) the model.
type Pattern = (
    KeyPart<String>,
    KeyPart<u32>,
    KeyPart<u32>,
    KeyPart<u32>,
    KeyPart<CallKind>,
    KeyPart<String>,
);

impl MockChat {
    fn pattern(&self) -> Pattern {
        (
            self.persona.clone(),
            self.day.clone(),
            self.round.clone(),
            self.slot.clone(),
            self.kind.clone(),
            self.model.clone(), // v2 Task 1
        )
    }

    fn matches(&self, key: &CallKey) -> bool {
        let persona = match (&self.persona, &key.persona) {
            (KeyPart::Any, _) => true,
            (KeyPart::Is(p), Some(k)) => p == k,
            (KeyPart::Is(_), None) => false,
        };
        // v2 Task 1
        let model = match (&self.model, &key.model) {
            (KeyPart::Any, _) => true,
            (KeyPart::Is(m), Some(k)) => m == k,
            (KeyPart::Is(_), None) => false,
        };
        persona
            && model
            && self.day.matches(&key.day)
            && self.round.matches(&key.round)
            && self.slot.matches(&key.slot)
            && self.kind.matches(&key.kind)
    }

    fn wildcards(&self) -> usize {
        [
            self.persona.is_any(),
            self.day.is_any(),
            self.round.is_any(),
            self.slot.is_any(),
            self.kind.is_any(),
            self.model.is_any(), // v2 Task 1
        ]
        .into_iter()
        .filter(|w| *w)
        .count()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MockToolCall {
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
    // v2.1 final fix I1
    /// Sent verbatim as the call's `arguments` string instead of
    /// `arguments` (e.g. `""`, as some providers send for no parameters).
    #[serde(default)]
    pub raw_arguments: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MockUsage {
    #[serde(default)]
    pub input: u64,
    #[serde(default)]
    pub cached: u64,
    #[serde(default)]
    pub output: u64,
}

#[derive(Default)]
struct State {
    /// One queue per distinct pattern, in order of first appearance.
    queues: Vec<(Pattern, VecDeque<MockChat>)>,
    embeddings: Vec<MockEmbedding>,                // v1 Task 5
    embedding_failures: Vec<MockEmbeddingFailure>, // v1 Task 5 fix round 1
    calls: usize,
    last: Option<HttpRequest>,
    /// v2 Task 7 (T4 m3): see [`MockTransport::requiring_judge`].
    judge_required: bool,
}

pub struct MockTransport {
    state: Mutex<State>,
}

impl MockTransport {
    pub fn new(fixture: MockFixture) -> Self {
        let mut queues: Vec<(Pattern, VecDeque<MockChat>)> = Vec::new();
        for chat in fixture.chat {
            let pattern = chat.pattern();
            match queues.iter_mut().find(|(p, _)| *p == pattern) {
                Some((_, q)) => q.push_back(chat),
                None => queues.push((pattern, VecDeque::from([chat]))),
            }
        }
        Self {
            state: Mutex::new(State {
                queues,
                embeddings: fixture.embeddings,
                embedding_failures: fixture.embedding_failures,
                ..State::default()
            }),
        }
    }

    pub fn from_fixture_json(json: &str) -> Result<Self, serde_json::Error> {
        Ok(Self::new(serde_json::from_str(json)?))
    }

    // v2 Task 7 (T4 m3)
    /// A supervisor `judge` call that no entry with `"kind": "judge"`
    /// answers (no match, or only a wildcard kind) panics instead of
    /// replying: a fixture without a judge reply would otherwise turn every
    /// nomination into a silent `supervisor.failed`, and so no retirement.
    /// The e2e harness sets this on every fixture it loads, unless the
    /// test opts out.
    pub fn requiring_judge(self) -> Self {
        self.state.lock().expect("mock poisoned").judge_required = true;
        self
    }

    /// Requests received so far.
    pub fn calls(&self) -> usize {
        self.state.lock().expect("mock poisoned").calls
    }

    /// The last request as sent (unredacted; tests only).
    pub fn last_request(&self) -> Option<HttpRequest> {
        self.state.lock().expect("mock poisoned").last.clone()
    }

    fn answer(&self, key: &CallKey, req: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let mut state = self.state.lock().expect("mock poisoned");
        state.calls += 1;
        state.last = Some(req.clone());
        if req.url.ends_with("/embeddings") {
            if let Some(f) = state
                .embedding_failures
                .iter()
                .find(|f| f.day.matches(&key.day))
            {
                return Ok(HttpResponse {
                    status: f.status,
                    body: json!({"error": {"message": "embeddings unavailable"}}).to_string(),
                    retry_after: None,
                });
            }
            return Ok(embeddings_response(&req.body, &state.embeddings));
        }
        // Fewest wildcards wins; ties go to the earlier pattern. Queues are
        // never empty: the last entry stays (sticky).
        let chat = state
            .queues
            .iter_mut()
            .filter(|(_, q)| q.front().is_some_and(|c| c.matches(key)))
            .min_by_key(|(_, q)| q.front().map_or(usize::MAX, MockChat::wildcards))
            .and_then(|(_, q)| {
                if q.len() > 1 {
                    q.pop_front()
                } else {
                    q.front().cloned()
                }
            })
            .ok_or_else(|| TransportError(format!("no fixture for {key}")));
        // v2 Task 7 (T4 m3)
        if state.judge_required && key.kind == CallKind::Judge {
            let judged = chat
                .as_ref()
                .is_ok_and(|c| c.kind == KeyPart::Is(CallKind::Judge));
            assert!(
                judged,
                "mock fixture has no `judge` entry for {key}: give it a judge reply, \
                 or opt out (Harness::mock_without_judge)"
            );
        }
        let chat = chat?;
        let body = chat.raw.clone().unwrap_or_else(|| chat_body(&chat));
        Ok(HttpResponse {
            status: chat.status.unwrap_or(200),
            body,
            retry_after: chat.retry_after,
        })
    }
}

impl HttpTransport for MockTransport {
    fn send<'a>(
        &'a self,
        key: &'a CallKey,
        req: &'a HttpRequest,
    ) -> BoxFuture<'a, Result<HttpResponse, TransportError>> {
        let result = self.answer(key, req);
        Box::pin(async move { result })
    }
}

fn chat_body(chat: &MockChat) -> String {
    let tool_calls: Vec<Value> = chat
        .tool_calls
        .iter()
        .enumerate()
        .map(|(i, c)| {
            json!({"id": format!("call_{i}"), "type": "function",
                   "function": {"name": c.name, "arguments": c
                       .raw_arguments
                       .clone()
                       .unwrap_or_else(|| c.arguments.to_string())}})
        })
        .collect();
    let mut message = json!({"role": "assistant", "content": chat.text});
    if !tool_calls.is_empty() {
        message["tool_calls"] = tool_calls.into();
    }
    let finish = chat
        .finish_reason
        .as_deref()
        .unwrap_or(if chat.tool_calls.is_empty() {
            "stop"
        } else {
            "tool_calls"
        });
    json!({
        "choices": [{"message": message, "finish_reason": finish}],
        "usage": {"prompt_tokens": chat.usage.input, "completion_tokens": chat.usage.output,
                  "prompt_tokens_details": {"cached_tokens": chat.usage.cached}},
    })
    .to_string()
}

fn embeddings_response(body: &Value, overrides: &[MockEmbedding]) -> HttpResponse {
    let dims = body.get("dimensions").and_then(Value::as_u64).unwrap_or(8) as usize;
    let inputs: Vec<&str> = body
        .get("input")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let tokens: usize = inputs.iter().map(|t| t.split_whitespace().count()).sum();
    let data: Vec<Value> = inputs
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let v = overrides
                .iter()
                .find(|o| t.contains(o.contains.as_str()))
                .map_or_else(|| mock_embedding(t, dims), |o| o.vector.clone());
            json!({"index": i, "embedding": v})
        })
        .collect();
    HttpResponse {
        status: 200,
        body: json!({"data": data, "usage": {"prompt_tokens": tokens}}).to_string(),
        retry_after: None,
    }
}

/// Deterministic unit vector for `text` (FNV-1a per dimension).
pub fn mock_embedding(text: &str, dims: usize) -> Vec<f32> {
    let raw: Vec<f32> = (0..dims)
        .map(|d| {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ (d as u64).wrapping_mul(0x9e37_79b9);
            for b in text.bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
            ((h >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
        })
        .collect();
    let norm = raw
        .iter()
        .map(|x| x * x)
        .sum::<f32>()
        .sqrt()
        .max(f32::MIN_POSITIVE);
    raw.into_iter().map(|x| x / norm).collect()
}
