//! Model router, adapters, prices, secrets and the mock provider.
//!
//! Ways it can fail, each covered below:
//! - A call is made but not recorded, or the response is not linked to its
//!   request (`caused_by`), or the cost is missing from the envelope.
//! - An API key reaches an event (headers not redacted, key echoed in a
//!   body or error).
//! - USD is computed with cached tokens priced as full input, or an unknown
//!   model is called with no price (so the cap cannot be enforced).
//! - A call goes out when the weekly, daily or per-room daily cap is
//!   already (or would be) exceeded; spend outside the rolling window still
//!   counts. (v1 Task 2: the caps live in the budget gate; `gate.rs` covers
//!   rooms racing and open reservations.)
//! - Clamping writes no `budget.clamped`, or still calls the provider.
//! - A malformed response is retried forever, or not at all, or not recorded.
//! - HTTP and transport errors are not recorded.
//! - Mock fixtures are not deterministic, or a missing fixture is silently
//!   answered.
//! - Embeddings differ between runs, or are not recorded and priced.
//! - Anthropic and OpenAI usage fields are mapped wrongly.
//! - (retarget Task 3) A pulled kill switch still lets a call out, or
//!   leaves no `kill.pulled`.
//! - A wildcard fixture entry shadows an exact one, or a missing key's
//!   error does not name all five parts.
//! - A failed call (HTTP error, transport error, malformed) records no cost,
//!   so the caps under-count spend the provider may still bill.
//! - The daily soft cap (`cost_pressure`) is ignored.
//! - A key echoed back by the provider (body or error) reaches the log.
//! - The real transport mangles method, headers, body or status.
//! - `Router::from_config` ignores `mock://`, or builds a keyless real
//!   backend.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use room_core::config::{Caps, ModelRef};
use room_core::event::{Actor, Cost, Event};
use room_core::id::{PersonaId, SeqIdGen, SessionId};
use room_core::json::Finite;
use room_core::kinds::{BudgetCounter, BudgetScope, CallOutcome, EventKind, ModelPurpose};
use room_core::time::{FakeClock, Timestamp};
use room_llm::*;
use room_store::{SharedStore, Store};
use room_tools::KillSwitch;
use serde_json::json;
use tempfile::TempDir;

const SECRET: &str = "sk-test-SECRET-123";

fn start() -> Timestamp {
    Timestamp::parse_rfc3339("2026-11-05T19:00:00Z").unwrap()
}

fn caps() -> Caps {
    Caps {
        weekly_usd_cap: 75.0,
        usd_per_day: 5.0,
        usd_per_room_day: 2.0,
        max_tokens_per_call: 1024,
        search_calls_per_hour: 20,
        search_calls_per_month: None,
    }
}

// v1 Task 2: the spend caps the gate enforces. The soft cap equals the
// per-room hard cap unless a test sets it (so it is not checked).
fn gate_caps() -> GateCaps {
    GateCaps {
        weekly_usd_cap: 75.0,
        usd_per_day: 5.0,
        usd_per_room_day: 2.0,
        room_soft_usd_per_day: 2.0,
        split: false,
    }
}

fn prices() -> PriceTable {
    PriceTable::from_json(
        r#"{"models": [
          {"provider": "mock", "model": "mock-1", "input_per_mtok": 1.0,
           "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false},
          {"provider": "mock", "model": "mock-embed", "input_per_mtok": 0.02,
           "cached_per_mtok": 0.02, "output_per_mtok": 0.0, "verified": false}
        ]}"#,
    )
    .unwrap()
}

const FIXTURE: &str = r#"{"chat": [
  {"persona": "skeptic", "day": 1, "round": 1, "slot": 0, "kind": "turn",
   "text": "What kills this?", "usage": {"input": 1000, "cached": 400, "output": 100}},
  {"persona": "skeptic", "day": 1, "round": 2, "slot": 0, "kind": "turn", "text": "",
   "tool_calls": [{"name": "propose_idea", "arguments": {"title": "Digest"}}],
   "usage": {"input": 10, "cached": 0, "output": 10}},
  {"persona": "skeptic", "day": 1, "round": 3, "slot": 0, "kind": "turn",
   "raw": "<html>not json</html>"},
  {"persona": "skeptic", "day": 1, "round": 3, "slot": 0, "kind": "turn",
   "text": "Recovered.", "usage": {"input": 10, "cached": 0, "output": 10}},
  {"persona": "skeptic", "day": 1, "round": 4, "slot": 0, "kind": "turn", "raw": "garbage"},
  {"persona": "skeptic", "day": 1, "round": 4, "slot": 0, "kind": "turn", "raw": "garbage again"},
  {"persona": "skeptic", "day": 1, "round": 5, "slot": 0, "kind": "turn",
   "status": 400, "raw": "{\"error\":\"boom\"}"}
]}"#;

struct Rig {
    store: SharedStore,
    gate: BudgetGate,
    clock: Arc<FakeClock>,
    mock: Arc<MockTransport>,
    router: Router,
    kill: Arc<KillSwitch>,
    _dir: TempDir,
}

fn rig_with(caps: GateCaps) -> Rig {
    rig_full(caps, None, FIXTURE)
}

fn rig_full(limits: GateCaps, day_soft_cap_usd: Option<f64>, fixture: &str) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let kill = Arc::new(KillSwitch::new(dir.path().join("KILL")));
    let clock = Arc::new(FakeClock::new(start(), 10));
    let store =
        SharedStore::new(Store::open_in_memory(clock.clone(), Arc::new(SeqIdGen::new())).unwrap());
    let gate = BudgetGate::new(
        store.clone(),
        GateCaps {
            room_soft_usd_per_day: day_soft_cap_usd.unwrap_or(limits.usd_per_room_day),
            ..limits
        },
    );
    let mock = Arc::new(MockTransport::from_fixture_json(fixture).unwrap());
    let backend = Backend {
        adapter: Arc::new(OpenAiCompatible),
        transport: mock.clone(),
        base_url: "mock://llm".into(),
        key: Some(ApiKey::new(SECRET)),
    };
    let router = Router::new(
        RouterConfig {
            caps: caps(),
            roles: [(
                "persona".to_owned(),
                ModelRef {
                    provider: "mock".into(),
                    model: "mock-1".into(),
                    reasoning: None,
                },
            )]
            .into(),
            embeddings: Some(EmbeddingRoute {
                provider: "mock".into(),
                model: "mock-embed".into(),
                dimensions: 8,
            }),
            kill: kill.clone(),
        },
        prices(),
        [("mock".to_owned(), backend)].into(),
    );
    Rig {
        store,
        gate,
        clock,
        mock,
        router,
        kill,
        _dir: dir,
    }
}

fn rig() -> Rig {
    rig_with(gate_caps())
}

/// Skeptic's turn in slot 0 of `round` on day 1.
fn ctx(round: u32) -> CallContext {
    CallContext {
        actor: Actor::persona("skeptic", 1),
        session_id: Some(SessionId::new("room-2026-11-05-a")),
        group_id: None,
        turn_id: None,
        caused_by: None,
        persona: Some(PersonaId::new("skeptic")),
        day: 1,
        round,
        slot: 0,
        kind: CallKind::Turn,
    }
}

fn request() -> ChatRequest {
    ChatRequest {
        system: "You are Skeptic.".into(),
        messages: vec![Message {
            role: Role::User,
            content: "Topic: paid digest".into(),
        }],
        tools: vec![ToolSpec {
            name: "propose_idea".into(),
            description: "Propose an idea".into(),
            parameters: json!({"type": "object"}),
        }],
        max_tokens: 512,
        temperature: None,
        tool_choice: None,
    }
}

// v0 Task 7 fix round 1 (ruling D12)
#[test]
fn forced_tool_choice_is_in_both_adapter_bodies() {
    let forced = ChatRequest {
        tool_choice: Some("propose_idea".into()),
        ..request()
    };
    let oa = OpenAiCompatible
        .chat_request("https://x.test/v1", None, "m", &forced)
        .unwrap();
    assert_eq!(
        oa.body["tool_choice"],
        json!({"type": "function", "function": {"name": "propose_idea"}})
    );
    let an = Anthropic
        .chat_request("https://api.anthropic.com", None, "m", &forced)
        .unwrap();
    assert_eq!(
        an.body["tool_choice"],
        json!({"type": "tool", "name": "propose_idea"})
    );
    // No forced tool: no tool_choice key at all.
    for body in [
        OpenAiCompatible
            .chat_request("https://x.test/v1", None, "m", &request())
            .unwrap()
            .body,
        Anthropic
            .chat_request("https://api.anthropic.com", None, "m", &request())
            .unwrap()
            .body,
    ] {
        assert!(body.get("tool_choice").is_none(), "{body}");
    }
}

