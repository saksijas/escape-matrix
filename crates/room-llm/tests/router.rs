//! Model router, adapters, prices, secrets and the mock provider.
//!
//! Ways it can fail, each covered below:
//! - A call is made but not recorded, or the response is not linked to its
//!   request (`caused_by`), or the cost is missing from the envelope.
//! - An API key reaches an event (headers not redacted, key echoed in a
//!   body or error).
//! - USD is computed with cached tokens priced as full input, or an unknown
//!   model is called with no price (so the cap cannot be enforced).
//! - A call goes out when the weekly, daily or session cap is already
//!   (or would be) exceeded; spend outside the rolling window still counts.
//! - Clamping writes no `budget.clamped`, or still calls the provider.
//! - A malformed response is retried forever, or not at all, or not recorded.
//! - HTTP and transport errors are not recorded.
//! - Mock fixtures are not deterministic, or a missing fixture is silently
//!   answered.
//! - Embeddings differ between runs, or are not recorded and priced.
//! - Anthropic and OpenAI usage fields are mapped wrongly.

use std::collections::BTreeMap;
use std::sync::Arc;

use room_core::config::{Caps, ModelRef};
use room_core::event::{Actor, Cost, Event};
use room_core::id::{PersonaId, SeqIdGen, SessionId};
use room_core::json::Finite;
use room_core::kinds::{BudgetCounter, BudgetScope, CallOutcome, EventKind, ModelPurpose};
use room_core::time::{FakeClock, Timestamp};
use room_llm::*;
use room_store::Store;
use serde_json::json;

const SECRET: &str = "sk-test-SECRET-123";

fn start() -> Timestamp {
    Timestamp::parse_rfc3339("2026-11-05T19:00:00Z").unwrap()
}

fn caps() -> Caps {
    Caps {
        weekly_usd_cap: 75.0,
        usd_per_day: 5.0,
        usd_per_session: 2.0,
        max_tokens_per_call: 1024,
        max_tokens_per_session: 100_000,
        search_calls_per_hour: 20,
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
  {"persona": "skeptic", "turn": 1, "text": "What kills this?",
   "usage": {"input": 1000, "cached": 400, "output": 100}},
  {"persona": "skeptic", "turn": 2, "text": "",
   "tool_calls": [{"name": "propose_idea", "arguments": {"title": "Digest"}}],
   "usage": {"input": 10, "cached": 0, "output": 10}},
  {"persona": "skeptic", "turn": 3, "raw": "<html>not json</html>"},
  {"persona": "skeptic", "turn": 3, "text": "Recovered.",
   "usage": {"input": 10, "cached": 0, "output": 10}},
  {"persona": "skeptic", "turn": 4, "raw": "garbage"},
  {"persona": "skeptic", "turn": 4, "raw": "garbage again"},
  {"persona": "skeptic", "turn": 5, "status": 500, "raw": "{\"error\":\"boom\"}"}
]}"#;

struct Rig {
    store: Store,
    clock: Arc<FakeClock>,
    mock: Arc<MockTransport>,
    router: Router,
}

fn rig_with(caps: Caps) -> Rig {
    let clock = Arc::new(FakeClock::new(start(), 10));
    let store = Store::open_in_memory(clock.clone(), Arc::new(SeqIdGen::new())).unwrap();
    let mock = Arc::new(MockTransport::from_fixture_json(FIXTURE).unwrap());
    let backend = Backend {
        adapter: Arc::new(OpenAiCompatible),
        transport: mock.clone(),
        base_url: "mock://llm".into(),
        key: Some(ApiKey::new(SECRET)),
    };
    let router = Router::new(
        RouterConfig {
            caps,
            roles: [(
                "persona".to_owned(),
                ModelRef {
                    provider: "mock".into(),
                    model: "mock-1".into(),
                },
            )]
            .into(),
            embeddings: Some(EmbeddingRoute {
                provider: "mock".into(),
                model: "mock-embed".into(),
                dimensions: 8,
            }),
        },
        prices(),
        [("mock".to_owned(), backend)].into(),
    );
    Rig {
        store,
        clock,
        mock,
        router,
    }
}

fn rig() -> Rig {
    rig_with(caps())
}

fn ctx(turn: u32) -> CallContext {
    CallContext {
        actor: Actor::persona("skeptic", 1),
        session_id: Some(SessionId::new("room-2026-11-05-a")),
        group_id: None,
        turn_id: None,
        caused_by: None,
        persona: Some(PersonaId::new("skeptic")),
        turn_index: Some(turn),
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
    }
}

fn all_events(store: &Store) -> Vec<Event> {
    store.events(None).unwrap()
}

fn kinds(store: &Store) -> Vec<&'static str> {
    all_events(store).iter().map(|e| e.body.name()).collect()
}

#[tokio::test]
async fn chat_is_recorded_priced_and_linked() {
    let mut r = rig();
    let out = r
        .router
        .chat(&mut r.store, &ctx(1), "persona", request())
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
    let mut r = rig();
    let out = r
        .router
        .chat(&mut r.store, &ctx(2), "persona", request())
        .await
        .unwrap();
    let call = &out.response.tool_calls[0];
    assert_eq!(call.name, "propose_idea");
    assert_eq!(call.arguments, Some(json!({"title": "Digest"})));
}

