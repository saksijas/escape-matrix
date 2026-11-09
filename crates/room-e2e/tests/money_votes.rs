//! v3 Task 4 (plan R16, wealth design): typed proposals are acts. A
//! persona puts a `tax`, a `fine` or a `spend_treasury` to the room's vote
//! with `propose_act`; the vote is the rules' vote; when it passes the act
//! is carried out, checked again against the room as it is then.
//!
//! Scenarios (four personas, wealth on, rng seed 7; one fixture each,
//! `money_votes_<scenario>.mock.json`, vote ids are `vote_0001`...):
//! - `wealth_tax_equal_shares`: balances 20/12/12/12, 25% on wealth shared
//!   equally: taken 5/3/3/3, shares 3 each, the treasury gets the 2 over.
//! - `income_tax_standing`: a passed income tax is applied at every later
//!   day start until a rate 0 passes.
//! - `fine_capped_at_balance`: fining 50 coins from a persona with 7 takes 7.
//! - `spend_treasury_checked_at_close`: two payments of 6 from a treasury of
//!   8: the second finds 2 at close and is rejected.
//! - `act_refusals`: a rate of 1.5, an unknown persona, an envoy in a room
//!   without neighbours, a second open act and malformed terms open no vote.
//! - `vote_lines_show_acts`: open act votes read as plain lines.
//! - `act_settled_after_a_stop`: a vote closed (and one passed) by a process
//!   that stopped before the effect gets its effect once on resume.
//!
//! Ways it can fail, each covered below: an effect applied twice or never;
//! an act recorded as passed that the room could not carry out; coins lost
//! (`coins_conserved`); a refusal that records a vote; replay differences.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, Event};
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{Account, EventKind, MintWhy, PaySide, ToolOutcome};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use serde_json::{Value, json};

mod common;

const ROOM: &str = "room-money";
const SEED: u64 = 7;

fn cfg(beats: u32) -> OuterConfig {
    room_e2e::with_traits(room_e2e::mock_config(&format!(
        "[world]\npopulation = 4\nrounds_per_day = {beats}\n\
         [persona]\nmutation_rate = 0.0\nstagnation_days = 30\n[society]\nwealth = true\nincome = 2\n"
    )))
}

fn start(h: &Harness, cfg: &OuterConfig, fixture: &str) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, Arc::new(h.mock(fixture)), kill.clone(), None);
    Engine::start(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: SEED,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

fn room() -> RoomId {
    RoomId::new(ROOM)
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn payload(e: &Event) -> Value {
    serde_json::to_value(&e.body).unwrap()["payload"].clone()
}

fn of<'a>(ev: &'a [Event], kind: &str) -> Vec<&'a Event> {
    ev.iter().filter(|e| e.body.name() == kind).collect()
}

fn balance(h: &Harness, who: &str) -> i64 {
    h.store
        .balance(&room(), &Account::Persona(PersonaId::new(who)))
        .unwrap()
}

fn treasury(h: &Harness) -> i64 {
    h.store.balance(&room(), &Account::Treasury).unwrap()
}

fn finish(h: &Harness) {
    h.assert_replay_equal();
    h.assert_rooms_replay_apart(&[events(h)]);
    common::coins_conserved(h, &room());
}

fn test_event(engine: &Engine, body: EventKind) {
    let new = engine.event(Actor::system("test"), body);
    engine.store.lock().append(new).unwrap();
}

/// After day 1: no more income, so the balances set up below hold.
fn no_income(engine: &Engine) {
    let (from, mut value) = engine
        .store
        .lock()
        .current_rule(&engine.room_id, "economy")
        .unwrap()
        .unwrap();
    value["income"] = json!(0);
    test_event(
        engine,
        EventKind::RuleApplied(room_core::kinds::RuleApplied {
            rule: "economy".into(),
            from_version: Some(from),
            to_version: from + 1,
            value,
            provenance: room_core::event::Provenance {
                by: room_core::event::By {
                    kind: room_core::event::ByKind::System,
                    id: "test".into(),
                    via: "test".into(),
                },
                reason: "test".into(),
                evidence: vec![],
            },
        }),
    );
}

fn mint(engine: &Engine, to: &str, amount: u32) {
    test_event(
        engine,
        EventKind::WealthMinted(room_core::kinds::WealthMinted {
            to: Account::Persona(PersonaId::new(to)),
            amount,
            why: MintWhy::Citation,
            note_id: None,
            cited_by: None,
        }),
    );
}

fn pay(engine: &Engine, from: Account, to: Account, amount: u32) {
    test_event(
        engine,
        EventKind::WealthPaid(room_core::kinds::WealthPaid {
            transfer_id: format!("test_{amount}"),
            from,
            to,
            amount,
            memo: "test".into(),
            side: PaySide::Both,
        }),
    );
}