/// v1 Task 2: every event but the gate's reservations and settles (their
/// own tests are in `gate.rs`).
fn all_events(store: &SharedStore) -> Vec<Event> {
    raw_events(store)
        .into_iter()
        .filter(|e| {
            !matches!(
                e.body,
                EventKind::BudgetReserved(_) | EventKind::BudgetSettled(_)
            )
        })
        .collect()
}

fn raw_events(store: &SharedStore) -> Vec<Event> {
    store.lock().events(None).unwrap()
}

fn kinds(store: &SharedStore) -> Vec<&'static str> {
    all_events(store).iter().map(|e| e.body.name()).collect()
}

#[tokio::test]
async fn chat_is_recorded_priced_and_linked() {
    let r = rig();
    let out = r
        .router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap();
    assert_eq!(out.response.text, "What kills this?");
    let events = all_events(&r.store);
    assert_eq!(kinds(&r.store), ["model.request", "model.response"]);
    let (req, resp) = (&events[0], &events[1]);
    assert_eq!(out.request_event, req.id);
    assert_eq!(out.response_event, resp.id);
    assert_eq!(resp.caused_by.as_ref(), Some(&req.id));
    let EventKind::ModelRequest(q) = &req.body else {
        panic!()
    };
    assert_eq!(q.purpose, ModelPurpose::Chat);
    assert_eq!(q.body["messages"][0]["content"], "You are Skeptic.");
    assert_eq!(q.body["max_tokens"], 512);
    let EventKind::ModelResponse(p) = &resp.body else {
        panic!()
    };
    assert_eq!(p.outcome, CallOutcome::Ok);
    assert_eq!(p.latency_ms, 10, "latency comes from the injected clock");
    // 600 uncached × $1/M + 400 cached × $0.1/M + 100 out × $5/M.
    let cost = resp.cost.as_ref().unwrap();
    assert_eq!(
        (cost.input_tokens, cost.cached_tokens, cost.output_tokens),
        (1000, 400, 100)
    );
    assert!(
        (cost.usd.get() - 0.00114).abs() < 1e-12,
        "{}",
        cost.usd.get()
    );
}

#[tokio::test]
async fn tool_calls_are_parsed() {
    let r = rig();
    let out = r
        .router
        .chat(&r.gate, &ctx(2), "persona", request())
        .await
        .unwrap();
    let call = &out.response.tool_calls[0];
    assert_eq!(call.name, "propose_idea");
    assert_eq!(call.arguments, Some(json!({"title": "Digest"})));
}

#[tokio::test]
async fn secrets_never_reach_the_log() {
    let r = rig();
    r.router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap();
    r.router
        .chat(&r.gate, &ctx(5), "persona", request())
        .await
        .unwrap_err();
    let dump = r.store.lock().dump().unwrap();
    assert!(!dump.contains(SECRET), "API key leaked into the store");
    let sent = r.mock.last_request().unwrap();
    assert_eq!(sent.headers["authorization"], format!("Bearer {SECRET}"));
    let EventKind::ModelRequest(q) = &all_events(&r.store)[0].body else {
        panic!()
    };
    assert_eq!(q.headers["authorization"], "[redacted]");
    assert_eq!(format!("{:?}", ApiKey::new(SECRET)), "ApiKey([redacted])");
}

#[tokio::test]
async fn malformed_response_is_retried_once_then_fails() {
    let r = rig();
    let ok = r
        .router
        .chat(&r.gate, &ctx(3), "persona", request())
        .await
        .unwrap();
    assert_eq!(ok.response.text, "Recovered.");
    assert_eq!(
        kinds(&r.store),
        [
            "model.request",
            "model.response",
            "model.request",
            "model.response"
        ]
    );
    let EventKind::ModelResponse(first) = &all_events(&r.store)[1].body else {
        panic!()
    };
    assert_eq!(first.outcome, CallOutcome::Malformed);
    assert_eq!(first.raw, "<html>not json</html>");

    let err = r
        .router
        .chat(&r.gate, &ctx(4), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Malformed(_)), "{err:?}");
    assert_eq!(all_events(&r.store).len(), 8, "exactly one retry");
}

#[tokio::test]
async fn http_and_transport_errors_are_recorded() {
    let r = rig();
    let err = r
        .router
        .chat(&r.gate, &ctx(5), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Http { status: 400 }), "{err:?}");
    let EventKind::ModelResponse(p) = &all_events(&r.store)[1].body else {
        panic!()
    };
    assert_eq!((p.outcome, p.status), (CallOutcome::HttpError, Some(400)));

    // No fixture for round 99: a transport error, recorded, never invented.
    let err = r
        .router
        .chat(&r.gate, &ctx(99), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Transport(_)), "{err:?}");
    // Final review I1: a transport error is retried until the window ends.
    let events = all_events(&r.store);
    let EventKind::ModelResponse(p) = &events.last().unwrap().body else {
        panic!()
    };
    assert_eq!((p.outcome, p.status), (CallOutcome::TransportError, None));
}

/// Records earlier spend as a priced model response at the current time.
fn spend(r: &mut Rig, usd: f64, session: Option<&str>) {
    let mut store = r.store.lock();
    let mut new = store.new_event(
        Actor::system("test"),
        EventKind::ModelResponse(room_core::kinds::ModelResponse {
            call_id: "call_old".into(),
            provider: "mock".into(),
            model: "mock-1".into(),
            outcome: CallOutcome::Ok,
            status: Some(200),
            raw: String::new(),
            latency_ms: 0,
            error: None,
        }),
    );
    new.session_id = session.map(SessionId::new);
    new.cost = Some(Cost {
        input_tokens: 0,
        cached_tokens: 0,
        output_tokens: 0,
        usd: Finite::new(usd).unwrap(),
        estimated: false,
    });
    store.append(new).unwrap();
}

async fn assert_clamped(r: &mut Rig, scope: BudgetScope) {
    let calls = r.mock.calls();
    let before = all_events(&r.store).len();
    let err = r
        .router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap_err();
    assert!(
        matches!(err, RouterError::Clamped { scope: s, .. } if s == scope),
        "{err:?}"
    );
    assert_eq!(r.mock.calls(), calls, "provider was called despite the cap");
    let events = all_events(&r.store);
    assert_eq!(events.len(), before + 1);
    let EventKind::BudgetClamped(c) = &events.last().unwrap().body else {
        panic!("{:?}", events.last())
    };
    assert_eq!(
        (c.scope, c.counter, c.paused),
        (scope, BudgetCounter::Usd, true)
    );
}

#[tokio::test]
async fn weekly_cap_is_a_rolling_seven_days() {
    let mut r = rig_with(GateCaps {
        usd_per_day: 75.0,
        usd_per_room_day: 75.0,
        room_soft_usd_per_day: 75.0,
        ..gate_caps()
    });
    spend(&mut r, 74.9999, None);
    assert_clamped(&mut r, BudgetScope::Week).await;
    // Eight days later that spend is outside the window.
    r.clock.advance_millis(8 * 24 * 3600 * 1000);
    r.router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap();
}

#[tokio::test]
async fn daily_cap_clamps_within_a_week() {
    let mut r = rig_with(GateCaps {
        usd_per_room_day: 5.0,
        room_soft_usd_per_day: 5.0,
        ..gate_caps()
    });
    spend(&mut r, 4.9999, None);
    assert_clamped(&mut r, BudgetScope::Day).await;
    r.clock.advance_millis(25 * 3600 * 1000);
    r.router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap();
}

// v1 Task 2 (D34): the per-room day cap (it replaces the session caps)
// counts only this room's spend.
#[tokio::test]
async fn room_day_cap_counts_only_this_room() {
    let mut r = rig();
    spend(&mut r, 1.9999, Some("room-2026-11-05-b"));
    r.router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap();
    spend(&mut r, 1.9999, Some("room-2026-11-05-a"));
    assert_clamped(&mut r, BudgetScope::RoomDay).await;
    // A rolling 24 h window: it frees with time.
    r.clock.advance_millis(25 * 3600 * 1000);
    r.router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap();
}

