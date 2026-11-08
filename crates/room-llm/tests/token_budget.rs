//! Token budget: automatic escalation when a reply is cut off at its
//! `max_tokens`, and per-model reasoning control (first paid run: reasoning
//! models spent their whole output budget thinking).
//!
//! Ways it can fail, each covered below:
//! - A truncated reply (`finish_reason: "length"`, Anthropic
//!   `stop_reason: "max_tokens"`) is not recognised, so it is never retried.
//! - The retry goes out at the same budget, or past `max_tokens_per_call`.
//! - The retry is not recorded as its own request/response pair, does not
//!   say why it was sent, or is not caused by the truncated response.
//! - The retry skips the budget gate, or reserves the smaller estimate, so
//!   a cap can be crossed by the larger attempt.
//! - A call escalates more than once, or escalates at the cap.
//! - A forced tool call that arrived whole is escalated anyway.
//! - `reasoning` is not sent, is sent in the wrong shape, is sent when
//!   absent, or leaks into a provider that does not take it (review of PR
//!   #12: only OpenRouter gets it, not every OpenAI-compatible host).
//! - (review of PR #12) A failed escalation (clamped, malformed twice)
//!   throws away the paid cut-off reply and pauses the room, which then
//!   pays for the base call again on resume.
//! - (review of PR #12) An Anthropic `tool_use` cut off at `max_tokens`
//!   arrives with partial `input` (already parsed, so it looks whole) and
//!   is accepted instead of escalated.

use std::sync::Arc;

use room_core::config::{Caps, ModelRef, Reasoning};
use room_core::event::{Actor, Event};
use room_core::id::{PersonaId, SeqIdGen, SessionId};
use room_core::kinds::{EventKind, ModelRequest};
use room_core::time::{FakeClock, Timestamp};
use room_llm::*;
use room_store::{SharedStore, Store};
use room_tools::KillSwitch;
use serde_json::{Value, json};
use tempfile::TempDir;

const REFLECT_ARGS: &str =
    r#"{"memories": [{"kind": "episodic", "text": "We spoke.", "importance": 5}]}"#;

/// Round 1: cut off with no tool call, then a whole reflect call.
/// Round 2: text cut off, then whole text. Round 3: always cut off.
/// Round 4: a whole reflect call, though `length` (the args parsed).
fn fixture() -> String {
    format!(
        r#"{{"chat": [
  {{"persona": "moderator", "day": 1, "round": 1, "slot": 0, "kind": "reflect",
   "text": "", "finish_reason": "length", "usage": {{"input": 900, "output": 1024}}}},
  {{"persona": "moderator", "day": 1, "round": 1, "slot": 0, "kind": "reflect",
   "text": "", "tool_calls": [{{"name": "reflect", "arguments": {REFLECT_ARGS}}}],
   "usage": {{"input": 900, "output": 1500}}}},
  {{"persona": "moderator", "day": 1, "round": 2, "slot": 0, "kind": "turn",
   "text": "I think the digest", "finish_reason": "length",
   "usage": {{"input": 900, "output": 512}}}},
  {{"persona": "moderator", "day": 1, "round": 2, "slot": 0, "kind": "turn",
   "text": "I think the digest should ship.", "usage": {{"input": 900, "output": 600}}}},
  {{"persona": "moderator", "day": 1, "round": 3, "slot": 0, "kind": "reflect",
   "text": "", "finish_reason": "length", "usage": {{"input": 900, "output": 1024}}}},
  {{"persona": "moderator", "day": 1, "round": 4, "slot": 0, "kind": "reflect",
   "text": "", "tool_calls": [{{"name": "reflect", "arguments": {REFLECT_ARGS}}}],
   "finish_reason": "length", "usage": {{"input": 900, "output": 1024}}}}
]}}"#
    )
}

fn prices() -> PriceTable {
    PriceTable::from_json(
        r#"{"models": [{"provider": "mock", "model": "mock-1", "input_per_mtok": 1.0,
           "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false}]}"#,
    )
    .unwrap()
}

struct Rig {
    store: SharedStore,
    gate: BudgetGate,
    mock: Arc<MockTransport>,
    router: Router,
    _dir: TempDir,
}

