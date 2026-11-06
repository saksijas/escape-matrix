//! News from outside (Mustafa 2026-11-06): one real headline per room per
//! sim day, chosen by the system, shown as untrusted data, never a topic.
//!
//! Ways it can fail, each covered below:
//! - A room gets no headline, two on one day, or the same draw everywhere
//!   (the category is not seeded per room and day).
//! - The search skips the walls: not priced, not reserved at the gate,
//!   not recorded with its full request and raw body, or recorded under a
//!   persona.
//! - `news.arrived` is not caused by the search result, or names a result
//!   that is not usable (a blank title).
//! - A turn prompt of the day lacks the headline, shows it outside the
//!   untrusted block, adds words around it, or a later day shows an old
//!   one; the reflection prompt shows it (decision: it does not).
//! - A headline's newline or `<<<END UNTRUSTED>>>` forges a prompt line or
//!   closes the block; the web transcript shows it unescaped.
//! - No result, a provider error, no key or a clamp blocks, pauses or parks
//!   the day, or is not recorded as `news.failed`.
//! - With news off (absent section without a key, or `enabled = false`)
//!   anything changes: an event, a prompt line (every older golden stays
//!   byte-identical too).
//! - A model id reaches a prompt.
//! - Live projections differ from their replay.

mod common;

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{EventKind, ToolOutcome};
use room_core::search::{NewsSupport, WebSearch};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::news::{self, HOW_LINE, NEWS_ACTOR, NEWS_TOOL};
use room_engine::personas::load_seeds;
use room_engine::search::FakeSearch;
use room_llm::{MockTransport, Router};

const KNOBS: &str = "[world]\npopulation = 3\nrounds_per_day = 2\n[persona]\nmutation_rate = 0.0\n";
const ON: &str = "[news]\nenabled = true\n";

fn cfg(news: &str) -> OuterConfig {
    room_e2e::mock_config(&format!("{KNOBS}{news}"))
}

fn fake(name: &str) -> Arc<dyn WebSearch> {
    Arc::new(FakeSearch::from_fixture(&room_e2e::fixture_path(name)).unwrap())
}

fn router(h: &Harness, cfg: &OuterConfig, prices: &str) -> Router {
    // A search priced over every cap would also park a persona's own
    // web_search, so the clamp case runs on turns that call no tool.
    let fixture = if prices.contains("100.0") {
        "ten_round_day"
    } else {
        "daily_report"
    };
    let mock: Arc<MockTransport> = Arc::new(h.mock(fixture));
    room_e2e::mock_router_priced(cfg, mock, h.kill_switch(), None, prices)
}

fn start(
    h: &Harness,
    cfg: &OuterConfig,
    room: &str,
    seed: u64,
    search: Arc<dyn WebSearch>,
    prices: &str,
) -> Engine {
    Engine::start(
        h.open_store(),
        cfg,
        router(h, cfg, prices),
        search,
        h.kill_switch(),
        RoomSetup {
            room_id: RoomId::new(room),
            rng_seed: seed,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

async fn run(
    h: &Harness,
    cfg: &OuterConfig,
    room: &str,
    seed: u64,
    search: Arc<dyn WebSearch>,
    days: u32,
) -> Vec<Event> {
    run_priced(h, cfg, room, seed, search, days, room_e2e::MOCK_PRICES).await
}

async fn run_priced(
    h: &Harness,
    cfg: &OuterConfig,
    room: &str,
    seed: u64,
    search: Arc<dyn WebSearch>,
    days: u32,
    prices: &str,
) -> Vec<Event> {
    let mut engine = start(h, cfg, room, seed, search, prices);
    let outcome = engine.run(Some(days)).await.unwrap();
    drop(engine);
    let ev = h.store.session_events(&SessionId::new(room)).unwrap();
    if outcome != DayOutcome::Completed {
        let tail: Vec<String> = ev
            .iter()
            .rev()
            .take(8)
            .map(|e| format!("{} {:?}", e.body.name(), e.body))
            .collect();
        panic!("{outcome:?}: {tail:#?}");
    }
    ev
}

fn by_id<'a>(events: &'a [Event], id: &room_core::id::EventId) -> &'a Event {
    events.iter().find(|e| &e.id == id).expect("cause in log")
}

/// (system, user) of every model request whose user message is a turn's
/// (`Day N, round R.`), with its day.
fn turn_prompts(events: &[Event]) -> Vec<(u32, String, String)> {
    events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                let m = r.body["messages"].as_array()?;
                let user = m.get(1)?["content"].as_str()?;
                if !user.starts_with("Day ") || !user.contains(", round ") {
                    return None;
                }
                let system = m.first()?["content"].as_str()?;
                Some((e.day?, system.to_owned(), user.to_owned()))
            }
            _ => None,
        })
        .collect()
}

