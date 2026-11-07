//! Web search (design §5.5; v0 Task 11): the Brave adapter, a
//! fixture-backed fake for tests, and the engine's `web_search` tool.
//!
//! A search is the only tool that reaches outside the room. Its walls, in
//! order: a non-blank `query` (else `malformed`); the per-hour call cap
//! `caps.search_calls_per_hour` and (Brave budget, 2026-11-07) the rolling
//! 30-day cap `caps.search_calls_per_month`, both counted from the event
//! log by clock time over every room's news and `web_search` calls (else
//! `clamped`, nothing sent, no cost; [`cap_used`]); the kill switch and the USD caps
//! through [`room_llm::Router::reserve_search`] (v1 Task 2: a reservation
//! at the shared gate; a clamp pauses the room as a model call's would). Then the provider is called once. `tool.result`
//! keeps the provider's body verbatim in `result.raw`, is marked
//! `untrusted`, and carries the search's price as its envelope `cost` (an
//! error counts at the same price, flagged `estimated`), so the caps sum
//! it with model spend. Only the parsed hits reach a prompt, one line each,
//! capped, inside the untrusted block ([`hit_lines`]).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use room_core::event::{Actor, Cost};
use room_core::id::{PersonaId, TurnId};
use room_core::json::Finite;
use room_core::kinds::ToolOutcome;
use room_core::search::{
    BoxFuture, NewsHit, NewsResponse, NewsSupport, SearchError, SearchHit, SearchRequest,
    SearchResponse, WebSearch,
};
use room_llm::{ApiKey, CallContext, CallKind, HttpGet, RouterError};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::prompt::{cap, one_line};

/// Hits asked for per search.
pub const SEARCH_COUNT: u32 = 5;
/// Brave's auth header.
pub const BRAVE_TOKEN_HEADER: &str = "X-Subscription-Token";
pub const BRAVE_PROVIDER: &str = "brave";
pub const FAKE_PROVIDER: &str = "fake";
/// What every hit line in a prompt starts with.
pub const UNTRUSTED_PREFIX: &str = "untrusted web result";
/// The window of `caps.search_calls_per_hour`.
pub const HOUR_MS: i64 = 3_600_000;
// Brave budget (Mustafa 2026-11-07)
/// The window of `caps.search_calls_per_month`: a rolling 30 days.
pub const MONTH_MS: i64 = 30 * 24 * HOUR_MS;

// Brave budget
/// A search cap that is used up: the hourly one or the 30-day one, its
/// limit, and when its window has room again (RFC 3339, `""` if unknown).
pub(crate) struct CapUsed {
    pub month: bool,
    pub limit: u32,
    pub again: String,
}

// Brave budget
/// The first used-up search cap, hourly then monthly, or `None`. Both are
/// counted from the log by clock time over every room's sent searches
/// (news and `web_search`, [`room_store::Store::searches_since`]), so a
/// restart resets neither. Reads the clock once.
pub(crate) fn cap_used(engine: &Engine) -> Result<Option<CapUsed>, EngineError> {
    let caps = engine.router.caps();
    let walls = [
        (false, caps.search_calls_per_hour, HOUR_MS),
        (true, caps.search_calls_per_month(), MONTH_MS),
    ];
    let now = engine.clock().now();
    for (month, limit, window) in walls {
        let since = now
            .checked_add_millis(-window)
            .map(|t| t.to_rfc3339())
            .unwrap_or_default();
        let (sent, oldest) = engine.store.lock().searches_since(&since)?;
        if sent >= limit {
            let again = oldest
                .and_then(|t| room_core::time::Timestamp::parse_rfc3339(&t).ok())
                .and_then(|t| t.checked_add_millis(window))
                .map(|t| t.to_rfc3339())
                .unwrap_or_default();
            return Ok(Some(CapUsed {
                month,
                limit,
                again,
            }));
        }
    }
    Ok(None)
}

