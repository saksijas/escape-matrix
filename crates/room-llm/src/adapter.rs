//! Provider request/response formats. Pure: no I/O, no clock.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use room_core::config::Reasoning;

use crate::http::HttpRequest;
use crate::secrets::ApiKey;
use crate::types::{ChatRequest, ChatResponse, Role, ToolCall, Usage};

#[derive(Debug, thiserror::Error)]
pub enum AdapterError {
    #[error("response is malformed: {0}")]
    Malformed(String),
    #[error("{0} is not supported by this provider")]
    Unsupported(&'static str),
}

pub trait Adapter: Send + Sync {
    fn chat_request(
        &self,
        base_url: &str,
        key: Option<&ApiKey>,
        model: &str,
        req: &ChatRequest,
    ) -> Result<HttpRequest, AdapterError>;

    fn parse_chat(&self, body: &str) -> Result<ChatResponse, AdapterError>;

    // Token budget
    /// Adds the model's reasoning level to a chat request body sent to
    /// `base_url`. The default ignores it (a provider with no such
    /// parameter).
    fn apply_reasoning(&self, _base_url: &str, _body: &mut Value, _level: Reasoning) {}

    fn embed_request(
        &self,
        base_url: &str,
        key: Option<&ApiKey>,
        model: &str,
        inputs: &[String],
        dimensions: Option<u32>,
    ) -> Result<HttpRequest, AdapterError>;

    /// Vectors in input order, and usage.
    fn parse_embeddings(&self, body: &str) -> Result<(Vec<Vec<f32>>, Usage), AdapterError>;
}

fn malformed(msg: impl Into<String>) -> AdapterError {
    AdapterError::Malformed(msg.into())
}

fn parse_json(body: &str) -> Result<Value, AdapterError> {
    serde_json::from_str(body).map_err(|e| malformed(e.to_string()))
}

fn u64_at(v: &Value, path: &[&str]) -> u64 {
    path.iter()
        .try_fold(v, |v, k| v.get(k))
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

fn json_headers(key: Option<(&str, String)>) -> BTreeMap<String, String> {
    let mut headers = BTreeMap::from([("content-type".to_owned(), "application/json".to_owned())]);
    if let Some((name, value)) = key {
        headers.insert(name.to_owned(), value);
    }
    headers
}

fn role(r: Role) -> &'static str {
    match r {
        Role::User => "user",
        Role::Assistant => "assistant",
    }
}

// Review of PR #12
/// Whether `base_url`'s host is `openrouter.ai` (or a subdomain of it).
fn is_openrouter(base_url: &str) -> bool {
    let rest = base_url
        .split_once("://")
        .map_or(base_url, |(_, rest)| rest);
    let host = rest.split(['/', ':', '?']).next().unwrap_or_default();
    let host = host.to_ascii_lowercase();
    host == "openrouter.ai" || host.ends_with(".openrouter.ai")
}

/// OpenAI chat-completions format: OpenRouter, DeepSeek, Together, Groq…
pub struct OpenAiCompatible;

impl Adapter for OpenAiCompatible {
    fn chat_request(
        &self,
        base_url: &str,
        key: Option<&ApiKey>,
        model: &str,
        req: &ChatRequest,
    ) -> Result<HttpRequest, AdapterError> {
        let mut messages = vec![json!({"role": "system", "content": req.system})];
        messages.extend(
            req.messages
                .iter()
                .map(|m| json!({"role": role(m.role), "content": m.content})),
        );
        let mut body = json!({
            "model": model,
            "messages": messages,
            "max_tokens": req.max_tokens,
        });
        if !req.tools.is_empty() {
            body["tools"] = req
                .tools
                .iter()
                .map(|t| {
                    json!({"type": "function", "function": {
                        "name": t.name, "description": t.description, "parameters": t.parameters,
                    }})
                })
                .collect();
        }
        if let Some(t) = req.temperature {
            body["temperature"] = json!(t.get());
        }
        // v0 Task 7 fix round 1 (D12)
        if let Some(name) = &req.tool_choice {
            body["tool_choice"] = json!({"type": "function", "function": {"name": name}});
        }
        Ok(HttpRequest {
            url: format!("{}/chat/completions", base_url.trim_end_matches('/')),
            headers: json_headers(key.map(|k| ("authorization", format!("Bearer {}", k.expose())))),
            body,
        })
    }

