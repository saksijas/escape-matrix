//! News from outside (Mustafa 2026-11-06).
//!
//! The live rooms turned inward because nothing new ever came in. At the
//! start of a sim day that has news, before round 1, each room receives
//! one real headline (`[news] per_day`, 1 by default). The system chooses
//! it, never the operator, and it is not a topic: nobody is told to
//! discuss it.
//!
//! **Which days** (Brave budget, Mustafa 2026-11-07: "every 10 days or
//! when they start running in circles"; [`due`]). Day `d` has news when
//! - *schedule*: `d` is a multiple of `[news] every_days` (10: days 10,
//!   20, …), or
//! - *loop*: the room was circling on day `d − 1` ([`circling`]): at least
//!   half of the personas who spoke that day have a repetition of at least
//!   `[news] loop_threshold` (0.5 by default),
//!
//! and not when this room had a headline (`news.arrived`) on any of the
//! `[news] min_gap_days` days before `d` (3 by default). Repetition is the
//! supervisor's measure ([`crate::supervisor::repetition`]) over each
//! speaker's spoken, non-blank, non-passed turns of that one day, the turns
//! the store recorded, so a live day, its replay and a resume decide the
//! same. The headline's events carry `why` (`schedule` or `loop`); a day
//! without news records nothing.
//!
//! Per headline: a broad category is drawn with the room's seeded RNG
//! (stream `news`, keyed by day) from [`CATEGORIES`]; the search backend's
//! news mode is asked for that category ([`WebSearch::news`]: Brave's news
//! endpoint, past day); the first usable result (a title, a URL and a
//! source host) is the headline. The call goes through the same walls as a
//! persona's `web_search`: the per-hour and per-30-day search caps
//! ([`crate::search::cap_used`]), the kill switch and
//! the USD caps ([`room_llm::Router::reserve_search`]). It is recorded as
//! `tool.called` / `tool.result` of [`NEWS_TOOL`] by `system/news` (the
//! full request, the provider's raw body, its price as the result's cost;
//! the key never), then `news.arrived {day, category, headline, source,
//! url}` caused by the result. Anything that goes wrong (no key, no usable
//! result, a clamp, the cap, a provider error, the kill switch) is one
//! `news.failed {day, reason}` and the day goes on. A clamp never pauses
//! or parks the room for this; a kill still stops the day after it is
//! recorded. A resumed day that already has its news asks nothing again.
//!
//! Every turn prompt of the day shows the day's headlines in one untrusted
//! block ([`prompt_block`]), and "How the room works" says that a headline
//! may arrive ([`HOW_LINE`]). The reflection prompt does not show it
//! (decision: the day's turns already carry whatever the room made of it).

use room_core::event::{Actor, Cost};
use room_core::id::{EventId, prefix};
use room_core::id::{PersonaId, RoomId};
use room_core::json::Finite;
use room_core::kinds::{
    EventKind, NewsArrived, NewsFailed, NewsWhy, ToolCalled, ToolOutcome, ToolResult,
};
use room_core::search::{NewsHit, NewsSupport, SearchRequest};
use room_llm::{CallContext, CallKind, RouterError};
use serde_json::json;

use crate::engine::{Engine, EngineError};
use crate::prompt::{Untrusted, cap, one_line};
use crate::rng::Rng;
use crate::search::{CapUsed, NEWS_FRESHNESS, cap_used};
use crate::turn::enum_name;

/// The actor of every news event: `system/news`.
pub const NEWS_ACTOR: &str = "news";
/// The tool name the daily news search is recorded under (never offered
/// to a persona).
pub const NEWS_TOOL: &str = "news_search";
/// The fixed, neutral categories a headline is drawn from.
pub const CATEGORIES: [&str; 8] = [
    "world",
    "science",
    "technology",
    "culture",
    "business",
    "health",
    "environment",
    "sport",
];
/// Results asked for per news search (the first usable one is kept).
pub const NEWS_COUNT: u32 = 5;
/// The `source` of the news block in a turn prompt.
pub const NEWS_SOURCE: &str = "news";
/// The line "How the room works" gains while news is on.
pub const HOW_LINE: &str =
    "Now and then a headline from outside may reach the room, as untrusted information.";

/// The `n`-th (from 0) category of `day`, drawn with the room's seed
/// (stream `news`, keyed by day; the index joins the key from the second
/// headline on).
pub fn category(rng_seed: u64, day: u32, n: u32) -> &'static str {
    let day = day.to_string();
    let index = n.to_string();
    let parts: Vec<&str> = if n == 0 {
        vec!["news", &day]
    } else {
        vec!["news", &day, &index]
    };
    let mut rng = Rng::for_draw(rng_seed, &parts);
    let len = u64::try_from(CATEGORIES.len()).unwrap_or(1);
    CATEGORIES[usize::try_from(rng.below(len)).unwrap_or(0)]
}