/// `s` percent-encoded for a URL query value (RFC 3986 unreserved kept).
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Brave's response body → hits (`web.results[]`: `title`, `url`,
/// `description`). No `web` key means no results.
pub fn parse_brave(body: &str) -> Result<Vec<SearchHit>, SearchError> {
    let v: Value = serde_json::from_str(body).map_err(|e| SearchError::Malformed(e.to_string()))?;
    if !v.is_object() {
        return Err(SearchError::Malformed("body is not a JSON object".into()));
    }
    let Some(results) = v.get("web").and_then(|w| w.get("results")) else {
        return Ok(vec![]);
    };
    let results = results
        .as_array()
        .ok_or_else(|| SearchError::Malformed("web.results is not a list".into()))?;
    let field = |r: &Value, k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    Ok(results
        .iter()
        .map(|r| SearchHit {
            title: field(r, "title"),
            url: field(r, "url"),
            snippet: field(r, "description"),
        })
        .collect())
}

// News from outside (Mustafa 2026-11-06)
/// Brave's news search path, beside its web search path.
pub const BRAVE_WEB_PATH: &str = "/web/search";
pub const BRAVE_NEWS_PATH: &str = "/news/search";
/// Brave news `freshness`: published in the past day.
pub const NEWS_FRESHNESS: &str = "pd";

/// The host of `url` (`https://www.x.org/a` → `x.org`), or `""`.
pub fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = host.split(':').next().unwrap_or("");
    host.strip_prefix("www.")
        .unwrap_or(host)
        .to_ascii_lowercase()
}

/// Brave's news response body → hits (`results[]`: `title`, `url`,
/// `meta_url.hostname`, `page_age` or `age`). No `results` key means no
/// results.
pub fn parse_brave_news(body: &str) -> Result<Vec<NewsHit>, SearchError> {
    let v: Value = serde_json::from_str(body).map_err(|e| SearchError::Malformed(e.to_string()))?;
    if !v.is_object() {
        return Err(SearchError::Malformed("body is not a JSON object".into()));
    }
    let Some(results) = v.get("results") else {
        return Ok(vec![]);
    };
    let results = results
        .as_array()
        .ok_or_else(|| SearchError::Malformed("results is not a list".into()))?;
    let field = |r: &Value, k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    Ok(results
        .iter()
        .map(|r| {
            let url = field(r, "url");
            let meta = r.get("meta_url");
            let named = ["hostname", "netloc"]
                .iter()
                .find_map(|k| meta.and_then(|m| m.get(*k)).and_then(Value::as_str))
                .map(host_of)
                .filter(|h| !h.is_empty());
            let date = ["page_age", "age"]
                .iter()
                .find_map(|k| r.get(*k).and_then(Value::as_str))
                .filter(|d| !d.trim().is_empty())
                .map(str::to_owned);
            NewsHit {
                title: field(r, "title"),
                source: named.unwrap_or_else(|| host_of(&url)),
                url,
                date,
            }
        })
        .collect())
}

/// Brave web search. The key goes only in the `X-Subscription-Token`
/// header; any echo of it in an error body or transport message is
/// replaced with `[redacted]`.
pub struct BraveSearch {
    base_url: String,
    key: ApiKey,
    http: Arc<dyn HttpGet>,
}

impl BraveSearch {
    /// `base_url` is `search.base_url` from `room.toml`
    /// (`https://api.search.brave.com/res/v1/web/search`).
    pub fn new(base_url: impl Into<String>, key: ApiKey, http: Arc<dyn HttpGet>) -> Self {
        Self {
            base_url: base_url.into(),
            key,
            http,
        }
    }

    fn headers(&self) -> BTreeMap<String, String> {
        [
            ("Accept".to_owned(), "application/json".to_owned()),
            (BRAVE_TOKEN_HEADER.to_owned(), self.key.expose().to_owned()),
        ]
        .into()
    }

    // News from outside
    /// The news endpoint: `search.base_url` with its `/web/search` path
    /// replaced by `/news/search`.
    fn news_url(&self) -> Result<String, SearchError> {
        let base = self.base_url.trim_end_matches('/');
        base.strip_suffix(BRAVE_WEB_PATH)
            .map(|b| format!("{b}{BRAVE_NEWS_PATH}"))
            .ok_or_else(|| {
                SearchError::Transport(format!(
                    "search.base_url does not end in {BRAVE_WEB_PATH}, so the news endpoint is unknown"
                ))
            })
    }