// Final review C1, v1 Task 2: a call whose estimate alone is over a cap is
// clamped as permanent, and the answer no wait can free names its numbers.
#[tokio::test]
async fn an_estimate_over_a_cap_is_permanent_and_names_its_numbers() {
    let r = rig_with(GateCaps {
        usd_per_room_day: 0.000_1,
        room_soft_usd_per_day: 0.000_1,
        ..gate_caps()
    });
    let calls = r.mock.calls();
    let err = r
        .router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap_err();
    let RouterError::Clamped {
        scope,
        est_usd,
        permanent,
        ..
    } = err
    else {
        panic!("{err:?}")
    };
    assert_eq!(scope, BudgetScope::RoomDay);
    assert!(permanent);
    assert_eq!(r.mock.calls(), calls, "provider was called despite the cap");
    let room = r
        .gate
        .cap_room(&room_core::id::RoomId::new("room-2026-11-05-a"), est_usd)
        .unwrap();
    let CapRoom::Never {
        scope,
        counter,
        limit,
        attempted,
    } = room
    else {
        panic!("{room:?}")
    };
    assert_eq!(
        (scope, counter, limit),
        (BudgetScope::RoomDay, BudgetCounter::Usd, 0.000_1)
    );
    assert_eq!(attempted, est_usd);
    let msg = room.describe();
    assert!(
        msg.contains("room_day usd") && msg.contains("is $0.0001"),
        "{msg}"
    );
}

#[tokio::test]
async fn max_tokens_is_clamped_to_the_per_call_cap() {
    let r = rig();
    let mut req = request();
    req.max_tokens = 1_000_000;
    r.router
        .chat(&r.gate, &ctx(1), "persona", req)
        .await
        .unwrap();
    let EventKind::ModelRequest(q) = &all_events(&r.store)[0].body else {
        panic!()
    };
    assert_eq!(q.body["max_tokens"], 1024);
}

#[tokio::test]
async fn unknown_role_or_price_writes_nothing() {
    let r = rig();
    let err = r
        .router
        .chat(&r.gate, &ctx(1), "judge", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::UnknownRole(_)));
    let mut no_price = rig();
    no_price.router = Router::new(
        RouterConfig {
            caps: caps(),
            roles: [(
                "persona".to_owned(),
                ModelRef {
                    provider: "mock".into(),
                    model: "mock-unpriced".into(),
                    reasoning: None,
                },
            )]
            .into(),
            embeddings: None,
            kill: no_price.kill.clone(),
        },
        prices(),
        BTreeMap::new(),
    );
    let err = no_price
        .router
        .chat(&no_price.gate, &ctx(1), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::NoPrice { .. }), "{err:?}");
    assert!(all_events(&r.store).is_empty());
    assert!(all_events(&no_price.store).is_empty());
}

#[tokio::test]
async fn embeddings_are_deterministic_recorded_and_priced() {
    let r = rig();
    let texts = vec!["paid digest".to_owned(), "friend pricing".to_owned()];
    let a = r.router.embed(&r.gate, &ctx(1), &texts).await.unwrap();
    let b = r.router.embed(&r.gate, &ctx(1), &texts).await.unwrap();
    assert_eq!(a.embeddings, b.embeddings);
    assert_eq!(a.embeddings.len(), 2);
    assert_eq!(a.embeddings[0].vector().len(), 8);
    assert_ne!(a.embeddings[0], a.embeddings[1]);
    assert_eq!(
        a.embeddings[0].vector(),
        mock_embedding("paid digest", 8).as_slice()
    );
    let events = all_events(&r.store);
    let EventKind::ModelRequest(q) = &events[0].body else {
        panic!()
    };
    assert_eq!(q.purpose, ModelPurpose::Embedding);
    assert!(events[1].cost.as_ref().unwrap().usd.get() > 0.0);
}

#[test]
fn anthropic_adapter_shapes_request_and_maps_usage() {
    let key = ApiKey::new(SECRET);
    let req = Anthropic
        .chat_request(
            "https://api.anthropic.com",
            Some(&key),
            "claude-x",
            &request(),
        )
        .unwrap();
    assert_eq!(req.url, "https://api.anthropic.com/v1/messages");
    assert_eq!(req.headers["x-api-key"], SECRET);
    assert!(req.headers.contains_key("anthropic-version"));
    assert_eq!(req.body["system"], "You are Skeptic.");
    assert_eq!(
        req.body["tools"][0]["input_schema"],
        json!({"type": "object"})
    );
    let body = json!({
        "content": [
            {"type": "text", "text": "Hi"},
            {"type": "tool_use", "id": "tu_1", "name": "score_idea", "input": {"risk": 0.3}}
        ],
        "stop_reason": "tool_use",
        "usage": {"input_tokens": 100, "cache_read_input_tokens": 300,
                  "cache_creation_input_tokens": 50, "output_tokens": 20}
    });
    let resp = Anthropic.parse_chat(&body.to_string()).unwrap();
    assert_eq!(resp.text, "Hi");
    assert_eq!(resp.tool_calls[0].arguments, Some(json!({"risk": 0.3})));
    assert_eq!(
        resp.usage,
        Usage {
            input_tokens: 450,
            cached_tokens: 300,
            output_tokens: 20
        }
    );
    assert!(Anthropic.embed_request("x", None, "m", &[], None).is_err());
}

// Final review minor: some OpenAI-compatible providers send a tool call's
// `arguments` as a JSON object instead of a string.
#[test]
fn openai_adapter_accepts_object_tool_arguments() {
    let body = json!({
        "choices": [{"message": {"content": "", "tool_calls": [
            {"id": "c1", "type": "function",
             "function": {"name": "vote", "arguments": {"vote_id": "v1", "choice": "yes"}}},
            {"id": "c2", "type": "function",
             "function": {"name": "vote", "arguments": "{\"vote_id\": \"v2\"}"}}
        ]}, "finish_reason": "tool_calls"}],
        "usage": {"prompt_tokens": 5, "completion_tokens": 5}
    });
    let resp = OpenAiCompatible.parse_chat(&body.to_string()).unwrap();
    assert_eq!(
        resp.tool_calls[0].arguments,
        Some(json!({"vote_id": "v1", "choice": "yes"}))
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&resp.tool_calls[0].raw_arguments).unwrap(),
        json!({"vote_id": "v1", "choice": "yes"})
    );
    assert_eq!(resp.tool_calls[1].arguments, Some(json!({"vote_id": "v2"})));
}

#[test]
fn openai_adapter_keeps_malformed_tool_arguments_raw() {
    let body = json!({
        "choices": [{"message": {"content": null, "tool_calls": [
            {"id": "c1", "type": "function",
             "function": {"name": "flag_risk", "arguments": "{not json"}}
        ]}, "finish_reason": "tool_calls"}],
        "usage": {"prompt_tokens": 50, "completion_tokens": 5,
                  "prompt_tokens_details": {"cached_tokens": 20}}
    });
    let resp = OpenAiCompatible.parse_chat(&body.to_string()).unwrap();
    assert_eq!(resp.text, "");
    assert_eq!(resp.tool_calls[0].raw_arguments, "{not json");
    assert_eq!(resp.tool_calls[0].arguments, None);
    assert_eq!(resp.usage.cached_tokens, 20);
    assert!(OpenAiCompatible.parse_chat("{\"choices\": []}").is_err());
}

#[test]
fn secrets_come_from_named_env_vars_only() {
    let cfg =
        room_core::config::OuterConfig::from_toml_str(include_str!("../../../room.toml.example"))
            .unwrap();
    let secrets = Secrets::from_lookup(&cfg, |name| {
        (name == "ANTHROPIC_API_KEY").then(|| SECRET.to_owned())
    });
    assert_eq!(secrets.get("ANTHROPIC_API_KEY").unwrap().expose(), SECRET);
    assert!(secrets.get("OPENROUTER_API_KEY").is_none());
    assert!(!format!("{secrets:?}").contains(SECRET));
}

