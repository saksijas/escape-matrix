use serde::{Deserialize, Serialize};
use serde_json::Value;

use room_core::json::Finite;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: String,
}

/// A tool the model may call; `parameters` is a JSON schema.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    pub system: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
    /// Clamped to `caps.max_tokens_per_call` by the router.
    pub max_tokens: u32,
    pub temperature: Option<Finite>,
    /// v0 Task 7 fix round 1 (ruling D12): the name of a tool the model
    /// must call (structured calls such as the end-of-day reflection).
    /// `None` leaves the choice to the model (ordinary turns).
    pub tool_choice: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Exactly as the model sent it.
    pub raw_arguments: String,
    /// `None` when `raw_arguments` is not valid JSON (the turn retries once; v0 Task 5).
    pub arguments: Option<Value>,
}

/// `input_tokens` includes `cached_tokens`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatResponse {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Usage,
    pub stop_reason: Option<String>,
    // Token budget
    /// The reply was cut off at its `max_tokens` (OpenAI-compatible
    /// `finish_reason: "length"`, Anthropic `stop_reason: "max_tokens"`).
    pub truncated: bool,
}
