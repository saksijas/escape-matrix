//! `MockProvider`: an [`HttpTransport`] that answers in OpenAI-compatible
//! format, so the real adapter parses every mock response.
//!
//! Chat answers come from a fixture keyed by (persona, turn index); several
//! entries with the same key are served in order (e.g. a malformed reply,
//! then the retry). A missing entry is a transport error, never an invented
//! reply. Embeddings are computed from the input text.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde::Deserialize;
use serde_json::{Value, json};

use room_core::search::BoxFuture;

use crate::http::{CallKey, HttpRequest, HttpResponse, HttpTransport, TransportError};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MockFixture {
    #[serde(default)]
    pub chat: Vec<MockChat>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MockChat {
    pub persona: String,
    pub turn: u32,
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
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MockToolCall {
    pub name: String,
    pub arguments: Value,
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
    queues: BTreeMap<(String, u32), Vec<MockChat>>,
    calls: usize,
    last: Option<HttpRequest>,
}

pub struct MockTransport {
    state: Mutex<State>,
}

impl MockTransport {
    pub fn new(fixture: MockFixture) -> Self {
        let mut queues: BTreeMap<(String, u32), Vec<MockChat>> = BTreeMap::new();
        for chat in fixture.chat.into_iter().rev() {
            queues
                .entry((chat.persona.clone(), chat.turn))
                .or_default()
                .push(chat);
        }
        Self {
            state: Mutex::new(State {
                queues,
                ..State::default()
            }),
        }
    }

    pub fn from_fixture_json(json: &str) -> Result<Self, serde_json::Error> {
        Ok(Self::new(serde_json::from_str(json)?))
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
            return Ok(embeddings_response(&req.body));
        }
        let persona = key.persona.clone().unwrap_or_default();
        let turn = key.turn_index.unwrap_or(0);
        let chat = state
            .queues
            .get_mut(&(persona.clone(), turn))
            .and_then(Vec::pop)
            .ok_or_else(|| TransportError(format!("mock: no fixture for ({persona}, {turn})")))?;
        let body = chat.raw.clone().unwrap_or_else(|| chat_body(&chat));
        Ok(HttpResponse {
            status: chat.status.unwrap_or(200),
            body,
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
                   "function": {"name": c.name, "arguments": c.arguments.to_string()}})
        })
        .collect();
    let mut message = json!({"role": "assistant", "content": chat.text});
    if !tool_calls.is_empty() {
        message["tool_calls"] = tool_calls.into();
    }
    json!({
        "choices": [{"message": message,
                     "finish_reason": if chat.tool_calls.is_empty() { "stop" } else { "tool_calls" }}],
        "usage": {"prompt_tokens": chat.usage.input, "completion_tokens": chat.usage.output,
                  "prompt_tokens_details": {"cached_tokens": chat.usage.cached}},
    })
    .to_string()
}

fn embeddings_response(body: &Value) -> HttpResponse {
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
        .map(|(i, t)| json!({"index": i, "embedding": mock_embedding(t, dims)}))
        .collect();
    HttpResponse {
        status: 200,
        body: json!({"data": data, "usage": {"prompt_tokens": tokens}}).to_string(),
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