#[test]
fn seed_price_table_covers_example_models_and_dates_verified_rows() {
    let table = PriceTable::from_json(include_str!("../../../seeds/prices.json")).unwrap();
    assert!(table.get("anthropic", "claude-haiku-4-5").is_some());
    assert!(table.get("openai", "text-embedding-3-small").is_some());
    // aaf285e verified the OpenRouter rows the first paid run uses; a
    // verified row must say where and when it was checked.
    assert!(
        table
            .entries()
            .iter()
            .filter(|p| p.verified)
            .all(|p| p.note.as_deref().is_some_and(|n| n.contains("2026-"))),
        "a verified price names its source and date"
    );
    assert!(table.entries().iter().any(|p| !p.verified));
    assert!(table.entries().len() >= 17, "spec §16 table 1 has 17 rows");
    assert!(PriceTable::from_json(r#"{"models": [{"provider": "x"}]}"#).is_err());
}

#[test]
fn mock_embedding_is_unit_length() {
    let v = mock_embedding("anything", 16);
    let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    assert!((norm - 1.0).abs() < 1e-5, "{norm}");
    assert_eq!(v, mock_embedding("anything", 16));
}

// ---- retarget Task 3: walls and knobs ----

#[tokio::test]
async fn kill_file_stops_before_send() {
    let r = rig();
    r.kill.pull().unwrap();
    let err = r
        .router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Killed), "{err:?}");
    assert_eq!(r.mock.calls(), 0, "a call went out past the kill switch");
    let events = all_events(&r.store);
    assert_eq!(kinds(&r.store), ["kill.pulled"], "nothing but the kill");
    let last = events.last().unwrap();
    assert_eq!(last.actor, Actor::system("router"));
    assert_eq!(
        last.session_id.as_ref().map(SessionId::as_str),
        Some("room-2026-11-05-a")
    );
    let EventKind::KillPulled(k) = &last.body else {
        panic!("{last:?}")
    };
    assert_eq!(k.source, "kill_file");

    // Embeddings are behind the same switch.
    let err = r
        .router
        .embed(&r.gate, &ctx(1), &["x".to_owned()])
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Killed), "{err:?}");
    assert_eq!(r.mock.calls(), 0);

    // Checked before the cap: a pulled switch over the cap still says Killed.
    let over = rig_with(GateCaps {
        weekly_usd_cap: 0.000_001,
        ..gate_caps()
    });
    over.kill.pull().unwrap();
    let err = over
        .router
        .chat(&over.gate, &ctx(1), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Killed), "{err:?}");
    assert_eq!(kinds(&over.store), ["kill.pulled"]);

    r.kill.clear_for_start().unwrap();
    r.router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap();
}

fn key(persona: &str, day: u32, round: u32, slot: u32, kind: CallKind) -> CallKey {
    CallKey {
        persona: Some(persona.to_owned()),
        day,
        round,
        slot,
        kind,
        model: None, // v2 Task 1
    }
}

fn chat_http() -> HttpRequest {
    HttpRequest {
        url: "mock://llm/chat/completions".into(),
        headers: BTreeMap::new(),
        body: json!({}),
    }
}

async fn mock_text(mock: &MockTransport, k: &CallKey) -> String {
    let resp = mock.send(k, &chat_http()).await.unwrap();
    OpenAiCompatible.parse_chat(&resp.body).unwrap().text
}

#[tokio::test]
async fn mock_exact_beats_wildcard() {
    let mock = MockTransport::from_fixture_json(
        r#"{"chat": [
          {"persona": "*", "day": "*", "round": "*", "slot": "*", "kind": "*", "text": "any 1"},
          {"persona": "*", "day": "*", "round": "*", "slot": "*", "kind": "*", "text": "any 2"},
          {"persona": "skeptic", "day": "*", "round": "*", "slot": "*", "kind": "turn",
           "text": "skeptic turn"},
          {"persona": "skeptic", "day": 2, "round": 3, "slot": 1, "kind": "turn", "text": "exact 1"},
          {"persona": "skeptic", "day": 2, "round": 3, "slot": 1, "kind": "turn", "text": "exact 2"}
        ]}"#,
    )
    .unwrap();
    let exact = key("skeptic", 2, 3, 1, CallKind::Turn);
    // Exact entries first, in fixture order; the last one is sticky.
    assert_eq!(mock_text(&mock, &exact).await, "exact 1");
    assert_eq!(mock_text(&mock, &exact).await, "exact 2");
    assert_eq!(mock_text(&mock, &exact).await, "exact 2");
    // Without an exact entry, the one with fewer wildcards wins.
    let other_round = key("skeptic", 2, 4, 1, CallKind::Turn);
    assert_eq!(mock_text(&mock, &other_round).await, "skeptic turn");
    assert_eq!(mock_text(&mock, &other_round).await, "skeptic turn");
    // A different kind or persona never matches the skeptic-turn entry.
    assert_eq!(
        mock_text(&mock, &key("skeptic", 2, 3, 1, CallKind::Challenge)).await,
        "any 1"
    );
    assert_eq!(
        mock_text(&mock, &key("optimist", 1, 1, 0, CallKind::Turn)).await,
        "any 2"
    );
    assert_eq!(
        mock_text(&mock, &key("optimist", 1, 2, 0, CallKind::Vote)).await,
        "any 2"
    );
    assert_eq!(mock.calls(), 8);
}