/// The first usable hit: a title, a URL and a source, none blank.
pub fn first_usable(hits: &[NewsHit]) -> Option<&NewsHit> {
    hits.iter().find(|h| {
        !h.title.trim().is_empty() && !h.url.trim().is_empty() && !h.source.trim().is_empty()
    })
}

/// The day's headlines as one untrusted block for a turn prompt, `None`
/// when none arrived: one line per headline, `News from outside (day N):
/// <headline> — <source>`, each part capped and on one line (`<<<` is
/// neutralised when the prompt is built, as for every untrusted block).
pub fn prompt_block(engine: &Engine) -> Result<Option<Untrusted>, EngineError> {
    if engine.news_per_day == 0 {
        return Ok(None);
    }
    let events = engine
        .store
        .lock()
        .news_events(&engine.room_id, Some(engine.day))?;
    let lines: Vec<String> = events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::NewsArrived(n) => Some(line(n)),
            _ => None,
        })
        .collect();
    if lines.is_empty() {
        return Ok(None);
    }
    Ok(Some(Untrusted {
        source: NEWS_SOURCE.to_owned(),
        id: format!("day-{}", engine.day),
        text: lines.join("\n"),
    }))
}

/// One headline as a prompt line.
pub fn line(n: &NewsArrived) -> String {
    format!(
        "News from outside (day {}): {} — {}",
        n.day,
        one_line(&cap(&n.headline)),
        one_line(&cap(&n.source))
    )
}

// Brave budget (Mustafa 2026-11-07)
/// Whether `room` was circling on `day` (see the module doc): at least
/// half of the personas who spoke that day have a repetition of at least
/// `threshold` (repeated sentences / all sentences of their turns that
/// day). No speaker, no circling. Read from recorded turns only.
pub fn circling(
    store: &room_store::Store,
    room: &RoomId,
    day: u32,
    threshold: f64,
) -> Result<bool, room_store::StoreError> {
    if day == 0 {
        return Ok(false);
    }
    let personas: std::collections::BTreeSet<PersonaId> = store
        .turns_on(room, day)?
        .into_iter()
        .map(|t| t.persona_id)
        .collect();
    let (mut speakers, mut looping) = (0u32, 0u32);
    for p in &personas {
        let turns = store.persona_turns_between(room, p, day, day)?;
        if turns.is_empty() {
            continue; // passed or blank: not speech
        }
        speakers += 1;
        let texts: Vec<&str> = turns.iter().map(|(_, _, t)| t.as_str()).collect();
        let (sentences, repeated, _) = crate::supervisor::repetition(&texts);
        if sentences > 0 && f64::from(repeated) >= threshold * f64::from(sentences) {
            looping += 1;
        }
    }
    Ok(speakers > 0 && 2 * looping >= speakers)
}

// Brave budget
/// Why `day` has news in this room, or `None` when it has none (see the
/// module doc).
pub fn due(engine: &Engine, day: u32) -> Result<Option<NewsWhy>, EngineError> {
    let cadence = engine.news_cadence;
    let store = engine.store.lock();
    let why = if cadence.every_days > 0 && day % cadence.every_days == 0 {
        NewsWhy::Schedule
    } else if circling(
        &store,
        &engine.room_id,
        day.saturating_sub(1),
        cadence.loop_threshold,
    )? {
        NewsWhy::Loop
    } else {
        return Ok(None);
    };
    let from = day.saturating_sub(cadence.min_gap_days);
    let recent = store
        .news_events(&engine.room_id, None)?
        .iter()
        .any(|e| matches!(&e.body, EventKind::NewsArrived(n) if n.day >= from && n.day < day));
    Ok((!recent).then_some(why))
}

/// Fetches the engine's day's headlines that are not recorded yet (see the
/// module doc), when the day has news ([`due`]). `cause` is the day's
/// `day.started`. Errors only for the kill switch (after `news.failed`) or
/// a store failure.
pub async fn arrive(engine: &mut Engine, cause: Option<EventId>) -> Result<(), EngineError> {
    let per_day = engine.news_per_day;
    if per_day == 0 {
        return Ok(());
    }
    let day = engine.day;
    let Some(why) = due(engine, day)? else {
        return Ok(());
    };
    let have = engine
        .store
        .lock()
        .news_events(&engine.room_id, Some(day))?
        .len();
    let have = u32::try_from(have).unwrap_or(u32::MAX);
    for n in have..per_day {
        one(engine, day, n, why, cause.clone()).await?;
    }
    Ok(())
}

fn failed(
    engine: &mut Engine,
    day: u32,
    why: NewsWhy,
    reason: &str,
    cause: Option<EventId>,
) -> Result<(), EngineError> {
    let reason = one_line(&cap(&engine.router.scrub_secrets(reason)));
    let mut new = engine.event_now(
        Actor::system(NEWS_ACTOR),
        EventKind::NewsFailed(NewsFailed {
            day,
            reason,
            why: Some(why),
        }),
    );
    new.caused_by = cause;
    engine.append(new)?;
    Ok(())
}