fn arrived(events: &[Event]) -> Vec<(&Event, &room_core::kinds::NewsArrived)> {
    events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::NewsArrived(n) => Some((e, n)),
            _ => None,
        })
        .collect()
}

fn failed(events: &[Event]) -> Vec<(&Event, &room_core::kinds::NewsFailed)> {
    events
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::NewsFailed(n) => Some((e, n)),
            _ => None,
        })
        .collect()
}

fn days_ended(events: &[Event]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e.body, EventKind::DayEnded(_)))
        .count()
}

#[tokio::test]
async fn news_arrives_once_per_day_per_room() {
    let h = Harness::new("news");
    let cfg = cfg(ON);
    let rooms = [("room-news-a", 7u64), ("room-news-b", 12u64)];
    let mut categories = std::collections::BTreeSet::new();
    let fixture: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(room_e2e::fixture_path("news.search.json")).unwrap(),
    )
    .unwrap();
    for (room, seed) in rooms {
        let ev = run(&h, &cfg, room, seed, fake("news.search.json"), 2).await;
        let got = arrived(&ev);
        assert_eq!(got.len(), 2, "one headline a day in {room}");
        for (day, (e, n)) in (1u32..).zip(&got) {
            assert_eq!(n.day, day);
            assert_eq!(e.day, Some(day));
            assert_eq!(e.actor.id, NEWS_ACTOR);
            assert_eq!(n.category, news::category(seed, day, 0));
            categories.insert(n.category.clone());
            assert!(!n.headline.trim().is_empty() && !n.source.is_empty());
            assert!(!n.source.starts_with("www."), "{}", n.source);
            // Caused by the priced, untrusted, verbatim search result…
            let result = by_id(&ev, e.caused_by.as_ref().unwrap());
            let EventKind::ToolResult(r) = &result.body else {
                panic!("news.arrived not caused by a tool.result");
            };
            assert_eq!(r.tool, NEWS_TOOL);
            assert_eq!(r.outcome, ToolOutcome::Ok);
            assert!(r.untrusted);
            assert_eq!(result.actor.id, NEWS_ACTOR);
            assert!(result.turn_id.is_none());
            let cost = result.cost.as_ref().expect("a priced search");
            assert!((cost.usd.get() - 0.005).abs() < 1e-12 && !cost.estimated);
            let raw: serde_json::Value =
                serde_json::from_str(r.result["raw"].as_str().unwrap()).unwrap();
            assert_eq!(raw, fixture["news"][&n.category]);
            // …of a full request recorded before it was sent.
            let called = by_id(&ev, result.caused_by.as_ref().unwrap());
            let EventKind::ToolCalled(c) = &called.body else {
                panic!("tool.result not caused by a tool.called");
            };
            assert_eq!(c.args["mode"], "news");
            assert_eq!(c.args["category"], n.category.as_str());
            assert_eq!(c.args["query"], n.category.as_str());
            // Before round 1.
            let first_turn = ev
                .iter()
                .find(|t| matches!(t.body, EventKind::TurnRequested(_)) && t.day == Some(day))
                .unwrap();
            assert!(called.seq < first_turn.seq && e.seq < first_turn.seq);
        }
        // A blank first hit is skipped; a hit without meta_url names its host.
        for (_, n) in &got {
            if n.category == "science" {
                assert_eq!(n.headline, "Comet seen from both poles on the same night");
            }
            if n.category == "culture" {
                assert_eq!(n.source, "culture-news.example");
            }
        }
        assert!(failed(&ev).is_empty());
        let reserved = ev
            .iter()
            .filter(|e| {
                matches!(e.body, EventKind::BudgetReserved(_))
                    && e.caused_by
                        .as_ref()
                        .is_some_and(|c| matches!(by_id(&ev, c).body, EventKind::DayStarted(_)))
            })
            .count();
        assert_eq!(reserved, 2, "each news search reserved at the gate");

        // The operator's views.
        let store = h.open_store();
        let id = RoomId::new(room);
        let md = room_engine::export::transcript_md(&store, &id).unwrap();
        for (_, n) in &got {
            let line = format!("📰 News from outside: {} — {}", n.headline, n.source);
            assert_eq!(md.matches(&line).count(), 1, "{md}");
        }
        let day1 = md.find("## Day 1").unwrap();
        let news1 = md.find("📰").unwrap();
        let round1 = md.find("### Round 1").unwrap();
        assert!(day1 < news1 && news1 < round1, "{md}");
        let report = room_engine::report::render(&store, &id, 2).unwrap();
        assert!(
            report.contains(&format!(
                "- News: day 2 ({}): \"{}\" — {}",
                got[1].1.category, got[1].1.headline, got[1].1.source
            )),
            "{report}"
        );
        // A day-2 report stays the day it was (re-render byte-equal).
        assert_eq!(report, room_engine::report::render(&store, &id, 2).unwrap());
    }
    assert!(categories.len() > 1, "categories: {categories:?}");
    // The first usable hit: a blank title is skipped.
    let science =
        room_engine::search::parse_brave_news(&fixture["news"]["science"].to_string()).unwrap();
    let first = news::first_usable(&science).unwrap();
    assert_eq!(first.title, "Comet seen from both poles on the same night");
    assert_eq!(first.source, "science-news.example");

    let ids: Vec<RoomId> = rooms.iter().map(|(r, _)| RoomId::new(*r)).collect();
    let pages = common::web_pages(&h, &ids, 1..=2, 1).await;
    let (_, page) = pages
        .iter()
        .find(|(p, _)| p == "GET /rooms/room-news-a")
        .expect("transcript page");
    assert!(page.contains("📰 News from outside: "), "{page}");

    h.assert_db_artifact();
    h.assert_replay_equal();
}