fn who(p: &str) -> Account {
    Account::Persona(PersonaId::new(p))
}

fn results(ev: &[Event], tool: &str) -> Vec<(ToolOutcome, Value)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == tool => Some((r.outcome, r.result.clone())),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn wealth_tax_equal_shares() {
    let h = Harness::new("money_votes_wealth_tax");
    let mut engine = start(&h, &cfg(2), "money_votes_wealth_tax");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    no_income(&engine);
    mint(&engine, "moderator", 8);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    assert_eq!(of(&ev, "act.proposed").len(), 1);
    assert_eq!(of(&ev, "act.passed").len(), 1);
    let taxed = of(&ev, "wealth.taxed");
    assert_eq!(taxed.len(), 1);
    let p = payload(taxed[0]);
    assert_eq!(p["vote_id"], "vote_0001");
    assert_eq!(p["taken"]["moderator"], 5);
    for other in ["innovator", "video-desk", "translator"] {
        assert_eq!(p["taken"][other], 3, "{p}");
    }
    for any in ["innovator", "moderator", "video-desk", "translator"] {
        assert_eq!(p["shares"][any], 3, "{p}");
    }
    assert_eq!(p["treasury"], 2);
    assert_eq!(balance(&h, "moderator"), 18);
    assert_eq!(balance(&h, "innovator"), 12);
    assert_eq!(treasury(&h), 2);
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn income_tax_standing() {
    let h = Harness::new("money_votes_income_tax");
    let mut engine = start(&h, &cfg(2), "money_votes_income_tax");
    assert_eq!(engine.run(Some(4)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    assert_eq!(of(&ev, "act.passed").len(), 2);
    let taxed: Vec<(Option<u32>, Value)> = of(&ev, "wealth.taxed")
        .into_iter()
        .map(|e| (e.day, payload(e)))
        .collect();
    // Day 2 and day 3 starts; day 1 passed after its start, day 4 follows
    // the repeal.
    assert_eq!(
        taxed.iter().map(|(d, _)| *d).collect::<Vec<_>>(),
        vec![Some(2), Some(3)]
    );
    for (_, p) in &taxed {
        assert!(p.get("vote_id").is_none(), "{p}");
        assert_eq!(p["from"], "income");
        assert_eq!(p["treasury"], 4);
        for any in ["innovator", "moderator", "video-desk", "translator"] {
            assert_eq!(p["taken"][any], 1, "{p}");
        }
    }
    assert_eq!(treasury(&h), 8);
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn fine_capped_at_balance() {
    let h = Harness::new("money_votes_fine");
    let mut engine = start(&h, &cfg(2), "money_votes_fine");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    no_income(&engine);
    pay(&engine, who("video-desk"), who("moderator"), 5);
    assert_eq!(balance_of(&engine, "video-desk"), 7);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let fined = of(&ev, "wealth.fined");
    assert_eq!(fined.len(), 1);
    let p = payload(fined[0]);
    assert_eq!(
        (p["asked"].clone(), p["taken"].clone()),
        (json!(50), json!(7))
    );
    assert_eq!(p["vote_id"], "vote_0001");
    assert_eq!(balance(&h, "video-desk"), 0);
    assert_eq!(treasury(&h), 7);
    finish(&h);
    h.assert_artifact(&room());
}

fn balance_of(engine: &Engine, who: &str) -> i64 {
    engine
        .store
        .lock()
        .balance(&engine.room_id, &Account::Persona(PersonaId::new(who)))
        .unwrap()
}

#[tokio::test]
async fn spend_treasury_checked_at_close() {
    let h = Harness::new("money_votes_spend");
    let mut engine = start(&h, &cfg(2), "money_votes_spend");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    no_income(&engine);
    pay(&engine, who("innovator"), Account::Treasury, 8);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    // The first payment passes and is made; the second finds 2 coins.
    let paid: Vec<Value> = of(&ev, "wealth.paid")
        .into_iter()
        .map(payload)
        .filter(|p| p["memo"] == "for the lamp" || p["memo"] == "for the desk")
        .collect();
    assert_eq!(paid.len(), 1, "{paid:?}");
    assert_eq!(paid[0]["memo"], "for the lamp");
    assert_eq!(paid[0]["from"], "treasury");
    assert_eq!(of(&ev, "act.passed").len(), 2);
    let rejected = of(&ev, "act.rejected");
    assert_eq!(rejected.len(), 1);
    let r = payload(rejected[0]);
    assert_eq!(r["vote_id"], "vote_0002");
    assert!(
        r["reason"]
            .as_str()
            .unwrap()
            .contains("the treasury holds 2 coins"),
        "{r}"
    );
    assert_eq!(balance(&h, "video-desk"), 12 + 6);
    assert_eq!(treasury(&h), 2);
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn act_refusals() {
    let h = Harness::new("money_votes_refusals");
    let mut engine = start(&h, &cfg(1), "money_votes_refusals");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let r: Vec<ToolOutcome> = results(&ev, "propose_act")
        .into_iter()
        .map(|(o, _)| o)
        .collect();
    use ToolOutcome::{Clamped, Failed, Ok};
    assert_eq!(r, vec![Failed, Failed, Failed, Ok, Clamped, Failed]);
    let msgs: Vec<String> = results(&ev, "propose_act")
        .into_iter()
        .map(|(_, v)| v["message"].as_str().unwrap().to_owned())
        .collect();
    assert!(msgs[0].contains("0 to 1"), "{}", msgs[0]);
    assert!(msgs[1].contains("no one in the room"), "{}", msgs[1]);
    assert!(
        msgs[2].contains("not available in this room"),
        "{}",
        msgs[2]
    );
    assert_eq!(of(&ev, "act.proposed").len(), 1);
    assert_eq!(of(&ev, "vote.called").len(), 1);
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn vote_lines_show_acts() {
    let h = Harness::new("money_votes_lines");
    let mut engine = start(&h, &cfg(2), "money_votes_lines");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let tax = "video-desk proposes a tax of 10% on income, shared equally";
    // Beat 2's prompts show both open votes; beat 1's show neither.
    let prompts: Vec<(String, String)> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                let msgs = r.body["messages"].as_array()?;
                let user: String = msgs
                    .iter()
                    .filter(|m| m["role"] == "user")
                    .filter_map(|m| m["content"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                user.contains("Open votes")
                    .then(|| (e.actor.id.clone(), user))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        prompts.len(),
        4,
        "one open-votes block per persona in beat 2"
    );
    for (p, user) in &prompts {
        assert!(
            user.contains("innovator proposes fining Moderator 5 coins: late"),
            "{p}: {user}"
        );
        assert!(user.contains(tax), "{p}: {user}");
    }
    // Both failed (all no): rejected with the tally.
    assert_eq!(of(&ev, "act.rejected").len(), 2);
    assert_eq!(of(&ev, "act.passed").len(), 0);
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn act_settled_after_a_stop() {
    // A process that stopped after `vote.closed` (passed) and after
    // `act.passed` leaves no outcome / no effect; the next close pass
    // finishes both exactly once.
    let h = Harness::new("money_votes_settle");
    let mut engine = start(&h, &cfg(2), "money_votes_lines");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    engine.day = 2;
    engine.round = 1;
    let act = room_core::kinds::Act::Fine {
        persona: PersonaId::new("moderator"),
        amount: 4,
        reason: "stopped".into(),
    };
    let called = |vote: &str| {
        EventKind::VoteCalled(room_core::kinds::VoteCalled {
            vote_id: room_core::id::VoteId::new(vote),
            rule: None,
            patch: None,
            question: None,
            proposer: PersonaId::new("innovator"),
            non_binding: false,
        })
    };
    let closed = |vote: &str| {
        EventKind::VoteClosed(room_core::kinds::VoteClosed {
            vote_id: room_core::id::VoteId::new(vote),
            yes: 4,
            no: 0,
            abstain: 0,
            passed: true,
        })
    };
    for (vote, passed) in [("vote_9001", false), ("vote_9002", true)] {
        let new = engine.event_now(
            Actor::persona("innovator", 1),
            EventKind::ActProposed(room_core::kinds::ActProposed {
                vote_id: room_core::id::VoteId::new(vote),
                act: act.clone(),
                why: String::new(),
            }),
        );
        engine.store.lock().append(new).unwrap();
        let new = engine.event_now(Actor::system("chair"), called(vote));
        engine.store.lock().append(new).unwrap();
        let new = engine.event_now(Actor::system("chair"), closed(vote));
        let c = engine.store.lock().append(new).unwrap();
        if passed {
            let new = engine
                .event_now(
                    Actor::system("acts"),
                    EventKind::ActPassed(room_core::kinds::ActPassed {
                        vote_id: room_core::id::VoteId::new(vote),
                    }),
                )
                .caused_by(c.id);
            engine.store.lock().append(new).unwrap();
        }
    }
    room_engine::votes::close_ready(&mut engine).unwrap();
    room_engine::votes::close_ready(&mut engine).unwrap();
    drop(engine);
    let ev = events(&h);
    assert_eq!(of(&ev, "act.passed").len(), 2);
    assert_eq!(of(&ev, "wealth.fined").len(), 2, "one effect each, once");
    finish(&h);
}
