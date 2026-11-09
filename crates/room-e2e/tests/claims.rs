//! v3.2 Task 2 (Mustafa 2026-11-09): work claims, paid by the room's vote
//! (v3.2.1: never by the world).
//!
//! `room_claims` (fixture `claims.mock.json`, four personas, two beats a
//! day, the world desk puts 100 coins in the treasury before day 1):
//! - day 1: innovator claims 10 from the room (`vote_0001`); a second room
//!   claim the same day is clamped; a price of 0 and an unknown id in
//!   `where` are refused. Its own ballot is refused; the other three vote
//!   yes: 3 of 3 → paid 10 of 10.
//! - day 2: moderator claims 10 (`where` names `claim_0001`): 1 yes, 1 no,
//!   one silent (an abstention, v3.2.1: counts as not yes) → paid
//!   floor(10 × 1 ÷ 3) = 3.
//! - day 3: video-desk claims 9: three no → paid 0 (0 %).
//! - day 4: translator asks 1000000, three yes: owed 1000000, the treasury
//!   holds 87 → paid 87, short by 999913.
//!
//! `legacy_world_claim` (fixture `legacy_world_claim.mock.json`, v3.2.1):
//! the world no longer pays for work. A v3.2 log holding a world
//! `claim.filed` and its operator `claim.settled` still replays, projects
//! and shows in the report and the web view; no resident reads about it;
//! a `claim_work` carrying `to` is refused by the gateway and files nothing.
//!
//! Ways it can fail, each covered: a claimant voting on its own claim; a
//! vote waiting for the claimant; wrong rounding; paying more than the
//! treasury; minting for a room claim; a legacy world claim breaking replay
//! or reaching a prompt; coins lost (`coins_conserved`); a line shown twice
//! or not at all; replay differences.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, Event};
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{Account, ClaimFiled, ClaimSettled, ClaimTo, EventKind};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;

mod common;

const ROOM: &str = "room-claims";

fn cfg() -> OuterConfig {
    room_e2e::with_seeds(room_e2e::with_traits(room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 2\n\
         [persona]\nmutation_rate = 0.0\nstagnation_days = 30\n[society]\nwealth = true\n",
    )))
}

fn start(h: &Harness, fixture: &str) -> Engine {
    let cfg = cfg();
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock(fixture)), kill.clone(), None);
    Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: room(),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

fn room() -> RoomId {
    RoomId::new(ROOM)
}

fn p(id: &str) -> PersonaId {
    PersonaId::new(id)
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn of<'a>(ev: &'a [Event], kind: &str) -> Vec<&'a Event> {
    ev.iter().filter(|e| e.body.name() == kind).collect()
}

fn coins(h: &Harness, who: &str) -> i64 {
    h.store.balance(&room(), &Account::Persona(p(who))).unwrap()
}

fn treasury(h: &Harness) -> i64 {
    h.store.balance(&room(), &Account::Treasury).unwrap()
}

fn settled(ev: &[Event]) -> Vec<ClaimSettled> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ClaimSettled(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

/// The user message of every turn request of `persona` on `day`, round
/// `round`.
fn prompts(ev: &[Event], persona: &str, day: u32, round: u32) -> Vec<String> {
    ev.iter()
        .filter(|e| e.actor.id == persona && e.day == Some(day) && e.round == Some(round))
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) if e.turn_id.is_some() => {
                r.body["messages"][1]["content"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .collect()
}

/// The `tool.result` messages of `tool` calls by `persona`, in order.
fn results(ev: &[Event], persona: &str, tool: &str) -> Vec<(String, String)> {
    let calls: Vec<(String, String)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolCalled(c) if e.actor.id == persona && c.tool == tool => {
                Some((c.call_id.clone(), String::new()))
            }
            _ => None,
        })
        .collect();
    calls
        .into_iter()
        .filter_map(|(id, _)| {
            ev.iter().find_map(|e| match &e.body {
                EventKind::ToolResult(r) if r.call_id == id => Some((
                    serde_json::to_value(r.outcome)
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .to_owned(),
                    r.result["message"].as_str().unwrap_or("").to_owned(),
                )),
                _ => None,
            })
        })
        .collect()
}

fn finish(h: &Harness) {
    h.assert_replay_equal();
    h.assert_rooms_replay_apart(&[events(h)]);
    common::coins_conserved(h, &room());
    h.assert_artifact(&room());
}