#[tokio::test]
async fn one_star_entry_answers_every_call() {
    let mock =
        MockTransport::from_fixture_json(r#"{"chat": [{"key": "*", "text": "I am here."}]}"#)
            .unwrap();
    for k in [
        key("innovator", 1, 1, 0, CallKind::Turn),
        key("moderator", 1, 2, 3, CallKind::Challenge),
        key("skeptic", 4, 10, 1, CallKind::Reflect),
        CallKey::default(),
    ] {
        assert_eq!(mock_text(&mock, &k).await, "I am here.", "{k}");
    }
    // The shorthand means all five parts are "*"; mixing is refused.
    assert!(
        MockTransport::from_fixture_json(
            r#"{"chat": [{"key": "*", "persona": "a", "text": "x"}]}"#
        )
        .is_err()
    );
    assert!(MockTransport::from_fixture_json(r#"{"chat": [{"key": "a", "text": "x"}]}"#).is_err());
}

#[test]
fn mock_fixture_requires_all_five_keys() {
    let entry = |parts: &str| format!(r#"{{"chat": [{{{parts}, "text": "x"}}]}}"#);
    let full = r#""persona": "a", "day": 1, "round": 1, "slot": 0, "kind": "turn""#;
    assert!(MockTransport::from_fixture_json(&entry(full)).is_ok());
    for missing in ["persona", "day", "round", "slot", "kind"] {
        let parts: Vec<&str> = full
            .split(", ")
            .filter(|p| !p.starts_with(&format!("\"{missing}\"")))
            .collect();
        assert!(
            MockTransport::from_fixture_json(&entry(&parts.join(", "))).is_err(),
            "fixture without {missing} accepted"
        );
    }
    for bad in [
        r#""persona": "a", "day": "1", "round": 1, "slot": 0, "kind": "turn""#,
        r#""persona": "a", "day": 1, "round": "any", "slot": 0, "kind": "turn""#,
        r#""persona": "a", "day": 1, "round": 1, "slot": 0, "kind": "speech""#,
        r#""persona": "a", "day": 1, "round": 1, "slot": 0, "kind": "turn", "turn": 1"#,
    ] {
        assert!(
            MockTransport::from_fixture_json(&entry(bad)).is_err(),
            "accepted {bad}"
        );
    }
}

#[tokio::test]
async fn mock_missing_key_names_all_five() {
    let r = rig();
    let mut c = ctx(9);
    c.day = 4;
    c.slot = 2;
    c.kind = CallKind::Reflect;
    let err = r
        .router
        .chat(&r.gate, &c, "persona", request())
        .await
        .unwrap_err();
    let RouterError::Transport(msg) = &err else {
        panic!("{err:?}")
    };
    assert_eq!(
        msg,
        "no fixture for persona=skeptic day=4 round=9 slot=2 kind=reflect"
    );
    let events = all_events(&r.store);
    let EventKind::ModelResponse(p) = &events.last().unwrap().body else {
        panic!()
    };
    assert_eq!(p.outcome, CallOutcome::TransportError);
    assert_eq!(p.error.as_deref(), Some(msg.as_str()));
    // The envelope carries the call's day and round.
    assert_eq!((events[0].day, events[0].round), (Some(4), Some(9)));
    assert_eq!(
        CallKind::ALL.map(|k| k.as_str()),
        [
            "turn",
            "challenge",
            "reflect",
            "distill",
            "blend",
            "mutate",
            "vote",
            "audit",     // v1 Task 7
            "chronicle", // chronicler
            "judge",     // v2 Task 4
        ]
    );
}

/// The router's pre-call estimate for `request()` on mock-1.
fn estimate_of(req_event: &Event, max_tokens: u64) -> (u64, f64) {
    let EventKind::ModelRequest(q) = &req_event.body else {
        panic!()
    };
    let input = (q.body.to_string().len() as u64).div_ceil(3);
    let usd = (input as f64 * 1.0 + max_tokens as f64 * 5.0) / 1e6;
    (input, usd)
}

#[tokio::test]
async fn failed_call_counts_estimated_cost() {
    let r = rig();
    // HTTP 400, then a transport error (no fixture; final review I1: retried
    // until the window ends), then malformed twice.
    for round in [5, 99, 4] {
        r.router
            .chat(&r.gate, &ctx(round), "persona", request())
            .await
            .unwrap_err();
    }
    let events = all_events(&r.store);
    assert_eq!(events.len() % 2, 0);
    let attempts = events.len() / 2;
    assert!(attempts > 4, "{attempts}");
    for pair in events.chunks(2) {
        let EventKind::ModelResponse(p) = &pair[1].body else {
            panic!()
        };
        assert_ne!(p.outcome, CallOutcome::Ok);
        let cost = pair[1].cost.as_ref().expect("failed call has a cost");
        let (input, usd) = estimate_of(&pair[0], 512);
        assert!(cost.estimated, "{:?}", p.outcome);
        assert_eq!(
            (cost.input_tokens, cost.cached_tokens, cost.output_tokens),
            (input, 0, 512)
        );
        assert!(
            (cost.usd.get() - usd).abs() < 1e-12,
            "{} vs {usd}",
            cost.usd.get()
        );
    }
    let row: (i64, f64) = r
        .store
        .lock()
        .conn()
        .query_row(
            "SELECT COUNT(*), SUM(usd) FROM model_calls WHERE cost_estimated = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(row.0, attempts as i64);
    // A successful call's cost is reported, not estimated.
    r.router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap();
    assert!(
        !all_events(&r.store)
            .last()
            .unwrap()
            .cost
            .as_ref()
            .unwrap()
            .estimated
    );

    // The week sum includes it: a cap that fits one estimate but not two
    // clamps the call after a failed one.
    let mut w = rig_with(GateCaps {
        weekly_usd_cap: 0.004,
        usd_per_day: 75.0,
        usd_per_room_day: 75.0,
        room_soft_usd_per_day: 75.0,
        split: false,
    });
    w.router
        .chat(&w.gate, &ctx(5), "persona", request())
        .await
        .unwrap_err();
    let (_, one) = estimate_of(&all_events(&w.store)[0], 512);
    assert!(
        one < 0.004 && 2.0 * one > 0.004,
        "test needs 0.002 < {one} < 0.004"
    );
    assert_clamped(&mut w, BudgetScope::Week).await;
}

#[tokio::test]
async fn budget_wall_clamps_before_send() {
    let mut r = rig();
    spend(&mut r, 74.9999, None);
    // ctx(1) has a fixture entry: the wall is the only thing stopping it.
    assert_clamped(&mut r, BudgetScope::Week).await;
    assert_eq!(r.mock.calls(), 0);
    assert_eq!(kinds(&r.store), ["model.response", "budget.clamped"]);
}

#[tokio::test]
async fn cost_pressure_is_the_daily_soft_cap() {
    let mut r = rig_full(gate_caps(), Some(1.0), FIXTURE);
    // v1 Task 2 (D34): the soft cap is per room: another room's spend
    // does not count, this room's does.
    spend(&mut r, 0.9999, Some("room-2026-11-05-b"));
    r.router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap();
    spend(&mut r, 0.9999, Some("room-2026-11-05-a"));
    assert_clamped(&mut r, BudgetScope::DaySoft).await;
    let events = all_events(&r.store);
    let EventKind::BudgetClamped(c) = &events.last().unwrap().body else {
        panic!()
    };
    assert_eq!(c.limit.get(), 1.0, "the soft cap, not the hard 5.0");
    r.clock.advance_millis(25 * 3600 * 1000);
    r.router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap();
}

#[tokio::test]
async fn hard_daily_ceiling_is_day_not_day_soft() {
    // Soft cap set, but the spend crosses the hard ceiling too: Day.
    let mut r = rig_full(
        GateCaps {
            usd_per_room_day: 5.0,
            ..gate_caps()
        },
        Some(1.0),
        FIXTURE,
    );
    spend(&mut r, 4.9999, None);
    assert_clamped(&mut r, BudgetScope::Day).await;
    let events = all_events(&r.store);
    let EventKind::BudgetClamped(c) = &events.last().unwrap().body else {
        panic!()
    };
    assert_eq!(c.limit.get(), 5.0, "the hard ceiling");
    assert_eq!(
        serde_json::to_value(BudgetScope::DaySoft).unwrap(),
        json!("day_soft")
    );
}

/// Answers every call with the key in the error and the body.
struct Echo;

impl HttpTransport for Echo {
    fn send<'a>(
        &'a self,
        _key: &'a CallKey,
        req: &'a HttpRequest,
    ) -> room_core::search::BoxFuture<'a, Result<HttpResponse, TransportError>> {
        let auth = req
            .headers
            .get("authorization")
            .cloned()
            .unwrap_or_default();
        let fail = req.body["messages"][1]["content"] == "fail";
        Box::pin(async move {
            if fail {
                Err(TransportError(format!("refused: {auth}")))
            } else {
                Ok(HttpResponse {
                    status: 401,
                    body: format!("{{\"error\": \"bad key {auth}\"}}"),
                    retry_after: None,
                })
            }
        })
    }
}

#[tokio::test]
async fn echoed_key_is_scrubbed_from_errors_and_bodies() {
    let mut r = rig();
    r.router = Router::new(
        RouterConfig {
            caps: caps(),
            roles: [(
                "persona".to_owned(),
                ModelRef {
                    provider: "mock".into(),
                    model: "mock-1".into(),
                    reasoning: None,
                },
            )]
            .into(),
            embeddings: None,
            kill: r.kill.clone(),
        },
        prices(),
        [(
            "mock".to_owned(),
            Backend {
                adapter: Arc::new(OpenAiCompatible),
                transport: Arc::new(Echo),
                base_url: "https://example.invalid".into(),
                key: Some(ApiKey::new(SECRET)),
            },
        )]
        .into(),
    );
    let mut fail = request();
    fail.messages[0].content = "fail".into();
    let e1 = r
        .router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap_err();
    let e2 = r
        .router
        .chat(&r.gate, &ctx(1), "persona", fail)
        .await
        .unwrap_err();
    assert!(!format!("{e1} {e2:?}").contains(SECRET), "{e1} {e2:?}");
    let dump = r.store.lock().dump().unwrap();
    assert!(!dump.contains(SECRET), "echoed key reached the store");
    assert!(dump.contains("[redacted]"));
}

/// Serves one canned HTTP/1.1 response on 127.0.0.1 and returns the raw
/// request it received.
async fn one_shot_server(response: &'static str) -> (String, tokio::task::JoinHandle<String>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = sock.read(&mut chunk).await.unwrap();
            buf.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&buf).to_string();
            if let Some(end) = text.find("\r\n\r\n") {
                let len = text[..end]
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if buf.len() >= end + 4 + len {
                    break;
                }
            }
            if n == 0 {
                break;
            }
        }
        sock.write_all(response.as_bytes()).await.unwrap();
        sock.shutdown().await.unwrap();
        String::from_utf8(buf).unwrap()
    });
    (format!("http://{addr}"), task)
}