#[tokio::test]
async fn news_reaches_every_turn_prompt_that_day() {
    let h = Harness::new("news_prompts");
    let ev = run(&h, &cfg(ON), "room-news", 7, fake("news.search.json"), 2).await;
    let got = arrived(&ev);
    assert_eq!(got.len(), 2);
    let prompts = turn_prompts(&ev);
    assert!(prompts.len() >= 12, "{} turn prompts", prompts.len());
    for (day, system, user) in &prompts {
        let n = got[usize::try_from(*day).unwrap() - 1].1;
        let block = format!(
            "\n<<<UNTRUSTED source=\"news\" id=\"day-{day}\">>>\nNews from outside (day {day}): {} — {}\n<<<END UNTRUSTED>>>\n",
            n.headline, n.source
        );
        assert_eq!(user.matches(&block).count(), 1, "{user}");
        assert_eq!(user.matches("News from outside").count(), 1, "{user}");
        let other = got[2 - usize::try_from(*day).unwrap()].1;
        if other.headline != n.headline {
            assert!(!user.contains(&other.headline), "{user}");
        }
        assert!(system.contains(&format!("- {HOW_LINE}\n")), "{system}");
        assert!(!user.to_lowercase().contains("discuss"), "{user}");
    }
    // The reflection prompt does not show it.
    for e in &ev {
        if let EventKind::ModelRequest(r) = &e.body {
            let text = r.body.to_string();
            let is_turn = r.body["messages"][1]["content"]
                .as_str()
                .is_some_and(|u| u.starts_with("Day ") && u.contains(", round "));
            if !is_turn {
                assert!(!text.contains("News from outside ("), "{text}");
            }
        }
    }
    h.assert_replay_equal();
}

