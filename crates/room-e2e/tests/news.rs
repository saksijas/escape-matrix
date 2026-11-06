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
// Brave budget (2026-11-07): the older scenarios test a headline every
// day, so they ask for one every day with no gap.
const ON: &str = "[news]\nenabled = true\nevery_days = 1\nmin_gap_days = 0\n";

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
                if !user.starts_with("Day ") || !user.contains(", beat ") {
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
            assert_eq!(n.why, Some(NewsWhy::Schedule)); // every_days = 1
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
        let round1 = md.find("### Beat 1").unwrap();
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
                .is_some_and(|u| u.starts_with("Day ") && u.contains(", beat "));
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
        &cfg("[news]\nenabled = true\nper_day = 2\nevery_days = 1\nmin_gap_days = 0\n"),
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

// ---------------------------------------------------------------------
// Brave budget (Mustafa 2026-11-07): news every `every_days` sim days or
// when the room is circling, never within `min_gap_days` of the last
// headline; and a rolling 30-day search cap shared with `web_search`.
//
// Ways it can fail, each covered below:
// - News still arrives every day, or on the wrong days (day 1, day 11), or
//   a skipped day records an event anyway.
// - The loop trigger reads something other than the recorded turns (so
//   replay or a resume would decide otherwise), uses a measure of its own
//   instead of the judge's repetition, or fires on a room that is not
//   repeating itself.
// - The gap is ignored for one of the two triggers, or counts the day
//   itself.
// - `why` is missing, wrong, or written on older-shaped events.
// - The monthly cap is not shared (news and web_search counted apart), is
//   per room, resets on its own, costs money when clamped, pauses the
//   room, or never opens again after 30 days.
// - Bad knobs are accepted.

use room_core::kinds::NewsWhy;
use room_llm::MockTransport as Mock;

/// Rooms long enough for the cadence: no supervisor, no distillation.
fn long_cfg(rounds: u32, news: &str) -> OuterConfig {
    room_e2e::mock_config(&format!(
        "[world]\npopulation = 3\nrounds_per_day = {rounds}\n\
         [persona]\nmutation_rate = 0.0\nstagnation_days = 60\nmemory_retention_days = 60\n{news}"
    ))
}

/// A mock whose turn and challenge texts come from `text(day, round,
/// kind)` for days `1..=days`, with ten_round_day's reflection and a
/// plain fallback for anything else.
fn scripted(days: u32, rounds: u32, text: &dyn Fn(u32, u32, &str) -> String) -> Arc<Mock> {
    let base: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(room_e2e::fixture_path("ten_round_day.mock.json")).unwrap(),
    )
    .unwrap();
    let reflect = base["chat"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == "reflect")
        .unwrap()
        .clone();
    let usage = serde_json::json!({"input": 900, "cached": 0, "output": 30});
    let mut chat = vec![];
    for day in 1..=days {
        for round in 1..=rounds {
            for kind in ["turn", "challenge"] {
                chat.push(serde_json::json!({
                    "persona": "*", "day": day, "round": round, "slot": "*",
                    "kind": kind, "text": text(day, round, kind), "usage": usage,
                }));
            }
        }
    }
    chat.push(reflect);
    chat.push(serde_json::json!({"key": "*", "text": "I am listening.", "usage": usage}));
    let fixture = serde_json::json!({ "chat": chat });
    Arc::new(
        Mock::from_fixture_json(&fixture.to_string())
            .unwrap()
            .requiring_judge(),
    )
}

/// Every turn says something it never said before.
fn varied(day: u32, round: u32, kind: &str) -> String {
    format!(
        "On day {day}, round {round}, I {kind} something new. It is thought {day}-{round}-{kind}."
    )
}

/// Every turn says the same three sentences.
fn circling(_: u32, _: u32, _: &str) -> String {
    "The water is cold. That is still true. I wait here.".to_owned()
}