#[tokio::test]
async fn secrets_never_reach_the_log() {
    let mut r = rig();
    r.router
        .chat(&mut r.store, &ctx(1), "persona", request())
        .await
        .unwrap();
    r.router
        .chat(&mut r.store, &ctx(5), "persona", request())
        .await
        .unwrap_err();
    let dump = r.store.dump().unwrap();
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
    let mut r = rig();
    let ok = r
        .router
        .chat(&mut r.store, &ctx(3), "persona", request())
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
        .chat(&mut r.store, &ctx(4), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Malformed(_)), "{err:?}");
    assert_eq!(all_events(&r.store).len(), 8, "exactly one retry");
}

#[tokio::test]
async fn http_and_transport_errors_are_recorded() {
    let mut r = rig();
    let err = r
        .router
        .chat(&mut r.store, &ctx(5), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Http { status: 500 }), "{err:?}");
    let EventKind::ModelResponse(p) = &all_events(&r.store)[1].body else {
        panic!()
    };
    assert_eq!((p.outcome, p.status), (CallOutcome::HttpError, Some(500)));

    // No fixture for turn 99: a transport error, recorded, never invented.
    let err = r
        .router
        .chat(&mut r.store, &ctx(99), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::Transport(_)), "{err:?}");
    let EventKind::ModelResponse(p) = &all_events(&r.store)[3].body else {
        panic!()
    };
    assert_eq!((p.outcome, p.status), (CallOutcome::TransportError, None));
}

/// Records earlier spend as a priced model response at the current time.
fn spend(r: &mut Rig, usd: f64, session: Option<&str>) {
    let mut new = r.store.new_event(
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
    });
    r.store.append(new).unwrap();
}

async fn assert_clamped(r: &mut Rig, scope: BudgetScope) {
    let calls = r.mock.calls();
    let before = all_events(&r.store).len();
    let err = r
        .router
        .chat(&mut r.store, &ctx(1), "persona", request())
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
    let mut r = rig_with(Caps {
        usd_per_day: 75.0,
        usd_per_session: 75.0,
        ..caps()
    });
    spend(&mut r, 74.9999, None);
    assert_clamped(&mut r, BudgetScope::Week).await;
    // Eight days later that spend is outside the window.
    r.clock.advance_millis(8 * 24 * 3600 * 1000);
    r.router
        .chat(&mut r.store, &ctx(1), "persona", request())
        .await
        .unwrap();
}

#[tokio::test]
async fn daily_cap_clamps_within_a_week() {
    let mut r = rig_with(Caps {
        usd_per_session: 5.0,
        ..caps()
    });
    spend(&mut r, 4.9999, None);
    assert_clamped(&mut r, BudgetScope::Day).await;
    r.clock.advance_millis(25 * 3600 * 1000);
    r.router
        .chat(&mut r.store, &ctx(1), "persona", request())
        .await
        .unwrap();
}

#[tokio::test]
async fn session_cap_counts_only_this_session() {
    let mut r = rig();
    spend(&mut r, 1.9999, Some("room-2026-11-05-b"));
    r.router
        .chat(&mut r.store, &ctx(1), "persona", request())
        .await
        .unwrap();
    spend(&mut r, 1.9999, Some("room-2026-11-05-a"));
    assert_clamped(&mut r, BudgetScope::Session).await;
}

#[tokio::test]
async fn max_tokens_is_clamped_to_the_per_call_cap() {
    let mut r = rig();
    let mut req = request();
    req.max_tokens = 1_000_000;
    r.router
        .chat(&mut r.store, &ctx(1), "persona", req)
        .await
        .unwrap();
    let EventKind::ModelRequest(q) = &all_events(&r.store)[0].body else {
        panic!()
    };
    assert_eq!(q.body["max_tokens"], 1024);
}

#[tokio::test]
async fn unknown_role_or_price_writes_nothing() {
    let mut r = rig();
    let err = r
        .router
        .chat(&mut r.store, &ctx(1), "judge", request())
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
                },
            )]
            .into(),
            embeddings: None,
        },
        prices(),
        BTreeMap::new(),
    );
    let err = no_price
        .router
        .chat(&mut no_price.store, &ctx(1), "persona", request())
        .await
        .unwrap_err();
    assert!(matches!(err, RouterError::NoPrice { .. }), "{err:?}");
    assert!(all_events(&r.store).is_empty());
    assert!(all_events(&no_price.store).is_empty());
}

#[tokio::test]
async fn embeddings_are_deterministic_recorded_and_priced() {
    let mut r = rig();
    let texts = vec!["paid digest".to_owned(), "friend pricing".to_owned()];
    let a = r.router.embed(&mut r.store, &ctx(1), &texts).await.unwrap();
    let b = r.router.embed(&mut r.store, &ctx(1), &texts).await.unwrap();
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
fn seed_price_table_covers_example_models_and_is_unverified() {
    let table = PriceTable::from_json(include_str!("../../../seeds/prices.json")).unwrap();
    assert!(table.get("anthropic", "claude-haiku-4-5").is_some());
    assert!(table.get("openai", "text-embedding-3-small").is_some());
    assert!(table.entries().iter().all(|p| !p.verified));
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