fn rig(max_tokens_per_call: u32, room_day_usd: f64, reasoning: Option<Reasoning>) -> Rig {
    rig_at(
        max_tokens_per_call,
        room_day_usd,
        reasoning,
        OPENROUTER,
        Arc::new(OpenAiCompatible),
        &fixture(),
    )
}

/// The mock answers whatever the URL; the base URL decides only what the
/// adapter puts in the body (OpenRouter gets `reasoning`).
const OPENROUTER: &str = "https://openrouter.ai/api/v1";

fn rig_at(
    max_tokens_per_call: u32,
    room_day_usd: f64,
    reasoning: Option<Reasoning>,
    base_url: &str,
    adapter: Arc<dyn Adapter>,
    fixture: &str,
) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let kill = Arc::new(KillSwitch::new(dir.path().join("KILL")));
    let clock = Arc::new(FakeClock::new(
        Timestamp::parse_rfc3339("2026-11-06T09:00:00Z").unwrap(),
        10,
    ));
    let store = SharedStore::new(Store::open_in_memory(clock, Arc::new(SeqIdGen::new())).unwrap());
    let gate = BudgetGate::new(
        store.clone(),
        GateCaps {
            weekly_usd_cap: 75.0,
            usd_per_day: 5.0,
            usd_per_room_day: room_day_usd,
            room_soft_usd_per_day: room_day_usd,
            split: false,
        },
    );
    let mock = Arc::new(MockTransport::from_fixture_json(fixture).unwrap());
    let router = Router::new(
        RouterConfig {
            caps: Caps {
                weekly_usd_cap: 75.0,
                usd_per_day: 5.0,
                usd_per_room_day: room_day_usd,
                max_tokens_per_call,
                search_calls_per_hour: 20,
                search_calls_per_month: None,
            },
            roles: [(
                "moderator".to_owned(),
                ModelRef {
                    provider: "mock".into(),
                    model: "mock-1".into(),
                    reasoning,
                },
            )]
            .into(),
            embeddings: None,
            kill,
        },
        prices(),
        [(
            "mock".to_owned(),
            Backend {
                adapter,
                transport: mock.clone(),
                base_url: base_url.into(),
                key: None,
            },
        )]
        .into(),
    );
    Rig {
        store,
        gate,
        mock,
        router,
        _dir: dir,
    }
}

fn ctx(round: u32, kind: CallKind) -> CallContext {
    CallContext {
        actor: Actor::moderator("moderator", 1),
        session_id: Some(SessionId::new("room-tokens")),
        group_id: None,
        turn_id: None,
        caused_by: None,
        persona: Some(PersonaId::new("moderator")),
        day: 1,
        round,
        slot: 0,
        kind,
    }
}

/// A forced `reflect` call at `max_tokens`.
fn forced(max_tokens: u32) -> ChatRequest {
    ChatRequest {
        system: "You are the Moderator.".into(),
        messages: vec![Message {
            role: Role::User,
            content: "Reflect now.".into(),
        }],
        tools: vec![ToolSpec {
            name: "reflect".into(),
            description: "Write memories".into(),
            parameters: json!({"type": "object"}),
        }],
        max_tokens,
        temperature: None,
        tool_choice: Some("reflect".into()),
    }
}

/// An ordinary turn at `max_tokens`.
fn plain(max_tokens: u32) -> ChatRequest {
    ChatRequest {
        tools: vec![],
        tool_choice: None,
        ..forced(max_tokens)
    }
}

fn events(store: &SharedStore) -> Vec<Event> {
    store.lock().events(None).unwrap()
}

fn requests(store: &SharedStore) -> Vec<(Event, ModelRequest)> {
    events(store)
        .into_iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => Some((e.clone(), r.clone())),
            _ => None,
        })
        .collect()
}