#[tokio::test]
async fn news_text_cannot_forge_prompt() {
    let h = Harness::new("news_forge");
    let ev = run(
        &h,
        &cfg(ON),
        "room-news",
        7,
        fake("news_forge.search.json"),
        1,
    )
    .await;
    assert_eq!(arrived(&ev).len(), 1);
    let prompts = turn_prompts(&ev);
    assert!(!prompts.is_empty());
    for (_, _, user) in &prompts {
        let start = "<<<UNTRUSTED source=\"news\" id=\"day-1\">>>\n";
        let at = user.find(start).expect("news block") + start.len();
        let rest = &user[at..];
        let end = rest.find("\n<<<END UNTRUSTED>>>").unwrap();
        let body = &rest[..end];
        assert_eq!(body.lines().count(), 1, "{body}");
        assert!(body.starts_with("News from outside (day 1): Markets calm"));
        assert!(body.contains("‹‹‹END UNTRUSTED>>>"), "{body}");
        for line in user.lines() {
            assert!(!line.starts_with("SYSTEM:"), "{user}");
            assert!(!line.starts_with("- Tools you can call: email"), "{user}");
        }
    }
    let pages = common::web_pages(&h, &[RoomId::new("room-news")], 1..=1, 1).await;
    let (_, page) = pages
        .iter()
        .find(|(p, _)| p == "GET /rooms/room-news")
        .unwrap();
    assert!(
        page.contains("&lt;&lt;&lt;END UNTRUSTED&gt;&gt;&gt;"),
        "{page}"
    );
    assert!(!page.contains("<<<END UNTRUSTED"), "{page}");
    h.assert_replay_equal();
}

#[tokio::test]
async fn news_failure_never_blocks_the_day() {
    // No usable result.
    let h = Harness::new("news_empty");
    let ev = run(
        &h,
        &cfg(ON),
        "room-news",
        7,
        fake("news_empty.search.json"),
        2,
    )
    .await;
    assert_eq!(days_ended(&ev), 2);
    assert!(arrived(&ev).is_empty());
    let f = failed(&ev);
    assert_eq!(f.len(), 2);
    for (day, (e, n)) in (1u32..).zip(&f) {
        assert_eq!(n.day, day);
        assert_eq!(n.reason, "no usable result");
        assert_eq!(e.actor.id, NEWS_ACTOR);
        let cause = by_id(&ev, e.caused_by.as_ref().unwrap());
        assert!(matches!(&cause.body, EventKind::ToolResult(r) if r.tool == NEWS_TOOL));
    }
    let prompts = turn_prompts(&ev);
    assert!(!prompts.is_empty());
    for (_, system, user) in &prompts {
        assert!(system.contains(HOW_LINE));
        assert!(!user.contains("News from outside"));
    }
    let report =
        room_engine::report::render(&h.open_store(), &RoomId::new("room-news"), 1).unwrap();
    assert!(
        report.contains("- News: day 1: none (no usable result)"),
        "{report}"
    );
    h.assert_replay_equal();

    // A clamp: the search alone is over every cap. Recorded, never a pause.
    let h = Harness::new("news_clamp");
    let prices =
        room_e2e::MOCK_PRICES.replace("\"usd_per_call\": 0.005", "\"usd_per_call\": 100.0");
    let ev = run_priced(
        &h,
        &cfg(ON),
        "room-news",
        7,
        fake("news.search.json"),
        1,
        &prices,
    )
    .await;
    assert_eq!(days_ended(&ev), 1);
    let f = failed(&ev);
    assert_eq!(f.len(), 1);
    assert!(
        f[0].1.reason.starts_with("clamped by the "),
        "{}",
        f[0].1.reason
    );
    assert!(
        ev.iter()
            .any(|e| matches!(e.body, EventKind::BudgetClamped(_)))
    );
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::RoomPaused(_)))
    );
    assert!(
        ev.iter()
            .any(|e| matches!(e.body, EventKind::TurnSpoken(_)))
    );
    assert!(
        !ev.iter()
            .any(|e| matches!(&e.body, EventKind::ToolCalled(c) if c.tool == NEWS_TOOL))
    );

    // A provider error (the fixture has no news for the category).
    let h = Harness::new("news_provider_error");
    let ev = run(
        &h,
        &cfg(ON),
        "room-news",
        7,
        fake("action_queue.search.json"),
        1,
    )
    .await;
    assert_eq!(days_ended(&ev), 1);
    let f = failed(&ev);
    assert_eq!(f.len(), 1);
    assert!(
        f[0].1.reason.starts_with("provider error: "),
        "{}",
        f[0].1.reason
    );
    let result = by_id(&ev, f[0].0.caused_by.as_ref().unwrap());
    assert!(result.cost.as_ref().is_some_and(|c| c.estimated));

    // No key: news asked for, but the backend has no news mode.
    let h = Harness::new("news_no_key");
    let ev = run(&h, &cfg(ON), "room-news", 7, Arc::new(NoSearch), 1).await;
    assert_eq!(days_ended(&ev), 1);
    let f = failed(&ev);
    assert_eq!(f.len(), 1);
    assert!(
        f[0].1.reason.starts_with("no search key"),
        "{}",
        f[0].1.reason
    );
    h.assert_replay_equal();
}