    fn scrub(&self, s: &str) -> String {
        let k = self.key.expose();
        if k.is_empty() {
            s.to_owned()
        } else {
            s.replace(k, "[redacted]")
        }
    }
}

impl WebSearch for BraveSearch {
    fn search<'a>(
        &'a self,
        req: &'a SearchRequest,
    ) -> BoxFuture<'a, Result<SearchResponse, SearchError>> {
        Box::pin(async move {
            let url = format!(
                "{}?q={}&count={}",
                self.base_url,
                encode(&req.query),
                req.count
            );
            let resp = self
                .http
                .get(&url, &self.headers())
                .await
                .map_err(|e| SearchError::Transport(self.scrub(&e.0)))?;
            if resp.status == 429 {
                return Err(SearchError::RateLimited);
            }
            if resp.status >= 400 {
                return Err(SearchError::Http {
                    status: resp.status,
                    body: self.scrub(&resp.body),
                });
            }
            let raw = self.scrub(&resp.body);
            let hits = parse_brave(&raw)?;
            Ok(SearchResponse {
                provider: BRAVE_PROVIDER.to_owned(),
                raw,
                hits,
            })
        })
    }

    // News from outside: Brave's news endpoint, beside the web one
    // (`…/web/search` → `…/news/search`), past day only.
    fn news<'a>(
        &'a self,
        req: &'a SearchRequest,
    ) -> BoxFuture<'a, Result<NewsResponse, SearchError>> {
        Box::pin(async move {
            let base = self.news_url()?;
            let url = format!(
                "{base}?q={}&count={}&freshness={NEWS_FRESHNESS}",
                encode(&req.query),
                req.count
            );
            let resp = self
                .http
                .get(&url, &self.headers())
                .await
                .map_err(|e| SearchError::Transport(self.scrub(&e.0)))?;
            if resp.status == 429 {
                return Err(SearchError::RateLimited);
            }
            if resp.status >= 400 {
                return Err(SearchError::Http {
                    status: resp.status,
                    body: self.scrub(&resp.body),
                });
            }
            let raw = self.scrub(&resp.body);
            let hits = parse_brave_news(&raw)?;
            Ok(NewsResponse {
                provider: BRAVE_PROVIDER.to_owned(),
                raw,
                hits,
            })
        })
    }

    fn news_support(&self) -> NewsSupport {
        if self.key.expose().is_empty() {
            NewsSupport::None
        } else {
            NewsSupport::Live
        }
    }
}

/// Test search: `{"queries": {"<query>": <a Brave-shaped body>}}`. A query
/// that is not in the fixture is an error naming it, never an invented
/// result. Bodies are parsed with the Brave parser; `raw` is the body's
/// compact JSON. News from outside: an optional `"news": {"<query>": <a
/// Brave news-shaped body>}` answers [`WebSearch::news`] the same way
/// (`queries` may then be left out).
pub struct FakeSearch {
    queries: BTreeMap<String, String>,
    news: BTreeMap<String, String>,
}

impl FakeSearch {
    pub fn from_json(json: &str) -> Result<Self, SearchError> {
        let v: Value = serde_json::from_str(json)
            .map_err(|e| SearchError::Malformed(format!("search fixture: {e}")))?;
        let bodies = |key: &str| -> BTreeMap<String, String> {
            v.get(key)
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .map(|(k, body)| (k.clone(), body.to_string()))
                .collect()
        };
        let has = |key: &str| v.get(key).is_some_and(Value::is_object);
        if !has("queries") && !has("news") {
            return Err(SearchError::Malformed(
                "search fixture needs a queries object".into(),
            ));
        }
        Ok(Self {
            queries: bodies("queries"),
            news: bodies("news"),
        })
    }

    pub fn from_fixture(path: &Path) -> Result<Self, SearchError> {
        let json = std::fs::read_to_string(path).map_err(|e| {
            SearchError::Transport(format!("search fixture {}: {e}", path.display()))
        })?;
        Self::from_json(&json)
    }
}