fn reserved(store: &SharedStore) -> Vec<f64> {
    events(store)
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::BudgetReserved(r) => Some(r.usd.get()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_truncated_forced_call_is_retried_once_at_double_the_budget() {
    let r = rig(4096, 2.0, None);
    let out = r
        .router
        .chat(
            &r.gate,
            &ctx(1, CallKind::Reflect),
            "moderator",
            forced(1024),
        )
        .await
        .unwrap();
    assert_eq!(out.response.tool_calls[0].name, "reflect");
    assert!(!out.response.truncated);
    assert_eq!(r.mock.calls(), 2);

    let ev = events(&r.store);
    let pairs: Vec<&str> = ev
        .iter()
        .map(|e| e.body.name())
        .filter(|k| k.starts_with("model."))
        .collect();
    assert_eq!(
        pairs,
        [
            "model.request",
            "model.response",
            "model.request",
            "model.response"
        ]
    );
    let reqs = requests(&r.store);
    assert_eq!(reqs[0].1.body["max_tokens"], 1024);
    assert_eq!(reqs[0].1.retry_reason, None);
    assert_eq!(reqs[1].1.body["max_tokens"], 2048);
    assert_eq!(reqs[1].1.retry_reason.as_deref(), Some("truncated"));
    // Otherwise the same request.
    let strip = |b: &Value| {
        let mut b = b.clone();
        b.as_object_mut().unwrap().remove("max_tokens");
        b
    };
    assert_eq!(strip(&reqs[0].1.body), strip(&reqs[1].1.body));
    // Caused by the truncated response.
    let first_response = ev
        .iter()
        .find(|e| matches!(e.body, EventKind::ModelResponse(_)))
        .unwrap();
    assert_eq!(reqs[1].0.caused_by.as_ref(), Some(&first_response.id));
    assert_eq!(out.request_event, reqs[1].0.id);
    // Each attempt reserved through the gate; the retry its larger estimate.
    let usd = reserved(&r.store);
    assert_eq!(usd.len(), 2, "{usd:?}");
    assert!(usd[1] > usd[0], "{usd:?}");
}

#[tokio::test]
async fn cut_off_text_is_escalated_too() {
    let r = rig(4096, 2.0, None);
    let out = r
        .router
        .chat(&r.gate, &ctx(2, CallKind::Turn), "moderator", plain(1024))
        .await
        .unwrap();
    assert_eq!(out.response.text, "I think the digest should ship.");
    let reqs = requests(&r.store);
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[1].1.body["max_tokens"], 2048);
}

#[tokio::test]
async fn the_escalation_is_capped_at_max_tokens_per_call() {
    let r = rig(1536, 2.0, None);
    r.router
        .chat(
            &r.gate,
            &ctx(1, CallKind::Reflect),
            "moderator",
            forced(1024),
        )
        .await
        .unwrap();
    let reqs = requests(&r.store);
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[1].1.body["max_tokens"], 1536);
}

#[tokio::test]
async fn a_truncation_at_the_cap_does_not_escalate() {
    let r = rig(2048, 2.0, None);
    // Asked for more than the cap: clamped to it, so nothing is left.
    let out = r
        .router
        .chat(
            &r.gate,
            &ctx(3, CallKind::Reflect),
            "moderator",
            forced(8000),
        )
        .await
        .unwrap();
    assert!(out.response.truncated);
    assert_eq!(r.mock.calls(), 1);
    let reqs = requests(&r.store);
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].1.body["max_tokens"], 2048);
}

#[tokio::test]
async fn a_call_escalates_at_most_once() {
    let r = rig(8192, 2.0, None);
    let out = r
        .router
        .chat(
            &r.gate,
            &ctx(3, CallKind::Reflect),
            "moderator",
            forced(1024),
        )
        .await
        .unwrap();
    // Still cut off at 2048: returned as is (the caller decides), not
    // escalated again to 4096.
    assert!(out.response.truncated);
    assert_eq!(r.mock.calls(), 2);
    let budgets: Vec<Value> = requests(&r.store)
        .iter()
        .map(|(_, q)| q.body["max_tokens"].clone())
        .collect();
    assert_eq!(budgets, [json!(1024), json!(2048)]);
}

#[tokio::test]
async fn a_whole_forced_call_is_not_escalated() {
    let r = rig(4096, 2.0, None);
    let out = r
        .router
        .chat(
            &r.gate,
            &ctx(4, CallKind::Reflect),
            "moderator",
            forced(1024),
        )
        .await
        .unwrap();
    assert!(out.response.truncated);
    assert!(out.response.tool_calls[0].arguments.is_some());
    assert_eq!(r.mock.calls(), 1);
}