async fn run_scripted(h: &Harness, cfg: &OuterConfig, mock: Arc<Mock>, days: u32) -> Vec<Event> {
    let router = room_e2e::mock_router(cfg, mock, h.kill_switch(), None);
    let mut engine = Engine::start(
        h.open_store(),
        cfg,
        router,
        fake("news.search.json"),
        h.kill_switch(),
        RoomSetup {
            room_id: RoomId::new("room-news"),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(engine.run(Some(days)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    h.store
        .session_events(&SessionId::new("room-news"))
        .unwrap()
}

/// `(day, why)` of every headline.
fn news_days(ev: &[Event]) -> Vec<(u32, Option<NewsWhy>)> {
    arrived(ev).iter().map(|(_, n)| (n.day, n.why)).collect()
}

/// Whether the store says the room circled on `day`, at the default.
fn circled(h: &Harness, day: u32) -> bool {
    news::circling(
        &h.store,
        &RoomId::new("room-news"),
        day,
        room_core::config::DEFAULT_NEWS_LOOP_THRESHOLD,
    )
    .unwrap()
}

#[tokio::test]
async fn news_arrives_every_ten_days() {
    let h = Harness::new("news_every_ten_days");
    let cfg = long_cfg(1, "[news]\nenabled = true\n");
    let cadence = cfg.news_cadence();
    assert_eq!(
        (cadence.every_days, cadence.min_gap_days),
        (10, 3),
        "the defaults"
    );
    let ev = run_scripted(&h, &cfg, scripted(21, 1, &varied), 21).await;
    assert_eq!(days_ended(&ev), 21);
    assert_eq!(
        news_days(&ev),
        vec![(10, Some(NewsWhy::Schedule)), (20, Some(NewsWhy::Schedule))]
    );
    assert!(failed(&ev).is_empty(), "a day without news records nothing");
    assert_eq!(
        ev.iter()
            .filter(|e| matches!(&e.body, EventKind::ToolCalled(c) if c.tool == NEWS_TOOL))
            .count(),
        2,
        "two searches in 21 days"
    );
    // A room that keeps saying new things never circles.
    for day in 1..=21 {
        assert!(!circled(&h, day), "day {day}");
    }
    // Only day 10's and day 20's turns show a headline.
    for (day, _, user) in turn_prompts(&ev) {
        assert_eq!(
            user.contains("News from outside"),
            day == 10 || day == 20,
            "day {day}"
        );
    }
    h.assert_artifact(&RoomId::new("room-news"));
    h.assert_replay_equal();
}

#[tokio::test]
async fn news_arrives_when_room_circles() {
    let h = Harness::new("news_when_circling");
    let cfg = long_cfg(3, "[news]\nenabled = true\n");
    let ev = run_scripted(&h, &cfg, scripted(7, 3, &circling), 7).await;
    // Every day circles; a loop headline the day after, then three quiet
    // days (the gap), then the next one.
    for day in 1..=7 {
        assert!(circled(&h, day), "day {day}");
    }
    assert_eq!(
        news_days(&ev),
        vec![(2, Some(NewsWhy::Loop)), (6, Some(NewsWhy::Loop))]
    );
    // The measure is the judge's: recomputed from the store's turns.
    let store = h.open_store();
    let room = RoomId::new("room-news");
    let speakers: std::collections::BTreeSet<_> = store
        .turns_on(&room, 1)
        .unwrap()
        .into_iter()
        .map(|t| t.persona_id)
        .collect();
    assert!(speakers.len() >= 2, "{speakers:?}");
    for p in &speakers {
        let turns = store.persona_turns_between(&room, p, 1, 1).unwrap();
        let texts: Vec<&str> = turns.iter().map(|(_, _, t)| t.as_str()).collect();
        let (sentences, repeated, _) = room_engine::supervisor::repetition(&texts);
        assert!(
            f64::from(repeated) >= 0.5 * f64::from(sentences),
            "{p:?}: {repeated} of {sentences}"
        );
    }
    // A loop headline is said to be one in the daily report.
    let report = room_engine::report::render(&store, &room, 2).unwrap();
    assert!(report.contains("(the room was circling)"), "{report}");
    h.assert_artifact(&room);
    h.assert_replay_equal();
}

#[tokio::test]
async fn news_respects_min_gap() {
    // Every 2 days, a 3-day gap, the loop trigger off: days 2 and 6.
    let h = Harness::new("news_min_gap");
    let cfg = long_cfg(
        1,
        "[news]\nenabled = true\nevery_days = 2\nmin_gap_days = 3\nloop_threshold = 1.0\n",
    );
    let ev = run_scripted(&h, &cfg, scripted(8, 1, &circling), 8).await;
    assert_eq!(
        news_days(&ev),
        vec![(2, Some(NewsWhy::Schedule)), (6, Some(NewsWhy::Schedule))]
    );
    assert!(failed(&ev).is_empty());
    h.assert_artifact(&RoomId::new("room-news"));
    h.assert_replay_equal();

    // No gap: every scheduled day.
    let h = Harness::new("news_no_gap");
    let cfg = long_cfg(
        1,
        "[news]\nenabled = true\nevery_days = 2\nmin_gap_days = 0\nloop_threshold = 1.0\n",
    );
    let ev = run_scripted(&h, &cfg, scripted(6, 1, &varied), 6).await;
    let days: Vec<u32> = news_days(&ev).into_iter().map(|(d, _)| d).collect();
    assert_eq!(days, vec![2, 4, 6]);
    h.assert_replay_equal();

    // Bad knobs are refused.
    for bad in [
        "every_days = 0",
        "every_days = 366",
        "min_gap_days = 366",
        "loop_threshold = 0.0",
        "loop_threshold = 1.5",
    ] {
        let toml = format!("[news]\nenabled = true\n{bad}\n");
        let refused = std::panic::catch_unwind(|| cfg_quiet(&toml));
        assert!(refused.is_err(), "{bad} is refused");
    }
}

fn cfg_quiet(news: &str) -> OuterConfig {
    room_e2e::mock_config(&format!("{KNOBS}{news}"))
}

#[tokio::test]
async fn monthly_search_cap_clamps_web_search_and_news() {
    let h = Harness::new("news_monthly_cap");
    let cfg = room_e2e::mock_config_with_cap(&format!("{KNOBS}{ON}"), "search_calls_per_month = 2");
    assert_eq!(cfg.caps.search_calls_per_month(), 2);
    assert_eq!(
        cfg_quiet("").caps.search_calls_per_month(),
        room_core::config::DEFAULT_SEARCH_CALLS_PER_MONTH
    );
    assert_eq!(room_core::config::DEFAULT_SEARCH_CALLS_PER_MONTH, 600);
    let zero = std::panic::catch_unwind(|| {
        room_e2e::mock_config_with_cap(KNOBS, "search_calls_per_month = 0")
    });
    assert!(zero.is_err(), "a zero monthly cap is refused");

    let mut engine = start(
        &h,
        &cfg,
        "room-news",
        7,
        fake("news_budget.search.json"),
        room_e2e::MOCK_PRICES,
    );
    // Day 1: the headline (1) and the innovator's web_search (2) use the
    // month. Day 2: both are clamped, nothing is sent, nothing is spent.
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    let ev = h
        .store
        .session_events(&SessionId::new("room-news"))
        .unwrap();
    let results: Vec<(u32, String, ToolOutcome, bool, String)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == NEWS_TOOL || r.tool == "web_search" => Some((
                e.day.unwrap(),
                r.tool.clone(),
                r.outcome,
                e.cost.is_some(),
                r.result["message"].as_str().unwrap_or("").to_owned(),
            )),
            _ => None,
        })
        .collect();
    let sent: Vec<_> = results.iter().filter(|r| r.3).collect();
    assert_eq!(sent.len(), 2, "{results:#?}");
    assert!(sent.iter().all(|r| r.0 == 1 && r.2 == ToolOutcome::Ok));
    let clamped: Vec<_> = results
        .iter()
        .filter(|r| r.2 == ToolOutcome::Clamped)
        .collect();
    assert_eq!(clamped.len(), 1, "{results:#?}");
    assert_eq!((clamped[0].0, clamped[0].1.as_str()), (2, "web_search"));
    assert!(!clamped[0].3, "a clamped search costs nothing");
    assert!(
        clamped[0].4.contains("2 calls per 30 days"),
        "{}",
        clamped[0].4
    );
    let f = failed(&ev);
    assert_eq!(f.len(), 1);
    assert_eq!((f[0].1.day, f[0].1.why), (2, Some(NewsWhy::Schedule)));
    assert!(
        f[0].1
            .reason
            .starts_with("clamped: search is limited to 2 calls per 30 days"),
        "{}",
        f[0].1.reason
    );
    assert!(
        !ev.iter()
            .any(|e| matches!(e.body, EventKind::RoomPaused(_))),
        "the month's cap never pauses the room"
    );

    // Thirty days later the window has room again.
    h.clock.advance_millis(30 * 24 * 3_600_000);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = h
        .store
        .session_events(&SessionId::new("room-news"))
        .unwrap();
    assert!(
        arrived(&ev).iter().any(|(_, n)| n.day == 3),
        "day 3 has news"
    );
    h.assert_artifact(&RoomId::new("room-news"));
    h.assert_replay_equal();
}