impl WebSearch for FakeSearch {
    fn search<'a>(
        &'a self,
        req: &'a SearchRequest,
    ) -> BoxFuture<'a, Result<SearchResponse, SearchError>> {
        Box::pin(async move {
            let raw = self.queries.get(&req.query).ok_or_else(|| {
                SearchError::Transport(format!("no search fixture for query {:?}", req.query))
            })?;
            Ok(SearchResponse {
                provider: FAKE_PROVIDER.to_owned(),
                raw: raw.clone(),
                hits: parse_brave(raw)?,
            })
        })
    }

    fn news<'a>(
        &'a self,
        req: &'a SearchRequest,
    ) -> BoxFuture<'a, Result<NewsResponse, SearchError>> {
        Box::pin(async move {
            let raw = self.news.get(&req.query).ok_or_else(|| {
                SearchError::Transport(format!("no news fixture for query {:?}", req.query))
            })?;
            Ok(NewsResponse {
                provider: FAKE_PROVIDER.to_owned(),
                raw: raw.clone(),
                hits: parse_brave_news(raw)?,
            })
        })
    }

    fn news_support(&self) -> NewsSupport {
        NewsSupport::Fixture
    }
}

/// The prompt text of a stored search result: one line per hit,
/// `untrusted web result <n>: <title> | <url> | <snippet>`, each part
/// capped and flattened to one line, so a hit cannot fake the next line.
/// (`<<<` is neutralised when the prompt is built.)
pub fn hit_lines(result: &Value) -> String {
    let hits = result.get("hits").and_then(Value::as_array);
    let lines: Vec<String> = hits
        .into_iter()
        .flatten()
        .take(SEARCH_COUNT as usize)
        .enumerate()
        .map(|(i, h)| {
            let part = |k: &str| one_line(&cap(h.get(k).and_then(Value::as_str).unwrap_or("")));
            format!(
                "{UNTRUSTED_PREFIX} {}: {} | {} | {}",
                i + 1,
                part("title"),
                part("url"),
                part("snippet")
            )
        })
        .collect();
    if lines.is_empty() {
        format!("{UNTRUSTED_PREFIX}: no results")
    } else {
        lines.join("\n")
    }
}

/// What `web_search` returns to `take_turn` for its `tool.result`.
pub(crate) struct SearchOutcome {
    pub outcome: ToolOutcome,
    pub result: Value,
    pub untrusted: bool,
    pub error: Option<String>,
    pub cost: Option<Cost>,
    /// v1 Task 2: the gate's reservation for a sent search; settled with
    /// the `tool.result` that carries `cost`.
    pub reservation: Option<room_llm::Reservation>,
}

impl SearchOutcome {
    fn plain(outcome: ToolOutcome, message: String) -> Self {
        Self {
            outcome,
            result: json!({ "message": message }),
            untrusted: false,
            error: None,
            cost: None,
            reservation: None,
        }
    }
}

fn priced(usd: Finite, estimated: bool) -> Cost {
    Cost {
        input_tokens: 0,
        cached_tokens: 0,
        output_tokens: 0,
        usd,
        estimated,
    }
}