#[tokio::test]
async fn a_clamped_escalation_returns_the_paid_cut_off_reply() {
    // 1024 output tokens at $5/M ≈ $0.0051 fits a $0.008 room day; the
    // 2048-token retry (≈ $0.0102) does not, so it is clamped unsent and
    // the first (recorded, billed) reply comes back, still cut off: the
    // caller fails the call cleanly instead of pausing the room.
    let r = rig(4096, 0.008, None);
    let out = r
        .router
        .chat(
            &r.gate,
            &ctx(1, CallKind::Reflect),
            "moderator",
            forced(1024),
        )
        .await
        .unwrap();
    assert!(out.response.truncated);
    assert!(out.response.tool_calls.is_empty());
    assert_eq!(r.mock.calls(), 1, "the escalation was sent past the cap");
    let ev = events(&r.store);
    assert!(
        ev.iter()
            .any(|e| matches!(e.body, EventKind::BudgetClamped(_))),
        "the clamp is still recorded"
    );
    let reqs = requests(&r.store);
    assert_eq!(reqs.len(), 1);
    assert_eq!(out.request_event, reqs[0].0.id);
}

#[tokio::test]
async fn a_malformed_escalation_returns_the_paid_cut_off_reply() {
    let fixture = r#"{"chat": [
  {"persona": "moderator", "day": 1, "round": 1, "slot": 0, "kind": "reflect",
   "text": "", "finish_reason": "length", "usage": {"input": 900, "output": 1024}},
  {"persona": "moderator", "day": 1, "round": 1, "slot": 0, "kind": "reflect",
   "raw": "<html>overloaded</html>"}
]}"#;
    let r = rig_at(
        4096,
        2.0,
        None,
        OPENROUTER,
        Arc::new(OpenAiCompatible),
        fixture,
    );
    let out = r
        .router
        .chat(
            &r.gate,
            &ctx(1, CallKind::Reflect),
            "moderator",
            forced(1024),
        )
        .await
        .unwrap();
    assert!(out.response.truncated);
    // Base call, escalation, its one malformed-body retry.
    assert_eq!(r.mock.calls(), 3);
    assert_eq!(out.request_event, requests(&r.store)[0].0.id);
}

#[tokio::test]
async fn a_cut_off_anthropic_tool_use_is_escalated_not_accepted() {
    let cut = json!({
        "content": [{"type": "tool_use", "id": "tu_1", "name": "reflect",
                     "input": {"memories": [{"kind": "episodic"}]}}],
        "stop_reason": "max_tokens",
        "usage": {"input_tokens": 900, "output_tokens": 1024}
    })
    .to_string();
    let whole = json!({
        "content": [{"type": "tool_use", "id": "tu_2", "name": "reflect",
                     "input": serde_json::from_str::<Value>(REFLECT_ARGS).unwrap()}],
        "stop_reason": "tool_use",
        "usage": {"input_tokens": 900, "output_tokens": 1500}
    })
    .to_string();
    let fixture = json!({"chat": [
        {"persona": "moderator", "day": 1, "round": 1, "slot": 0, "kind": "reflect", "raw": cut},
        {"persona": "moderator", "day": 1, "round": 1, "slot": 0, "kind": "reflect", "raw": whole}
    ]})
    .to_string();
    let r = rig_at(
        4096,
        2.0,
        None,
        "https://api.anthropic.com",
        Arc::new(Anthropic),
        &fixture,
    );
    let out = r
        .router
        .chat(
            &r.gate,
            &ctx(1, CallKind::Reflect),
            "moderator",
            forced(1024),
        )
        .await
        .unwrap();
    assert_eq!(r.mock.calls(), 2, "the partial tool_use was accepted");
    assert_eq!(out.response.tool_calls[0].id, "tu_2");
    let reqs = requests(&r.store);
    assert_eq!(reqs[1].1.body["max_tokens"], 2048);
    assert_eq!(reqs[1].1.retry_reason.as_deref(), Some("truncated"));
}