#[tokio::test]
async fn reqwest_transport_round_trip() {
    let (base, server) = one_shot_server(
        "HTTP/1.1 201 Created\r\ncontent-type: application/json\r\ncontent-length: 11\r\nconnection: close\r\n\r\n{\"ok\":true}",
    )
    .await;
    let transport = ReqwestTransport::new(Duration::from_secs(5)).unwrap();
    let req = HttpRequest {
        url: format!("{base}/v1/chat/completions"),
        headers: [
            ("content-type".to_owned(), "application/json".to_owned()),
            ("x-test".to_owned(), "yes".to_owned()),
        ]
        .into(),
        body: json!({"model": "m", "n": 1}),
    };
    let resp = transport.send(&CallKey::default(), &req).await.unwrap();
    assert_eq!(resp.status, 201);
    assert_eq!(resp.body, "{\"ok\":true}");
    let seen = server.await.unwrap();
    assert!(
        seen.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"),
        "{seen}"
    );
    let lower = seen.to_ascii_lowercase();
    assert!(lower.contains("\r\nx-test: yes\r\n"), "{seen}");
    assert!(
        lower.contains("\r\ncontent-type: application/json\r\n"),
        "{seen}"
    );
    assert!(
        seen.ends_with("\r\n\r\n{\"model\":\"m\",\"n\":1}"),
        "{seen}"
    );

    // Nothing listening: a transport error, not a panic.
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead = format!("http://{}/x", closed.local_addr().unwrap());
    drop(closed);
    let err = transport
        .send(&CallKey::default(), &HttpRequest { url: dead, ..req })
        .await
        .unwrap_err();
    assert!(!err.0.is_empty());
}

fn config_with_mock(fixture_path: &std::path::Path) -> room_core::config::OuterConfig {
    let example = include_str!("../../../room.toml.example");
    let text = example.replace(
        "base_url = \"https://api.anthropic.com\"",
        &format!("base_url = \"mock://{}\"", fixture_path.display()),
    );
    assert_ne!(text, example);
    room_core::config::OuterConfig::from_toml_str(&text).unwrap()
}

fn haiku_prices() -> PriceTable {
    PriceTable::from_json(include_str!("../../../seeds/prices.json")).unwrap()
}

#[tokio::test]
async fn router_from_config_selects_mock_scheme() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = dir.path().join("day.mock.json");
    std::fs::write(
        &fixture,
        r#"{"chat": [{"persona": "skeptic", "day": 1, "round": 1, "slot": 0, "kind": "turn",
            "text": "From the file.", "usage": {"input": 5, "output": 5}}]}"#,
    )
    .unwrap();
    let cfg = config_with_mock(&fixture);
    let kill = Arc::new(KillSwitch::new(dir.path().join(&cfg.paths.kill_file)));
    let router =
        Router::from_config(&cfg, &Secrets::default(), haiku_prices(), kill.clone()).unwrap();
    assert_eq!(router.caps(), &cfg.caps);
    let clock = Arc::new(FakeClock::new(start(), 10));
    let store = SharedStore::new(Store::open_in_memory(clock, Arc::new(SeqIdGen::new())).unwrap());
    let gate = BudgetGate::new(store.clone(), GateCaps::of(&cfg));
    let out = router
        .chat(&gate, &ctx(1), "persona", request())
        .await
        .unwrap();
    assert_eq!(out.response.text, "From the file.");
    kill.pull().unwrap();
    let err = router
        .chat(&gate, &ctx(1), "persona", request())
        .await
        .unwrap_err();
    assert!(
        matches!(err, RouterError::Killed),
        "the kill switch is wired"
    );

    // The soft cap comes from the knob (v1 Task 2: through the gate).
    let mut low = cfg.clone();
    low.knobs.world.cost_pressure_usd_per_day = 0.000_001;
    kill.clear_for_start().unwrap();
    let router = Router::from_config(&low, &Secrets::default(), haiku_prices(), kill).unwrap();
    let gate = BudgetGate::new(store, GateCaps::of(&low));
    let err = router
        .chat(&gate, &ctx(1), "persona", request())
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            RouterError::Clamped {
                scope: BudgetScope::DaySoft,
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn router_from_config_refuses_missing_key_or_fixture() {
    let dir = tempfile::tempdir().unwrap();
    let kill = || Arc::new(KillSwitch::new(dir.path().join("KILL")));
    let cfg =
        room_core::config::OuterConfig::from_toml_str(include_str!("../../../room.toml.example"))
            .unwrap();
    // A role on a real provider with no key in env: refused, naming the var.
    let err = Router::from_config(&cfg, &Secrets::default(), haiku_prices(), kill())
        .err()
        .unwrap();
    assert!(err.to_string().contains("ANTHROPIC_API_KEY"), "{err}");
    let secrets = Secrets::from_lookup(&cfg, |n| (n == "ANTHROPIC_API_KEY").then(|| SECRET.into()));
    let router = Router::from_config(&cfg, &secrets, haiku_prices(), kill()).unwrap();
    assert_eq!(router.caps().weekly_usd_cap, 75.0);

    let missing = config_with_mock(&dir.path().join("absent.mock.json"));
    let err = Router::from_config(&missing, &Secrets::default(), haiku_prices(), kill())
        .err()
        .unwrap();
    assert!(err.to_string().contains("absent.mock.json"), "{err}");
}

// v0 Task 12 (Task 11 review minor): Brave's auth header is on the
// redacted list by name, whatever its case, even when the caller does not
// pass the key as a secret.
#[test]
fn subscription_token_header_is_redacted_by_name() {
    let headers: std::collections::BTreeMap<String, String> = [
        ("X-Subscription-Token".to_owned(), "tok-123".to_owned()),
        ("Accept".to_owned(), "application/json".to_owned()),
    ]
    .into();
    let safe = room_llm::redact(&headers, &[]);
    assert_eq!(safe["X-Subscription-Token"], "[redacted]");
    assert_eq!(safe["Accept"], "application/json");
}

// Final review I1 (ruling D39): transient provider errors (HTTP 408, 425,
// 429, 5xx, transport) are retried with exponential backoff inside the
// walls. Ways it can fail, each covered below:
// - A 429 or 5xx ends the call at once (the run then exits and systemd's
//   start limit leaves the service dead).
// - A retry is not recorded as its own request/response pair, or a failed
//   attempt carries no (estimated) cost.
// - `Retry-After` is ignored, or a wait is not capped.
// - A retry goes out after the kill switch is pulled, or past a cap.
// - A non-transient 4xx (bad request, bad key) is retried.
// - Retries never give up, or give up without the provider's error.
// - A test sleeps in real time (the fake clock is advanced instead).

const TRANSIENT: &str = r#"{"chat": [
  {"persona": "skeptic", "day": 1, "round": 1, "slot": 0, "kind": "turn",
   "status": 429, "raw": "{\"error\":\"rate limited\"}"},
  {"persona": "skeptic", "day": 1, "round": 1, "slot": 0, "kind": "turn",
   "text": "After the wait.", "usage": {"input": 10, "cached": 0, "output": 10}},
  {"persona": "skeptic", "day": 1, "round": 2, "slot": 0, "kind": "turn",
   "status": 503, "retry_after": 7, "raw": "{\"error\":\"overloaded\"}"},
  {"persona": "skeptic", "day": 1, "round": 2, "slot": 0, "kind": "turn",
   "text": "Seven seconds later.", "usage": {"input": 10, "cached": 0, "output": 10}},
  {"persona": "skeptic", "day": 1, "round": 3, "slot": 0, "kind": "turn",
   "status": 400, "raw": "{\"error\":\"bad request\"}"},
  {"persona": "skeptic", "day": 1, "round": 3, "slot": 0, "kind": "turn",
   "text": "Never reached."},
  {"persona": "skeptic", "day": 1, "round": 4, "slot": 0, "kind": "turn",
   "status": 502, "raw": "{\"error\":\"bad gateway\"}"},
  {"persona": "skeptic", "day": 1, "round": 5, "slot": 0, "kind": "turn",
   "status": 429, "retry_after": 100000, "raw": "{\"error\":\"come back tomorrow\"}"},
  {"persona": "skeptic", "day": 1, "round": 5, "slot": 0, "kind": "turn",
   "text": "Capped wait.", "usage": {"input": 10, "cached": 0, "output": 10}}
]}"#;

