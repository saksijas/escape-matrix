//! v3.2 Task 2 (Mustafa 2026-11-09): work claims, to the room and to the
//! world.
//!
//! `room_claims` (fixture `claims.mock.json`, four personas, two beats a
//! day, the world desk puts 100 coins in the treasury before day 1):
//! - day 1: innovator claims 10 from the room (`vote_0001`); a second room
//!   claim the same day is clamped; a price of 0 and an unknown id in
//!   `where` are refused. Its own ballot is refused; the other three vote
//!   yes: 3 of 3 → paid 10 of 10.
//! - day 2: moderator claims 10 (`where` names `claim_0001`): 1 yes, 1 no,
//!   one silent → paid 5 (50 %).
//! - day 3: video-desk claims 9: three no → paid 0 (0 %).
//! - day 4: translator asks 1000000, three yes: owed 1000000, the treasury
//!   holds 85 → paid 85, short by 999915.
//!
//! `world_claims` (fixture `world_claims.mock.json`): four world claims on
//! day 1; a second the same real day is clamped with the real-time
//! wording; the operator pays one in full, counters one, refuses one, and
//! one claimant has left before the answer. Lines reach the claimant (and
//! the room) once on day 2. The store refuses a world settlement from the
//! system, and `room_engine::world` refuses agent-shaped misuse (paying
//! more than asked, settling a room claim, settling twice).
//!
//! Ways it can fail, each covered: a claimant voting on its own claim; a
//! vote waiting for the claimant; wrong rounding; paying more than the
//! treasury; minting for a room claim; a world claim opening a vote; coins
//! lost (`coins_conserved`); a line shown twice or not at all; replay
//! differences.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, Event};
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{Account, ClaimSettled, ClaimTo, EventKind, PersonaRetired};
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
    assert!(
        prompts(&ev, "moderator", 1, 2)
            .iter()
            .any(|t| t.contains("claims 10 coins for: a map of the room's votes")),
    );
    assert!(
        prompts(&ev, "innovator", 1, 2)
            .iter()
            .any(|t| t.contains("This is your own claim: you do not vote on it.")),
    );

    let s = settled(&ev);
    assert_eq!(s.len(), 4, "{s:?}");
    // 100 %: 3 of 3 yes.
    assert_eq!(
        (s[0].yes, s[0].no, s[0].owed, s[0].paid, s[0].shortfall),
        (Some(3), Some(0), 10, 10, 0)
    );
    // 50 %: 1 yes, 1 no, one abstention not counted.
    assert_eq!(
        (s[1].yes, s[1].no, s[1].owed, s[1].paid),
        (Some(1), Some(1), 5, 5)
    );
    // 0 %.
    assert_eq!((s[2].yes, s[2].no, s[2].paid), (Some(0), Some(3), 0));
    // A large ask: the treasury pays what it holds, the rest is recorded.
    assert_eq!(s[3].ask, 1_000_000);
    assert_eq!(
        (s[3].owed, s[3].paid, s[3].shortfall),
        (1_000_000, 85, 999_915)
    );
    assert!(s.iter().all(|c| c.to == ClaimTo::Room));
    // From the treasury, never minted.
    assert_eq!(treasury(&h), 0);
    assert_eq!(coins(&h, "innovator"), 20);
    assert_eq!(coins(&h, "moderator"), 15);
    assert_eq!(coins(&h, "video-desk"), 10);
    assert_eq!(coins(&h, "translator"), 95);
    assert!(of(&ev, "wealth.minted").iter().all(|e| {
        matches!(&e.body, EventKind::WealthMinted(m) if m.why == room_core::kinds::MintWhy::Seed)
    }));
    // The settlement line, the next day.
    assert!(
        prompts(&ev, "translator", 2, 1)
            .iter()
            .any(|t| t.contains("Claim claim_0001 by") && t.contains("3 of 3 yes → paid 10 of 10.")),
    );
    let report = room_engine::report::render(&h.store, &room(), 4).unwrap();
    assert!(report.contains("## Work and world"), "{report}");
    assert!(
        report.contains("the treasury was short by 999915"),
        "{report}"
    );
    finish(&h);
}