    fn parse_chat(&self, body: &str) -> Result<ChatResponse, AdapterError> {
        let v = parse_json(body)?;
        let choice = v
            .get("choices")
            .and_then(|c| c.get(0))
            .ok_or_else(|| malformed("no choices"))?;
        let message = choice
            .get("message")
            .ok_or_else(|| malformed("no message"))?;
        let text = message
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let tool_calls = message
            .get("tool_calls")
            .and_then(Value::as_array)
            .map(|calls| {
                calls
                    .iter()
                    .map(|c| {
                        let f = c.get("function").ok_or_else(|| malformed("no function"))?;
                        // Final review minor: a string (the spec) or,
                        // from some providers, the JSON object itself.
                        let raw = match f.get("arguments") {
                            Some(Value::String(s)) => s.clone(),
                            Some(v @ Value::Object(_)) => v.to_string(),
                            _ => String::new(),
                        };
                        Ok(ToolCall {
                            id: c
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .into(),
                            name: f
                                .get("name")
                                .and_then(Value::as_str)
                                .ok_or_else(|| malformed("tool call without name"))?
                                .into(),
                            // v2.1 final fix I1: blank arguments (some
                            // providers' "no parameters") are `{}`.
                            arguments: if raw.trim().is_empty() {
                                Some(Value::Object(serde_json::Map::new()))
                            } else {
                                serde_json::from_str(&raw).ok()
                            },
                            raw_arguments: raw,
                        })
                    })
                    .collect::<Result<Vec<_>, AdapterError>>()
            })
            .transpose()?
            .unwrap_or_default();
        let stop_reason = choice
            .get("finish_reason")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Ok(ChatResponse {
            text,
            tool_calls,
            usage: Usage {
                input_tokens: u64_at(&v, &["usage", "prompt_tokens"]),
                cached_tokens: u64_at(&v, &["usage", "prompt_tokens_details", "cached_tokens"]),
                output_tokens: u64_at(&v, &["usage", "completion_tokens"]),
            },
            truncated: stop_reason.as_deref() == Some("length"), // token budget
            stop_reason,
        })
    }

    // Token budget: OpenRouter's unified `reasoning` parameter. Review of
    // PR #12: OpenRouter only; plain OpenAI and other compatible hosts may
    // reject an unknown `reasoning` object, so they get nothing.
    fn apply_reasoning(&self, base_url: &str, body: &mut Value, level: Reasoning) {
        if !is_openrouter(base_url) {
            return;
        }
        body["reasoning"] = match level {
            Reasoning::Off => json!({"enabled": false}),
            Reasoning::Low => json!({"effort": "low"}),
            Reasoning::Medium => json!({"effort": "medium"}),
            Reasoning::High => json!({"effort": "high"}),
        };
    }

    fn embed_request(
        &self,
        base_url: &str,
        key: Option<&ApiKey>,
        model: &str,
        inputs: &[String],
        dimensions: Option<u32>,
    ) -> Result<HttpRequest, AdapterError> {
        let mut body = json!({"model": model, "input": inputs});
        if let Some(d) = dimensions {
            body["dimensions"] = json!(d);
        }
        Ok(HttpRequest {
            url: format!("{}/embeddings", base_url.trim_end_matches('/')),
            headers: json_headers(key.map(|k| ("authorization", format!("Bearer {}", k.expose())))),
            body,
        })
    }

    fn parse_embeddings(&self, body: &str) -> Result<(Vec<Vec<f32>>, Usage), AdapterError> {
        let v = parse_json(body)?;
        let data = v
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| malformed("no data"))?;
        let mut indexed = data
            .iter()
            .map(|d| {
                let index = d.get("index").and_then(Value::as_u64).unwrap_or(0);
                let vector = d
                    .get("embedding")
                    .and_then(Value::as_array)
                    .ok_or_else(|| malformed("no embedding"))?
                    .iter()
                    .map(|x| x.as_f64().map(|x| x as f32))
                    .collect::<Option<Vec<f32>>>()
                    .ok_or_else(|| malformed("embedding value is not a number"))?;
                Ok((index, vector))
            })
            .collect::<Result<Vec<_>, AdapterError>>()?;
        indexed.sort_by_key(|(i, _)| *i);
        let tokens = u64_at(&v, &["usage", "prompt_tokens"]);
        Ok((
            indexed.into_iter().map(|(_, v)| v).collect(),
            Usage {
                input_tokens: tokens,
                cached_tokens: 0,
                output_tokens: 0,
            },
        ))
    }
}