async fn one(
    engine: &mut Engine,
    day: u32,
    n: u32,
    why: NewsWhy,
    cause: Option<EventId>,
) -> Result<(), EngineError> {
    let category = category(engine.rng_seed, day, n);
    if engine.search.news_support() == NewsSupport::None {
        return failed(
            engine,
            day,
            why,
            "no search key: the search backend has no news mode",
            cause,
        );
    }

    // The per-hour and (Brave budget) per-30-day search caps, shared with
    // the personas' web_search.
    if let Some(CapUsed { month, limit, .. }) = cap_used(engine)? {
        let window = if month { "30 days" } else { "hour" };
        let reason = format!(
            "clamped: search is limited to {limit} calls per {window} and they are used; nothing was searched"
        );
        return failed(engine, day, why, &reason, cause);
    }

    // Kill switch and USD caps, before anything is sent.
    let ctx = CallContext {
        actor: Actor::system(NEWS_ACTOR),
        session_id: Some(engine.session_id()),
        group_id: None,
        turn_id: None,
        caused_by: cause.clone(),
        persona: None,
        day,
        round: engine.round,
        slot: 0,
        kind: CallKind::Turn,
    };
    let provider = engine.search_provider.clone();
    let (reservation, usd) = match engine.router.reserve_search(&engine.gate, &ctx, &provider) {
        Ok(r) => r,
        Err(RouterError::Killed) => {
            engine.mark_killed();
            failed(engine, day, why, "the kill switch is pulled", cause)?;
            return Err(EngineError::Killed);
        }
        Err(RouterError::Store(e)) => return Err(e.into()),
        // The gate recorded `budget.clamped`; the room is not paused.
        Err(RouterError::Clamped { scope, .. }) => {
            let reason = format!(
                "clamped by the {} budget cap; no news today",
                enum_name(&scope)
            );
            return failed(engine, day, why, &reason, cause);
        }
        Err(e) => return failed(engine, day, why, &e.to_string(), cause),
    };

    let req = SearchRequest {
        query: category.to_owned(),
        count: NEWS_COUNT,
    };
    let call_id = engine.ids().next_id(prefix::TOOL_CALL);
    let mut called = engine.event_now(
        Actor::system(NEWS_ACTOR),
        EventKind::ToolCalled(ToolCalled {
            call_id: call_id.clone(),
            tool: NEWS_TOOL.to_owned(),
            args: json!({
                "mode": "news",
                "category": category,
                "query": req.query,
                "count": req.count,
                "freshness": NEWS_FRESHNESS,
            }),
            attempt: 1,
        }),
    );
    called.caused_by = cause;
    let called = engine.append(called)?;

    let search = engine.search.clone();
    let answer = search.news(&req).await;
    let (outcome, result, untrusted, error, estimated) = match &answer {
        Ok(res) => {
            let hits: Vec<_> = res
                .hits
                .iter()
                .map(
                    |h| json!({"title": h.title, "url": h.url, "source": h.source, "date": h.date}),
                )
                .collect();
            (
                ToolOutcome::Ok,
                json!({
                    "provider": res.provider,
                    "query": req.query,
                    "raw": res.raw,
                    "hits": hits,
                }),
                true,
                None,
                false,
            )
        }
        Err(e) => (
            ToolOutcome::Failed,
            json!({ "message": format!("news search failed: {e}") }),
            false,
            Some(e.to_string()),
            // The provider may have billed it: count it at its price.
            true,
        ),
    };
    let mut result_event = engine
        .event_now(
            Actor::system(NEWS_ACTOR),
            EventKind::ToolResult(ToolResult {
                call_id,
                tool: NEWS_TOOL.to_owned(),
                outcome,
                result,
                untrusted,
                error,
            }),
        )
        .caused_by(called.id);
    result_event.cost = Some(priced(usd, estimated));
    let (result, _) = engine.gate.settle_with(reservation, result_event)?;

    let res = match answer {
        Ok(res) => res,
        Err(e) => {
            let reason = format!("provider error: {e}");
            return failed(engine, day, why, &reason, Some(result.id));
        }
    };
    let Some(hit) = first_usable(&res.hits) else {
        return failed(engine, day, why, "no usable result", Some(result.id));
    };
    let body = EventKind::NewsArrived(NewsArrived {
        day,
        category: category.to_owned(),
        headline: hit.title.trim().to_owned(),
        source: hit.source.trim().to_owned(),
        url: hit.url.trim().to_owned(),
        date: hit.date.clone(),
        why: Some(why),
    });
    engine.append(
        engine
            .event_now(Actor::system(NEWS_ACTOR), body)
            .caused_by(result.id),
    )?;
    Ok(())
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