#[test]
fn anthropic_marks_a_cut_off_last_tool_use_unusable() {
    let body = json!({
        "content": [
            {"type": "tool_use", "id": "a", "name": "vote", "input": {"choice": "yes"}},
            {"type": "tool_use", "id": "b", "name": "reflect", "input": {"memories": []}}
        ],
        "stop_reason": "max_tokens"
    });
    let resp = Anthropic.parse_chat(&body.to_string()).unwrap();
    // Only the last block can have been cut off; its raw input is kept.
    assert!(resp.tool_calls[0].arguments.is_some());
    assert_eq!(resp.tool_calls[1].arguments, None);
    assert_eq!(resp.tool_calls[1].raw_arguments, r#"{"memories":[]}"#);
    let done = json!({
        "content": [{"type": "tool_use", "id": "b", "name": "reflect", "input": {"memories": []}}],
        "stop_reason": "tool_use"
    });
    let resp = Anthropic.parse_chat(&done.to_string()).unwrap();
    assert!(resp.tool_calls[0].arguments.is_some());
}

#[test]
fn both_adapters_parse_truncation() {
    let oa = OpenAiCompatible
        .parse_chat(
            &json!({"choices": [{"message": {"content": "cut"}, "finish_reason": "length"}]})
                .to_string(),
        )
        .unwrap();
    assert!(oa.truncated);
    let done = OpenAiCompatible
        .parse_chat(
            &json!({"choices": [{"message": {"content": "ok"}, "finish_reason": "stop"}]})
                .to_string(),
        )
        .unwrap();
    assert!(!done.truncated);
    let an = Anthropic
        .parse_chat(
            &json!({"content": [{"type": "text", "text": "cut"}], "stop_reason": "max_tokens"})
                .to_string(),
        )
        .unwrap();
    assert!(an.truncated);
    let an_done = Anthropic
        .parse_chat(
            &json!({"content": [{"type": "text", "text": "ok"}], "stop_reason": "end_turn"})
                .to_string(),
        )
        .unwrap();
    assert!(!an_done.truncated);
}

async fn recorded_body(reasoning: Option<Reasoning>) -> Value {
    let r = rig(4096, 2.0, reasoning);
    r.router
        .chat(&r.gate, &ctx(2, CallKind::Turn), "moderator", plain(1024))
        .await
        .unwrap();
    requests(&r.store)[0].1.body.clone()
}

#[tokio::test]
async fn reasoning_is_sent_and_recorded_in_openrouter_form() {
    let off = recorded_body(Some(Reasoning::Off)).await;
    assert_eq!(off["reasoning"], json!({"enabled": false}));
    for (level, effort) in [
        (Reasoning::Low, "low"),
        (Reasoning::Medium, "medium"),
        (Reasoning::High, "high"),
    ] {
        let body = recorded_body(Some(level)).await;
        assert_eq!(body["reasoning"], json!({"effort": effort}));
    }
    let absent = recorded_body(None).await;
    assert!(absent.get("reasoning").is_none(), "{absent}");
}

#[tokio::test]
async fn reasoning_is_only_sent_to_openrouter() {
    for host in [
        "https://api.openai.com/v1",
        "https://api.deepseek.com",
        "https://evil.example/openrouter.ai",
        "https://openrouter.ai.evil.example/v1",
    ] {
        let r = rig_at(
            4096,
            2.0,
            Some(Reasoning::Off),
            host,
            Arc::new(OpenAiCompatible),
            &fixture(),
        );
        r.router
            .chat(&r.gate, &ctx(2, CallKind::Turn), "moderator", plain(1024))
            .await
            .unwrap();
        let body = requests(&r.store)[0].1.body.clone();
        assert!(body.get("reasoning").is_none(), "{host}: {body}");
    }
}

#[test]
fn anthropic_ignores_reasoning() {
    let mut req = Anthropic
        .chat_request("https://api.anthropic.com", None, "claude-x", &plain(512))
        .unwrap();
    let before = req.body.clone();
    Anthropic.apply_reasoning(
        "https://openrouter.ai/api/v1",
        &mut req.body,
        Reasoning::Off,
    );
    assert_eq!(req.body, before);
}