/// (request ts, response ts, status) of every recorded attempt.
fn attempts(store: &SharedStore) -> Vec<(i64, i64, Option<u16>)> {
    let ev = all_events(store);
    ev.chunks(2)
        .filter(|p| p.len() == 2)
        .map(|p| {
            let EventKind::ModelRequest(_) = &p[0].body else {
                panic!("{:?}", p[0].body.name())
            };
            let EventKind::ModelResponse(r) = &p[1].body else {
                panic!("{:?}", p[1].body.name())
            };
            assert_eq!(p[1].caused_by.as_ref(), Some(&p[0].id));
            assert!(p[1].cost.is_some(), "every attempt carries a cost");
            (p[0].ts.unix_millis(), p[1].ts.unix_millis(), r.status)
        })
        .collect()
}

#[tokio::test]
async fn a_429_then_200_succeeds_with_two_recorded_pairs() {
    let r = rig_full(gate_caps(), None, TRANSIENT);
    let out = r
        .router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap();
    assert_eq!(out.response.text, "After the wait.");
    assert_eq!(r.mock.calls(), 2);
    let a = attempts(&r.store);
    assert_eq!(a.len(), 2);
    assert_eq!((a[0].2, a[1].2), (Some(429), Some(200)));
    // The first backoff is 2 s (fake clock advanced, no real sleep).
    assert!(a[1].0 - a[0].1 >= 2_000, "{a:?}");
    let ev = all_events(&r.store);
    assert!(ev[1].cost.as_ref().unwrap().estimated);
    assert_eq!(out.response_event, ev[3].id);
}

#[tokio::test]
async fn retry_after_is_honoured_and_capped() {
    let r = rig_full(gate_caps(), None, TRANSIENT);
    let real = std::time::Instant::now();
    let out = r
        .router
        .chat(&r.gate, &ctx(2), "persona", request())
        .await
        .unwrap();
    assert_eq!(out.response.text, "Seven seconds later.");
    let a = attempts(&r.store);
    let gap = a[1].0 - a[0].1;
    assert!(
        (7_000..8_000).contains(&gap),
        "waited {gap} ms, not Retry-After's 7 s"
    );
    let EventKind::ModelResponse(p) = &all_events(&r.store)[1].body else {
        panic!()
    };
    assert!(
        p.error.as_deref().unwrap_or("").contains("retry after 7 s"),
        "{:?}",
        p.error
    );
    // A Retry-After far in the future is capped at the 120 s ceiling.
    let before = all_events(&r.store).len();
    r.router
        .chat(&r.gate, &ctx(5), "persona", request())
        .await
        .unwrap();
    let ev = all_events(&r.store);
    let gap = ev[before + 2].ts.unix_millis() - ev[before + 1].ts.unix_millis();
    assert!((120_000..121_000).contains(&gap), "waited {gap} ms");
    assert!(
        real.elapsed() < Duration::from_secs(5),
        "slept in real time"
    );
}

// D42: a `Retry-After` of 0 or 1 s must not shorten the exponential
// backoff, or a 429 burst makes hundreds of estimated-cost attempts.
const RETRY_AFTER_ZERO: &str = r#"{"chat": [
  {"persona": "skeptic", "day": 1, "round": 1, "slot": 0, "kind": "turn",
   "status": 429, "retry_after": 0, "raw": "{\"error\":\"rate limited\"}"},
  {"persona": "skeptic", "day": 1, "round": 1, "slot": 0, "kind": "turn",
   "status": 429, "retry_after": 1, "raw": "{\"error\":\"rate limited\"}"},
  {"persona": "skeptic", "day": 1, "round": 1, "slot": 0, "kind": "turn",
   "text": "Backed off anyway.", "usage": {"input": 10, "cached": 0, "output": 10}}
]}"#;

#[tokio::test]
async fn a_short_retry_after_does_not_undercut_backoff() {
    let r = rig_full(gate_caps(), None, RETRY_AFTER_ZERO);
    let out = r
        .router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap();
    assert_eq!(out.response.text, "Backed off anyway.");
    let a = attempts(&r.store);
    assert_eq!(a.len(), 3);
    // Retry-After 0 on retry 0 still waits the 2 s first backoff,
    // Retry-After 1 on retry 1 still waits 4 s.
    assert!(a[1].0 - a[0].1 >= 2_000, "{a:?}");
    assert!(a[2].0 - a[1].1 >= 4_000, "{a:?}");
    assert_eq!(room_llm::backoff_ms(0, Some(0)), 2_000);
    assert_eq!(room_llm::backoff_ms(3, Some(1)), 16_000);
    assert_eq!(room_llm::backoff_ms(0, Some(7)), 7_000);
    assert_eq!(room_llm::backoff_ms(0, Some(100_000)), 120_000);
}

#[tokio::test]
async fn a_400_is_not_retried() {
    let r = rig_full(gate_caps(), None, TRANSIENT);
    let err = r
        .router
        .chat(&r.gate, &ctx(3), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Http { status: 400 }), "{err:?}");
    assert_eq!(r.mock.calls(), 1);
    assert_eq!(attempts(&r.store).len(), 1);
}

#[tokio::test]
async fn retries_give_up_after_the_window_with_the_error() {
    let r = rig_full(gate_caps(), None, TRANSIENT);
    let err = r
        .router
        .chat(&r.gate, &ctx(4), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Http { status: 502 }), "{err:?}");
    let a = attempts(&r.store);
    assert!(a.len() > 3, "{}", a.len());
    assert!(a.iter().all(|x| x.2 == Some(502)));
    let waited: i64 = a.windows(2).map(|w| w[1].0 - w[0].1).sum();
    assert!(
        waited <= RETRY_WINDOW_MS + a.len() as i64 * 100,
        "waited {waited} ms over {} attempts",
        a.len()
    );
    assert!(waited >= RETRY_WINDOW_MS / 2, "gave up early: {waited} ms");
    // Every wait at most 120 s.
    assert!(a.windows(2).all(|w| w[1].0 - w[0].1 <= 120_100), "{a:?}");
    assert_eq!(r.mock.calls(), a.len());
}

/// Answers 503 and pulls the kill switch, as `room stop-all` would while
/// the router waits to retry.
struct FailThenKill(Arc<KillSwitch>);

impl HttpTransport for FailThenKill {
    fn send<'a>(
        &'a self,
        _key: &'a CallKey,
        _req: &'a HttpRequest,
    ) -> room_core::search::BoxFuture<'a, Result<HttpResponse, TransportError>> {
        self.0.pull().unwrap();
        Box::pin(async move {
            Ok(HttpResponse {
                status: 503,
                body: "{}".into(),
                retry_after: None,
            })
        })
    }
}

#[tokio::test]
async fn kill_pulled_between_attempts_stops_retrying() {
    let mut r = rig();
    r.router = Router::new(
        RouterConfig {
            caps: caps(),
            roles: [(
                "persona".to_owned(),
                ModelRef {
                    provider: "mock".into(),
                    model: "mock-1".into(),
                    reasoning: None,
                },
            )]
            .into(),
            embeddings: None,
            kill: r.kill.clone(),
        },
        prices(),
        [(
            "mock".to_owned(),
            Backend {
                adapter: Arc::new(OpenAiCompatible),
                transport: Arc::new(FailThenKill(r.kill.clone())),
                base_url: "mock://llm".into(),
                key: None,
            },
        )]
        .into(),
    );
    let err = r
        .router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Killed), "{err:?}");
    assert_eq!(
        kinds(&r.store),
        ["model.request", "model.response", "kill.pulled"]
    );
}