/// Runs one `web_search` call of `persona`'s turn (see the module doc).
/// Errors only for the kill switch, a budget pause (recorded `room.paused`;
/// the result is then `clamped` and the turn still ends normally — the
/// latch stops the next one) or a store failure.
pub(crate) async fn run(
    engine: &mut Engine,
    persona: &PersonaId,
    actor: &Actor,
    turn_id: &TurnId,
    slot: u32,
    args: &Value,
) -> Result<SearchOutcome, EngineError> {
    let query = args.get("query").and_then(Value::as_str).map(str::trim);
    let Some(query) = query.filter(|q| !q.is_empty()) else {
        return Ok(SearchOutcome::plain(
            ToolOutcome::Malformed,
            format!(
                "web_search needs a non-empty query, like {}.",
                room_tools::tools::example(room_tools::tools::WEB_SEARCH)
            ),
        ));
    };

    // v3 Task 3: a search costs coins; short of them it is a plain failure
    // before anything is reserved or sent.
    if let Some(price) = crate::wealth::price(engine, room_core::kinds::SpendOn::WebSearch)? {
        let have = crate::wealth::spendable(engine, persona)?; // fix round 1
        if have < i64::from(price) {
            return Ok(SearchOutcome::plain(
                ToolOutcome::Failed,
                format!("web_search costs {price} coins; you have {have}"),
            ));
        }
    }

    // v0 Task 12: a USD clamp earlier in this turn latched the pause; a
    // later search of the same turn is clamped at once, without a second
    // `budget.clamped` / `room.paused`.
    if engine.is_paused() {
        return Ok(SearchOutcome::plain(
            ToolOutcome::Clamped,
            "web_search was not sent: the room is paused by a budget wall.".to_owned(),
        ));
    }

    // Per-hour and (Brave budget) per-30-day caps, from the log (a restart
    // resets neither).
    if let Some(CapUsed {
        month,
        limit,
        again,
    }) = cap_used(engine)?
    {
        let message = if month {
            format!(
                "web_search is limited to {limit} calls per 30 days across all rooms and they \
                 are used; nothing was searched. You can search again after {again}."
            )
        } else {
            format!(
                "web_search is limited to {limit} calls per hour and the room has used them; \
                 nothing was searched. You can search again after {again}."
            )
        };
        return Ok(SearchOutcome::plain(ToolOutcome::Clamped, message));
    }

    // Kill switch and USD caps, before anything is sent.
    let ctx = CallContext {
        actor: actor.clone(),
        session_id: Some(engine.session_id()),
        group_id: None,
        turn_id: Some(turn_id.clone()),
        caused_by: None,
        persona: Some(persona.clone()),
        day: engine.day,
        round: engine.round,
        slot,
        kind: CallKind::Turn,
    };
    let provider = engine.search_provider.clone();
    // v1 Task 2: reserved through the shared gate; settled with the
    // `tool.result` that carries its cost (turn.rs).
    let (reservation, usd) = match engine.router.reserve_search(&engine.gate, &ctx, &provider) {
        Ok(r) => r,
        Err(RouterError::Killed) => {
            engine.mark_killed();
            return Err(EngineError::Killed);
        }
        Err(RouterError::Clamped {
            scope,
            counter,
            est_usd,
            est_tokens,
            permanent,
        }) => {
            // v0 Task 14 (D22): with what the pause waits on.
            let reason = crate::turn::budget_pause(
                engine,
                crate::engine::BudgetHold {
                    scope,
                    counter,
                    est_usd,
                    est_tokens,
                    pause_event: room_core::id::EventId::new(""),
                    permanent,
                },
                Some(turn_id),
            )?;
            return Ok(SearchOutcome::plain(
                ToolOutcome::Clamped,
                format!("web_search was not sent: {reason}. The room pauses."),
            ));
        }
        Err(e) => {
            return Ok(SearchOutcome::plain(
                ToolOutcome::Failed,
                format!("web_search is not available: {e}"),
            ));
        }
    };

    let req = SearchRequest {
        query: query.to_owned(),
        count: SEARCH_COUNT,
    };
    let search = engine.search.clone();
    match search.search(&req).await {
        Ok(res) => {
            let hits: Vec<Value> = res
                .hits
                .iter()
                .map(|h| json!({"title": h.title, "url": h.url, "snippet": h.snippet}))
                .collect();
            Ok(SearchOutcome {
                outcome: ToolOutcome::Ok,
                result: json!({
                    "provider": res.provider,
                    "query": query,
                    "raw": res.raw,
                    "hits": hits,
                }),
                untrusted: true,
                error: None,
                cost: Some(priced(usd, false)),
                reservation: Some(reservation),
            })
        }
        Err(e) => {
            let message = format!("web_search failed: {e}");
            Ok(SearchOutcome {
                outcome: ToolOutcome::Failed,
                result: json!({ "message": message }),
                untrusted: false,
                error: Some(e.to_string()),
                // The provider may have billed it: count it at its price.
                cost: Some(priced(usd, true)),
                reservation: Some(reservation),
            })
        }
    }
}