#[tokio::test]
async fn room_claims() {
    let h = Harness::new("claims_room");
    let mut engine = start(&h, "claims");
    room_engine::world::profit(&mut h.open_store(), &room(), 100, "seed money for the test")
        .unwrap();
    assert_eq!(engine.run(Some(4)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);

    // Day 1: one claim filed; the clamp and the refusals filed nothing.
    let filed = of(&ev, "claim.filed");
    assert_eq!(filed.len(), 4, "one room claim a day");
    let r = results(&ev, "innovator", "claim_work");
    assert_eq!(r[0].0, "ok", "{r:?}");
    assert!(r[0].1.contains("vote_0001"), "{r:?}");
    assert_eq!(r[1].0, "clamped", "{r:?}");
    assert!(
        r[1].1.contains("one claim to the room per day of the room"),
        "{r:?}"
    );
    assert_eq!(r[2].0, "failed", "{r:?}");
    assert!(r[2].1.contains("`price`"), "{r:?}");
    assert_eq!(r[3].0, "failed", "{r:?}");
    assert!(r[3].1.contains("note_0042"), "{r:?}");
    // The claimant's own ballot is refused, and the vote did not wait.
    let v = results(&ev, "innovator", "vote");
    assert!(v[0].1.contains("your own claim"), "{v:?}");
    let own_ballots = ev.iter().any(|e| {
        matches!(&e.body, EventKind::VoteCast(c) if c.voter == p("innovator") && c.vote_id.as_str() == "vote_0001")
    });
    assert!(!own_ballots);
    // The others see the claim in their open votes.
    assert!(prompts(&ev, "moderator", 1, 2).iter().any(|t| {
        t.contains("claims 10 coins for: a map of the room's votes")
            && t.contains("pays 10 × yes ÷ (yes + no + abstain), rounded down")
    }),);
    assert!(
        prompts(&ev, "innovator", 1, 2)
            .iter()
            .any(|t| t.contains("This is your own claim: you do not vote on it.")),
    );

    let s = settled(&ev);
    assert_eq!(s.len(), 4, "{s:?}");
    // 100 %: 3 of 3 yes.
    assert_eq!(
        (
            s[0].yes,
            s[0].no,
            s[0].abstain,
            s[0].owed,
            s[0].paid,
            s[0].shortfall
        ),
        (Some(3), Some(0), Some(0), 10, 10, 0)
    );
    // v3.2.1: 1 yes, 1 no, one abstention counted as not yes: 10 × 1 ÷ 3.
    assert_eq!(
        (s[1].yes, s[1].no, s[1].abstain, s[1].owed, s[1].paid),
        (Some(1), Some(1), Some(1), 3, 3)
    );
    assert_eq!(room_engine::claims::owed(20, 2, 0, 2), 10, "room_4's case");
    assert_eq!(room_engine::claims::owed(20, 0, 0, 0), 0);
    // 0 %.
    assert_eq!((s[2].yes, s[2].no, s[2].paid), (Some(0), Some(3), 0));
    // A large ask: the treasury pays what it holds, the rest is recorded.
    assert_eq!(s[3].ask, 1_000_000);
    assert_eq!(
        (s[3].owed, s[3].paid, s[3].shortfall),
        (1_000_000, 87, 999_913)
    );
    assert!(s.iter().all(|c| c.to == ClaimTo::Room));
    // From the treasury, never minted.
    assert_eq!(treasury(&h), 0);
    assert_eq!(coins(&h, "innovator"), 20);
    assert_eq!(coins(&h, "moderator"), 13);
    assert_eq!(coins(&h, "video-desk"), 10);
    assert_eq!(coins(&h, "translator"), 97);
    assert!(of(&ev, "wealth.minted").iter().all(|e| {
        matches!(&e.body, EventKind::WealthMinted(m) if m.why == room_core::kinds::MintWhy::Seed)
    }));
    // The settlement line, the next day.
    assert!(
        prompts(&ev, "translator", 2, 1)
            .iter()
            .any(|t| t.contains("Claim claim_0001 by")
                && t.contains("3 of 3 votes yes → paid 10 of 10.")),
    );
    let report = room_engine::report::render(&h.store, &room(), 4).unwrap();
    assert!(report.contains("## Work and world"), "{report}");
    assert!(
        report.contains("the treasury was short by 999913"),
        "{report}"
    );
    finish(&h);
}

// v3.2.1 (Mustafa 2026-11-09): the world no longer pays for work.
#[tokio::test]
async fn legacy_world_claim() {
    let h = Harness::new("claims_legacy_world");
    let mut engine = start(&h, "legacy_world_claim");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);

    // A v3.2 log: innovator's world claim on day 1, the operator's answer
    // after it (as `room world settle` wrote them).
    let mut op = h.open_store();
    let filed = h
        .store
        .new_event(
            Actor::persona("innovator", 1),
            EventKind::ClaimFiled(ClaimFiled {
                claim_id: "claim_0001".into(),
                to: ClaimTo::World,
                vote_id: None,
                what: "a map".into(),
                pointer: "the commons board".into(),
                ask: 20,
            }),
        )
        .session(SessionId::new(ROOM))
        .day(1)
        .round(2);
    let filed = op.append(filed).unwrap();
    let answer = |actor: Actor| {
        h.store
            .new_event(
                actor,
                EventKind::ClaimSettled(ClaimSettled {
                    claim_id: "claim_0001".into(),
                    to: ClaimTo::World,
                    claimant: p("innovator"),
                    ask: 20,
                    yes: None,
                    no: None,
                    abstain: None,
                    owed: 6,
                    paid: 6,
                    shortfall: 0,
                    reason: Some("your work is not worth that much".into()),
                }),
            )
            .session(SessionId::new(ROOM))
            .day(2)
            .caused_by(filed.id.clone())
    };
    // The store still refuses a world settlement from the system.
    assert!(op.append(answer(Actor::system("claims"))).is_err());
    op.append(answer(Actor::operator())).unwrap();
    // A pre-v3.2.1 room claim settlement (no `abstain`; owed by yes ÷
    // (yes + no)) stays as recorded.
    let old = h
        .store
        .new_event(
            Actor::persona("moderator", 1),
            EventKind::ClaimFiled(ClaimFiled {
                claim_id: "claim_0002".into(),
                to: ClaimTo::Room,
                vote_id: Some(room_core::id::VoteId::new("vote_0042")),
                what: "a song".into(),
                pointer: "day 1 speech".into(),
                ask: 20,
            }),
        )
        .session(SessionId::new(ROOM))
        .day(2);
    let old = op.append(old).unwrap();
    let old = h
        .store
        .new_event(
            Actor::system("claims"),
            EventKind::ClaimSettled(ClaimSettled {
                claim_id: "claim_0002".into(),
                to: ClaimTo::Room,
                claimant: p("moderator"),
                ask: 20,
                yes: Some(2),
                no: Some(0),
                abstain: None,
                owed: 20,
                paid: 0,
                shortfall: 20,
                reason: None,
            }),
        )
        .session(SessionId::new(ROOM))
        .day(2)
        .caused_by(old.id);
    op.append(old).unwrap();
    drop(op);
    let before = coins(&h, "innovator");

    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);

    // A `to` (here "world") is refused by the gateway; nothing is filed.
    let r = results(&ev, "innovator", "claim_work");
    assert_eq!(r.len(), 1, "{r:?}");
    assert_eq!(r[0].0, "malformed", "{r:?}");
    assert!(
        r[0].1
            .contains("claim_work takes only what, where, price, not `to`"),
        "{r:?}"
    );
    assert_eq!(of(&ev, "claim.filed").len(), 2, "only the legacy claims");
    assert!(of(&ev, "vote.called").is_empty());
    // The legacy payout stands (new coins, the treasury untouched). No
    // resident reads a world-claim line about it; only the coins block's
    // movement list names the ledger row, as for any coin movement.
    assert_eq!(settled(&ev).len(), 2);
    let legacy = serde_json::to_string(&settled(&ev)[1]).unwrap();
    assert!(!legacy.contains("abstain"), "{legacy}");
    assert_eq!(coins(&h, "innovator"), before);
    for who in ["innovator", "moderator", "translator", "video-desk"] {
        for t in prompts(&ev, who, 2, 1)
            .iter()
            .chain(prompts(&ev, who, 2, 2).iter())
        {
            assert!(!t.contains("From the world"), "{who}: {t}");
            assert!(!t.contains("the world paid"), "{who}: {t}");
            assert!(!t.contains("waits for an answer"), "{who}: {t}");
        }
    }
    // The tool no longer offers `to`.
    let tools = ev
        .iter()
        .find_map(|e| match &e.body {
            EventKind::ModelRequest(r) if e.turn_id.is_some() && e.day == Some(2) => {
                Some(r.body["tools"].to_string())
            }
            _ => None,
        })
        .unwrap();
    assert!(tools.contains("claim_work"), "{tools}");
    assert!(!tools.contains("\"world\""), "{tools}");
    // The report and the web view still show it, as history.
    let report = room_engine::report::render(&h.store, &room(), 2).unwrap();
    assert!(
        report.contains("the world paid Innovator 6 of the 20"),
        "{report}"
    );
    assert!(
        report.contains("2 of 2 yes → owed 20 of 20, paid 0"),
        "{report}"
    );
    let pages = common::web_pages(&h, &[room()], 1..=2, 1).await;
    let world = pages
        .iter()
        .find(|(path, _)| path == "GET /world")
        .map(|(_, body)| body.clone())
        .unwrap();
    assert!(world.contains("World desk"), "{world}");
    assert!(world.contains("claim_0001"), "{world}");
    assert!(!world.contains("Waiting"), "{world}");
    finish(&h);
}