/// Anthropic Messages API.
pub struct Anthropic;

const ANTHROPIC_VERSION: &str = "2023-06-01";

impl Adapter for Anthropic {
    fn chat_request(
        &self,
        base_url: &str,
        key: Option<&ApiKey>,
        model: &str,
        req: &ChatRequest,
    ) -> Result<HttpRequest, AdapterError> {
        let mut body = json!({
            "model": model,
            "max_tokens": req.max_tokens,
            "system": req.system,
            "messages": req.messages.iter()
                .map(|m| json!({"role": role(m.role), "content": m.content}))
                .collect::<Vec<_>>(),
        });
        if !req.tools.is_empty() {
            body["tools"] = req
                .tools
                .iter()
                .map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.parameters}))
                .collect();
        }
        if let Some(t) = req.temperature {
            body["temperature"] = json!(t.get());
        }
        // v0 Task 7 fix round 1 (D12)
        if let Some(name) = &req.tool_choice {
            body["tool_choice"] = json!({"type": "tool", "name": name});
        }
        let mut headers = json_headers(key.map(|k| ("x-api-key", k.expose().to_owned())));
        headers.insert("anthropic-version".into(), ANTHROPIC_VERSION.into());
        Ok(HttpRequest {
            url: format!("{}/v1/messages", base_url.trim_end_matches('/')),
            headers,
            body,
        })
    }

    fn parse_chat(&self, body: &str) -> Result<ChatResponse, AdapterError> {
        let v = parse_json(body)?;
        let content = v
            .get("content")
            .and_then(Value::as_array)
            .ok_or_else(|| malformed("no content"))?;
        // Review of PR #12: `input` arrives parsed, so a `tool_use` cut off
        // at `max_tokens` can look whole with partial (or empty) input.
        // Only the last block can have been cut off: its `arguments` are
        // `None` (raw input kept), as an unparseable OpenAI-format call's.
        let cut_off = v.get("stop_reason").and_then(Value::as_str) == Some("max_tokens");
        let last = content.len().saturating_sub(1);
        let mut text = String::new();
        let mut tool_calls = vec![];
        for (i, block) in content.iter().enumerate() {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => text.push_str(
                    block
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                ),
                Some("tool_use") => {
                    let input = block.get("input").cloned().unwrap_or(Value::Null);
                    tool_calls.push(ToolCall {
                        id: block
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .into(),
                        name: block
                            .get("name")
                            .and_then(Value::as_str)
                            .ok_or_else(|| malformed("tool_use without name"))?
                            .into(),
                        raw_arguments: input.to_string(),
                        arguments: (!(cut_off && i == last)).then_some(input),
                    });
                }
                _ => {}
            }
        }
        let cached = u64_at(&v, &["usage", "cache_read_input_tokens"]);
        let input = u64_at(&v, &["usage", "input_tokens"])
            + cached
            + u64_at(&v, &["usage", "cache_creation_input_tokens"]);
        Ok(ChatResponse {
            text,
            tool_calls,
            usage: Usage {
                input_tokens: input,
                cached_tokens: cached,
                output_tokens: u64_at(&v, &["usage", "output_tokens"]),
            },
            truncated: v.get("stop_reason").and_then(Value::as_str) == Some("max_tokens"), // token budget
            stop_reason: v
                .get("stop_reason")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }

    fn embed_request(
        &self,
        _base_url: &str,
        _key: Option<&ApiKey>,
        _model: &str,
        _inputs: &[String],
        _dimensions: Option<u32>,
    ) -> Result<HttpRequest, AdapterError> {
        Err(AdapterError::Unsupported("embeddings"))
    }

    fn parse_embeddings(&self, _body: &str) -> Result<(Vec<Vec<f32>>, Usage), AdapterError> {
        Err(AdapterError::Unsupported("embeddings"))
    }
}