#[tokio::test]
async fn world_claims() {
    let h = Harness::new("claims_world");
    let mut engine = start(&h, "world_claims");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h);
    // A world claim opens no vote.
    assert!(of(&ev, "vote.called").is_empty());
    assert_eq!(of(&ev, "claim.filed").len(), 4);
    let r = results(&ev, "innovator", "claim_work");
    assert_eq!(r[1].0, "clamped", "{r:?}");
    assert!(
        r[1].1
            .contains("one claim to the world per real-world day (Europe/Sarajevo)"),
        "{r:?}"
    );
    assert!(r[1].1.contains("after midnight there, in about"), "{r:?}");
    // The claimant sees it waiting.
    assert!(
        prompts(&ev, "innovator", 1, 2)
            .iter()
            .any(|t| t.contains("to the world (asking 20 coins, filed day 1) waits for an answer.")),
    );

    let mut op = h.open_store();
    let open = room_engine::world::open_claims(&op, None).unwrap();
    assert_eq!(open.len(), 4);
    // Agent-shaped misuse is refused.
    assert!(room_engine::world::settle_claim(&mut op, "claim_0001", 21, "too much").is_err());
    assert!(room_engine::world::settle_claim(&mut op, "claim_0001", 6, " ").is_err());
    // The store refuses a world settlement from the system.
    let forged = h
        .store
        .new_event(
            Actor::system("claims"),
            EventKind::ClaimSettled(ClaimSettled {
                claim_id: "claim_0002".into(),
                to: ClaimTo::World,
                claimant: p("moderator"),
                ask: 5,
                yes: None,
                no: None,
                owed: 5,
                paid: 5,
                shortfall: 0,
                reason: None,
            }),
        )
        .session(SessionId::new(ROOM));
    assert!(op.append(forged).is_err());
    let forged = h
        .store
        .new_event(
            Actor::system("wealth"),
            EventKind::WorldProfit(room_core::kinds::WorldProfit {
                amount: 5,
                reason: "x".into(),
            }),
        )
        .session(SessionId::new(ROOM));
    assert!(op.append(forged).is_err());

    // Video-desk leaves before its answer.
    let gone = h
        .store
        .new_event(
            Actor::system("test"),
            EventKind::PersonaRetired(PersonaRetired {
                persona_id: p("video-desk"),
                reason: "test".into(),
                day: 1,
            }),
        )
        .session(SessionId::new(ROOM))
        .day(1);
    op.append(gone).unwrap();

    let id_of = |who: &str| {
        open.iter()
            .find(|(_, c)| c.claimant == p(who))
            .map(|(_, c)| c.filed.claim_id.clone())
            .unwrap()
    };
    let (mine, full, refused, gone) = (
        id_of("innovator"),
        id_of("moderator"),
        id_of("translator"),
        id_of("video-desk"),
    );
    room_engine::world::settle_claim(&mut op, &mine, 6, "your work is not worth that much")
        .unwrap();
    room_engine::world::settle_claim(&mut op, &full, 5, "paid in full").unwrap();
    room_engine::world::settle_claim(&mut op, &refused, 0, "not what was asked for").unwrap();
    room_engine::world::settle_claim(&mut op, &gone, 9, "fine work").unwrap();
    assert!(room_engine::world::settle_claim(&mut op, &mine, 6, "again").is_err());
    assert!(
        room_engine::world::open_claims(&op, None)
            .unwrap()
            .is_empty()
    );
    drop(op);

    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let s = settled(&ev);
    assert_eq!(
        s.iter().map(|c| c.paid).collect::<Vec<_>>(),
        vec![6, 5, 0, 0],
        "counteroffer, full, refused, claimant gone"
    );
    assert_eq!(s[3].claimant, p("video-desk"));
    assert!(
        s[3].reason
            .as_deref()
            .unwrap()
            .contains("has left the room"),
        "{s:?}"
    );
    // New coins to the claimant; the treasury untouched.
    assert_eq!(coins(&h, "innovator"), 16);
    assert_eq!(coins(&h, "moderator"), 15);
    assert_eq!(coins(&h, "translator"), 10);
    assert_eq!(treasury(&h), 10, "only video-desk's inheritance");
    // The lines, once, on day 2's first turn.
    let text = prompts(&ev, "innovator", 2, 1).join("\n");
    assert!(
        text.contains(&format!(
            "From the world (day 2): the world paid you 6 of the 20 you asked for claim \
                 {mine}. Reason: your work is not worth that much"
        )),
        "{text}"
    );
    assert!(
        text.contains(&format!("the world refused Translator's claim {refused}")),
        "{text}"
    );
    let theirs = prompts(&ev, "translator", 2, 1).join("\n");
    assert!(
        theirs.contains(&format!(
            "From the world (day 2): the world refused your claim {refused} (you asked 7). Reason: \
             not what was asked for"
        )),
        "{theirs}"
    );
    assert!(
        prompts(&ev, "innovator", 2, 2)
            .iter()
            .all(|t| !t.contains("From the world")),
        "shown once"
    );
    // The report and the web view list them.
    let report = room_engine::report::render(&h.store, &room(), 2).unwrap();
    assert!(report.contains("## Work and world"), "{report}");
    assert!(
        report.contains("the world paid Innovator 6 of the 20"),
        "{report}"
    );
    let pages = common::web_pages(&h, &[room()], 1..=2, 1).await;
    let world = pages
        .iter()
        .find(|(path, _)| path == "GET /world")
        .map(|(_, body)| body.clone())
        .unwrap();
    assert!(world.contains("World desk"), "{world}");
    assert!(world.contains(&full), "{world}");
    finish(&h);
}