#[tokio::test]
async fn a_cap_reached_between_attempts_stops_retrying() {
    // Room for one estimate but not two: the failed first attempt's
    // estimated cost fills the week, so the retry is clamped, not sent.
    let r = rig_full(
        GateCaps {
            weekly_usd_cap: 0.004,
            usd_per_day: 75.0,
            ..gate_caps()
        },
        None,
        TRANSIENT,
    );
    let err = r
        .router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            RouterError::Clamped {
                scope: BudgetScope::Week,
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(r.mock.calls(), 1);
    assert_eq!(
        kinds(&r.store),
        ["model.request", "model.response", "budget.clamped"]
    );
}

// Final whole-branch review C1: a room's failure streak. The retry window
// of one call is not enough: a room near its soft cap clamps within one or
// two attempts, pauses, resumes and starts a fresh call, so no single call
// waits the window out and the room never fails. The streak is the time
// since the room's first failed chat `model.response` after its last ok
// one, read from the log (so a budget pause and a restart keep it). Ways
// it can fail, each covered below:
// - A budget pause (or a new call) resets the streak, so the outage loops.
// - A success in between does not reset it, so one later blip fails the
//   room at once.
// - The streak is only checked for turns (reflect, distill, blend, mutate,
//   challenge and vote calls loop on).
// - An embeddings outage (own per-day latch, Task 5 R16) or the auditor's
//   soft failures (`audit.failed`) start a streak the room's chat calls
//   then trip over.
// - (M4) A retry wait ignores the R12 halt, so a room runs ~10 min after
//   another room of the process failed.

const STREAK: &str = r#"{"chat": [
  {"persona": "*", "day": 1, "round": 1, "slot": "*", "kind": "*",
   "status": 503, "raw": "{\"error\":\"overloaded\"}"},
  {"persona": "skeptic", "day": 1, "round": 2, "slot": 0, "kind": "turn",
   "text": "Back.", "usage": {"input": 10, "cached": 0, "output": 10}},
  {"persona": "skeptic", "day": 1, "round": 3, "slot": 0, "kind": "turn",
   "status": 503, "raw": "{\"error\":\"overloaded\"}"},
  {"persona": "skeptic", "day": 1, "round": 3, "slot": 0, "kind": "turn",
   "text": "Recovered.", "usage": {"input": 10, "cached": 0, "output": 10}}
],
 "embedding_failures": [{"day": 1, "status": 503}]
}"#;

const HOUR_MS: i64 = 3_600_000;

/// `kind`'s call in slot 0 of round 1 on day 1, for skeptic.
fn ctx_kind(kind: CallKind) -> CallContext {
    CallContext { kind, ..ctx(1) }
}

#[tokio::test]
async fn a_failure_streak_outlasts_budget_pauses_for_every_room_call_kind() {
    for kind in [
        CallKind::Turn,
        CallKind::Challenge,
        CallKind::Reflect,
        CallKind::Distill,
        CallKind::Blend,
        CallKind::Mutate,
        CallKind::Vote,
    ] {
        // A daily soft cap with room for one estimate, not two: the first
        // attempt fails, its retry clamps (the room would pause).
        let r = rig_full(gate_caps(), Some(0.004), STREAK);
        let err = r
            .router
            .chat(&r.gate, &ctx_kind(kind), "persona", request())
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                RouterError::Clamped {
                    scope: BudgetScope::DaySoft,
                    ..
                }
            ),
            "{kind:?}: {err:?}"
        );
        assert_eq!(r.mock.calls(), 1, "{kind:?}");
        // The window frees a day later; the room resumes and calls again.
        // The provider is still down and the streak is a day old: the
        // room fails with the provider's error instead of pausing again.
        r.clock.advance_millis(25 * HOUR_MS);
        let err = r
            .router
            .chat(&r.gate, &ctx_kind(kind), "persona", request())
            .await
            .unwrap_err();
        assert!(
            matches!(err, RouterError::Http { status: 503 }),
            "{kind:?}: {err:?}"
        );
        assert_eq!(r.mock.calls(), 2, "{kind:?}: no retry past the window");
        assert_eq!(
            kinds(&r.store).last().copied(),
            Some("model.response"),
            "{kind:?}"
        );
    }
}

#[tokio::test]
async fn a_clamp_past_the_streak_returns_the_last_transient_error() {
    // The room's last call failed (503) and its retry clamped. A day later
    // other spend keeps the room's soft cap full, so the next call clamps
    // before it is sent: with the streak past the window that is the
    // provider's last error, not one more pause.
    let mut r = rig_full(gate_caps(), Some(0.004), STREAK);
    let _ = r
        .router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap_err();
    r.clock.advance_millis(25 * HOUR_MS);
    spend(&mut r, 0.004, Some("room-2026-11-05-a"));
    let err = r
        .router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Http { status: 503 }), "{err:?}");
    assert_eq!(r.mock.calls(), 1, "nothing was sent past the cap");
}

#[tokio::test]
async fn a_success_resets_the_failure_streak() {
    let r = rig_full(gate_caps(), None, STREAK);
    // A long outage: the call gives up after the window.
    let err = r
        .router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Http { status: 503 }), "{err:?}");
    r.clock.advance_millis(HOUR_MS);
    // The provider is back: the streak ends.
    let ok = r
        .router
        .chat(&r.gate, &ctx(2), "persona", request())
        .await
        .unwrap();
    assert_eq!(ok.response.text, "Back.");
    r.clock.advance_millis(HOUR_MS);
    // A fresh blip is retried, not failed as part of the old outage.
    let before = r.mock.calls();
    let ok = r
        .router
        .chat(&r.gate, &ctx(3), "persona", request())
        .await
        .unwrap();
    assert_eq!(ok.response.text, "Recovered.");
    assert_eq!(r.mock.calls() - before, 2);
}

#[tokio::test]
async fn audit_and_embedding_failures_do_not_start_the_streak() {
    let r = rig_full(gate_caps(), None, STREAK);
    // The auditor's call (system/auditor, kind audit) fails for its whole
    // window: its failure is soft (`audit.failed`) and stays out of the
    // room's streak.
    let audit = CallContext {
        actor: Actor::system(AUDITOR_ACTOR),
        persona: None,
        kind: CallKind::Audit,
        ..ctx(1)
    };
    let err = r
        .router
        .chat(&r.gate, &audit, "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Http { status: 503 }), "{err:?}");
    // The embeddings provider is down all day (its own latch, R16).
    let err = r
        .router
        .embed(&r.gate, &ctx(1), &["paid digest".to_owned()])
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Http { status: 503 }), "{err:?}");
    r.clock.advance_millis(HOUR_MS);
    // The room's own chat call still gets its retries.
    let ok = r
        .router
        .chat(&r.gate, &ctx(3), "persona", request())
        .await
        .unwrap();
    assert_eq!(ok.response.text, "Recovered.");
}

/// Answers 503 and sets the process's halt, as another room failing would
/// while this room's router waits to retry.
struct FailThenHalt(HaltSignal);

impl HttpTransport for FailThenHalt {
    fn send<'a>(
        &'a self,
        _key: &'a CallKey,
        _req: &'a HttpRequest,
    ) -> room_core::search::BoxFuture<'a, Result<HttpResponse, TransportError>> {
        let _ = self.0.set(room_core::id::RoomId::new("room_2"));
        Box::pin(async move {
            Ok(HttpResponse {
                status: 503,
                body: "{}".into(),
                retry_after: None,
            })
        })
    }
}

#[tokio::test]
async fn a_halt_between_attempts_stops_retrying() {
    let mut r = rig();
    let halt: HaltSignal = Arc::new(std::sync::OnceLock::new());
    r.router = Router::new(
        RouterConfig {
            caps: caps(),
            roles: [(
                "persona".to_owned(),
                ModelRef {
                    provider: "mock".into(),
                    model: "mock-1".into(),
                    reasoning: None,
                },
            )]
            .into(),
            embeddings: None,
            kill: r.kill.clone(),
        },
        prices(),
        [(
            "mock".to_owned(),
            Backend {
                adapter: Arc::new(OpenAiCompatible),
                transport: Arc::new(FailThenHalt(halt.clone())),
                base_url: "mock://llm".into(),
                key: None,
            },
        )]
        .into(),
    );
    r.router.watch_halt(halt);
    let err = r
        .router
        .chat(&r.gate, &ctx(1), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Halted), "{err:?}");
    assert_eq!(kinds(&r.store), ["model.request", "model.response"]);
}

// v2.1 final fix I1: `"arguments": ""` (or whitespace) means no parameters.
#[test]
fn openai_adapter_reads_blank_tool_arguments_as_empty_object() {
    let body = json!({
        "choices": [{"message": {"content": "", "tool_calls": [
            {"id": "c1", "type": "function", "function": {"name": "pass", "arguments": ""}},
            {"id": "c2", "type": "function", "function": {"name": "pass", "arguments": " \n"}}
        ]}, "finish_reason": "tool_calls"}],
        "usage": {"prompt_tokens": 5, "completion_tokens": 5}
    });
    let resp = OpenAiCompatible.parse_chat(&body.to_string()).unwrap();
    for (call, raw) in resp.tool_calls.iter().zip(["", " \n"]) {
        assert_eq!(call.arguments, Some(json!({})));
        assert_eq!(call.raw_arguments, raw, "the raw string is kept as sent");
    }
}