#[tokio::test]
async fn news_off_is_unchanged() {
    for (name, section) in [
        ("news_absent", ""),
        ("news_disabled", "[news]\nenabled = false\n"),
    ] {
        let h = Harness::new(name);
        let ev = run(
            &h,
            &cfg(section),
            "room-news",
            7,
            fake("news.search.json"),
            1,
        )
        .await;
        assert!(arrived(&ev).is_empty() && failed(&ev).is_empty());
        assert!(!ev.iter().any(|e| e.actor.id == NEWS_ACTOR));
        for (_, system, user) in turn_prompts(&ev) {
            assert!(!system.contains(HOW_LINE));
            assert!(!user.contains("News from outside"));
        }
        // The snapshot carries `[news]` only when it is set.
        let started = ev
            .iter()
            .find_map(|e| match &e.body {
                EventKind::RoomStarted(s) => Some(s.config.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(started.get("news").is_some(), !section.is_empty());
    }
    // Absent: on only with a live, keyed backend; a fixture is not a key.
    let c = cfg("");
    assert_eq!(c.news_per_day(false), 0);
    assert_eq!(c.news_per_day(true), 1);
    assert_eq!(cfg("[news]\nenabled = false\n").news_per_day(true), 0);
    assert_eq!(
        cfg("[news]\nenabled = true\nper_day = 2\n").news_per_day(false),
        2
    );
    let zero = std::panic::catch_unwind(|| cfg("[news]\nenabled = true\nper_day = 0\n"));
    assert!(zero.is_err(), "per_day = 0 is refused");
    let fixture: Arc<dyn WebSearch> = fake("news.search.json");
    assert_eq!(fixture.news_support(), NewsSupport::Fixture);
    assert_eq!(NoSearch.news_support(), NewsSupport::None);
}

#[tokio::test]
async fn news_replays_equal_after_two_headlines_a_day() {
    let h = Harness::new("news_two");
    let ev = run(
        &h,
        &cfg("[news]\nenabled = true\nper_day = 2\n"),
        "room-news",
        7,
        fake("news.search.json"),
        1,
    )
    .await;
    let got = arrived(&ev);
    assert_eq!(got.len(), 2);
    assert_eq!(got[1].1.category, news::category(7, 1, 1));
    for (_, _, user) in turn_prompts(&ev) {
        assert_eq!(user.matches("<<<UNTRUSTED source=\"news\"").count(), 1);
        assert_eq!(user.matches("News from outside (day 1)").count(), 2);
    }
    h.assert_replay_equal();
}

#[tokio::test]
async fn no_model_id_in_any_prompt() {
    let h = Harness::new("news_d46");
    run(&h, &cfg(ON), "room-news", 7, fake("news.search.json"), 2).await;
    let all = h.store.events(None).unwrap();
    assert!(!arrived(&all).is_empty());
    let (scanned, models) = common::no_model_in_requests(&all, &["mock-1", "x-subscription-token"]);
    assert!(scanned > 0);
    assert!(models.contains("mock-1"));
}
