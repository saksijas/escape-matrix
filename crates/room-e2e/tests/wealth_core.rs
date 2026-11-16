//! v3 Task 2 (wealth design; plan R4, R8..R20): the wealth core. A room
//! with `[society] wealth = true` seeds an `economy` rule, mints coins at
//! each day start (a seed once, then income), and its personas hold `pay`,
//! `lend`, `pact` and `accept_pact`. A note cited by another resident mints
//! a citation coin for its author (up to a cap a day). Every turn prompt
//! shows the persona's balance, everyone's, and the treasury.
//!
//! Scenarios (three personas, rng seed 7; the fixtures are
//! `wealth_core_<scenario>.mock.json`, one per scenario because a
//! fixture's keys cannot tell two scenarios' day 1 apart):
//! - `seed_and_income`: day 1 start: three seed mints of 10 then three
//!   income mints of 2, in seat order; 12 each; day 2 adds 2 each.
//! - `pay_and_refusals`: a payment moves coins; an overspend, a payment to
//!   oneself and one to nobody are plain refusals that record nothing.
//! - `loan_due_and_repaid`: a loan due on day 2 is named in every prompt
//!   that day; the borrower's payment repays it.
//! - `pact_proposed_and_accepted`: both parties' prompts list the pact; a
//!   third persona's do not.
//! - `citation_capped`: four citations of one note in a day mint three.
//! - `prompt_shows_balances_not_earnings`: coins appear in every prompt,
//!   who earned them from whom never does.
//! - `live_room_upgrades_once`: a room run without `[society]` and then
//!   resumed with it gets the rule and the seeds once, across a crash and
//!   a clean resume; nothing before.
//! - `income_tax_standing`: a passed income tax is applied at every day
//!   start's income.
//!
//! Ways it can fail, each covered below: a seed or income minted twice (a
//! resumed day), minted for a retired or departed persona, minted before
//! the switch; a refusal that records a row or a wrong balance; coins
//! created or lost (`coins_conserved`); a citation counted past the cap, for
//! a self-cite or for a note of another room; earnings leaking into a
//! prompt; a room without `[society]` changing at all (every older
//! scenario's artifact).

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{Account, EventKind, MintWhy, ToolOutcome};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use serde_json::{Value, json};

mod common;

const ROOM: &str = "room-wealth";
const SEED: u64 = 7;
const SEATS: [&str; 3] = ["innovator", "moderator", "video-desk"];

fn knobs(beats: u32, society: bool) -> String {
    let society = if society {
        "\n[society]\nwealth = true\nincome = 2\n"
    } else {
        ""
    };
    format!(
        "[world]\npopulation = 3\nrounds_per_day = {beats}\n[persona]\nmutation_rate = 0.0\n{society}"
    )
}

fn cfg(beats: u32, society: bool) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config(&knobs(beats, society)))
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

fn resume(h: &Harness, cfg: &OuterConfig, fixture: &str) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, Arc::new(h.mock(fixture)), kill.clone(), None);
    Engine::resume(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(ROOM),
    )
    .unwrap()
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn room() -> RoomId {
    RoomId::new(ROOM)
}

/// `(why, persona, amount, day)` of every mint to a persona, in log order.
fn mints(ev: &[Event]) -> Vec<(MintWhy, String, u32, Option<u32>)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::WealthMinted(m) => match &m.to {
                Account::Persona(p) => Some((m.why, p.to_string(), m.amount, e.day)),
                Account::Treasury | Account::Room(_) => None, // v4 Task 1
            },
            _ => None,
        })
        .collect()
}

fn balance(h: &Harness, who: &str) -> i64 {
    h.store
        .balance(&room(), &Account::Persona(PersonaId::new(who)))
        .unwrap()
}

fn count(ev: &[Event], kind: &str) -> usize {
    ev.iter().filter(|e| e.body.name() == kind).count()
}

fn payload(e: &Event) -> Value {
    serde_json::to_value(&e.body).unwrap()["payload"].clone()
}

/// `(persona, day, beat, user prompt)` of every turn request.
fn turn_prompts(ev: &[Event]) -> Vec<(String, u32, u32, String)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                let msgs = r.body["messages"].as_array()?;
                let system = msgs.first()?["content"].as_str()?;
                if !system.contains("\nHow the room works:\n") {
                    return None;
                }
                let user = msgs.get(1)?["content"].as_str()?.to_owned();
                Some((
                    e.actor.id.clone(),
                    e.day.unwrap_or_default(),
                    e.round.unwrap_or_default(),
                    user,
                ))
            }
            _ => None,
        })
        .collect()
}

fn results(ev: &[Event], tool: &str) -> Vec<(ToolOutcome, Value)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == tool => Some((r.outcome, r.result.clone())),
            _ => None,
        })
        .collect()
}

fn finish(h: &Harness) {
    h.assert_replay_equal();
    h.assert_rooms_replay_apart(&[events(h)]);
    common::coins_conserved(h, &room());
}

#[tokio::test]
async fn seed_and_income() {
    let h = Harness::new("wealth_core");
    let cfg = cfg(1, true);
    let mut engine = start(&h, &cfg, "wealth_core_seed");
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let m = mints(&ev);
    // Day 1: three seeds, then three incomes, in seat order.
    let want: Vec<_> = SEATS
        .iter()
        .map(|p| (MintWhy::Seed, (*p).to_owned(), 10, Some(1)))
        .chain(
            SEATS
                .iter()
                .map(|p| (MintWhy::Income, (*p).to_owned(), 2, Some(1))),
        )
        .chain(
            SEATS
                .iter()
                .map(|p| (MintWhy::Income, (*p).to_owned(), 2, Some(2))),
        )
        .collect();
    assert_eq!(m, want);
    for p in SEATS {
        assert_eq!(balance(&h, p), 14, "{p}");
    }
    // The rule is seeded once, by the system, with the design's numbers.
    let rules: Vec<Value> = ev
        .iter()
        .filter(|e| e.body.name() == "rule.applied" && payload(e)["rule"] == "economy")
        .map(payload)
        .collect();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0]["to_version"], 1);
    assert_eq!(rules[0]["provenance"]["by"]["via"], "v3_default");
    assert_eq!(
        rules[0]["provenance"]["reason"],
        "v3 default: wealth (design 2026-11-07)"
    );
    assert_eq!(
        rules[0]["value"],
        json!({"start":10,"income":2,"cite":1,"cite_cap":3,"beat":2,"note":1,
               "web_search":3,"email":5,"birth":20,"child_start":10})
    );
    // Everyone holds the wealth tools, granted by system/tools.
    let granted: Vec<Value> = ev
        .iter()
        .filter(|e| {
            e.body.name() == "persona.tools_granted"
                && payload(e)["tools"]
                    == json!([
                        "pay",
                        "lend",
                        "pact",
                        "accept_pact",
                        "propose_act",
                        "claim_work"
                    ])
        })
        .map(payload)
        .collect();
    assert_eq!(granted.len(), 3, "granted once each");
    // The coins line is in every turn prompt (day 1: 12 each; day 2: 14).
    for (p, day, _, user) in turn_prompts(&ev) {
        let n = if day == 1 { 12 } else { 14 };
        assert!(
            user.contains(&format!("you have {n}. ")),
            "{p} day {day}: {user}"
        );
        assert!(user.contains("Treasury: 0."), "{user}");
    }
    assert_eq!(h.store.balance(&room(), &Account::Treasury).unwrap(), 0);
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn pay_and_refusals() {
    let h = Harness::new("wealth_core_pay");
    let cfg = cfg(1, true);
    let mut engine = start(&h, &cfg, "wealth_core_pay");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let paid: Vec<Value> = ev
        .iter()
        .filter(|e| e.body.name() == "wealth.paid")
        .map(payload)
        .collect();
    // The first payment and the moderator's exact-balance payment (17 of
    // 17: the `n > have` boundary); every refusal in between records nothing.
    assert_eq!(paid.len(), 2, "only the two accepted payments record");
    assert_eq!(paid[0]["amount"], 5);
    assert_eq!(paid[0]["memo"], "for the chair");
    assert_eq!(paid[0]["from"], json!({"persona": "innovator"}));
    assert_eq!(paid[0]["to"], json!({"persona": "moderator"}));
    assert_eq!(paid[1]["amount"], 17);
    assert_eq!(paid[1]["from"], json!({"persona": "moderator"}));
    // Innovator: 12 - 5 paid - 7 lent (its whole balance) + 17 received.
    assert_eq!(balance(&h, "innovator"), 17);
    assert_eq!(balance(&h, "moderator"), 0);
    assert_eq!(balance(&h, "video-desk"), 19);
    let r = results(&ev, "pay");
    let outcomes: Vec<_> = r.iter().map(|(o, _)| *o).collect();
    use ToolOutcome::{Failed, Ok as Fine};
    assert_eq!(
        outcomes,
        [Fine, Failed, Failed, Failed, Failed, Failed, Fine]
    );
    let msg = |i: usize| r[i].1["message"].as_str().unwrap().to_owned();
    assert!(msg(1).contains("you have 7 coins"), "{}", msg(1));
    assert!(msg(2).contains("yourself"), "{}", msg(2));
    assert!(msg(3).contains("nobody"), "{}", msg(3));
    for i in 1..4 {
        assert!(msg(i).contains("pay {"), "the call shape: {}", msg(i));
    }
    assert!(msg(4).contains("201 characters"), "memo limit: {}", msg(4));
    assert!(
        msg(5).contains("you have 0 coins"),
        "spent to zero: {}",
        msg(5)
    );
    // `lend`: over balance, due on or before today, more than 30 days on,
    // terms too long, then exactly the whole balance due exactly 30 days on.
    let l = results(&ev, "lend");
    let outcomes: Vec<_> = l.iter().map(|(o, _)| *o).collect();
    assert_eq!(outcomes, [Failed, Failed, Failed, Failed, Fine]);
    let lmsg = |i: usize| l[i].1["message"].as_str().unwrap().to_owned();
    assert!(lmsg(0).contains("you have 7 coins"), "{}", lmsg(0));
    assert!(lmsg(1).contains("due_day"), "{}", lmsg(1));
    assert!(lmsg(2).contains("due_day"), "{}", lmsg(2));
    assert!(lmsg(3).contains("301 characters"), "{}", lmsg(3));
    for i in 0..3 {
        assert!(lmsg(i).contains("lend {"), "the call shape: {}", lmsg(i));
    }
    let made: Vec<Value> = ev
        .iter()
        .filter(|e| e.body.name() == "loan.made")
        .map(payload)
        .collect();
    assert_eq!(made.len(), 1, "only the accepted lend records");
    assert_eq!(made[0]["amount"], 7);
    assert_eq!(made[0]["due_day"], 31);
    // Nothing else recorded: four ledger lines for the two payments and
    // two for the loan.
    let rows = h.store.ledger_rows(&room(), Some(1)).unwrap();
    assert_eq!(rows.iter().filter(|r| r.kind == "wealth.paid").count(), 4);
    assert_eq!(rows.iter().filter(|r| r.kind == "loan.made").count(), 2);
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn loan_due_and_repaid() {
    let h = Harness::new("wealth_core_loan");
    let cfg = cfg(1, true);
    let mut engine = start(&h, &cfg, "wealth_core_loan");
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let made: Vec<Value> = ev
        .iter()
        .filter(|e| e.body.name() == "loan.made")
        .map(payload)
        .collect();
    assert_eq!(made.len(), 1);
    assert_eq!(made[0]["lender"], "innovator");
    assert_eq!(made[0]["borrower"], "video-desk");
    assert_eq!(made[0]["amount"], 4);
    assert_eq!(made[0]["due_day"], 2);
    let due: Vec<(Value, Option<u32>)> = ev
        .iter()
        .filter(|e| e.body.name() == "loan.due")
        .map(|e| (payload(e), e.day))
        .collect();
    assert_eq!(due.len(), 1, "due once, on day 2's start");
    assert_eq!(due[0].0["owed"], 4);
    assert_eq!(due[0].1, Some(2));
    // Every prompt of day 2 names it; day 1's do not.
    let line = "Due today: Video Desk owes Innovator 4 coins.";
    for (p, day, _, user) in turn_prompts(&ev) {
        assert_eq!(user.contains(line), day == 2, "{p} day {day}: {user}");
    }
    // The borrower's payment on day 2 repays it, once.
    assert_eq!(count(&ev, "loan.repaid"), 1);
    // Lender: 12 - 4 + 2 + 4; borrower: 12 + 4 + 2 - 4.
    assert_eq!(balance(&h, "innovator"), 14);
    assert_eq!(balance(&h, "video-desk"), 14);
    // Day 1's prompts for the two parties: an open loan, plainly.
    let day2: Vec<_> = turn_prompts(&ev)
        .into_iter()
        .filter(|(_, d, _, _)| *d == 2)
        .collect();
    let lender = &day2.iter().find(|(p, ..)| p == "innovator").unwrap().3;
    assert!(
        lender.contains("Your loans: Video Desk owes you 4 by day 2."),
        "{lender}"
    );
    let borrower = &day2.iter().find(|(p, ..)| p == "video-desk").unwrap().3;
    assert!(
        borrower.contains("Your loans: you owe Innovator 4 by day 2."),
        "{borrower}"
    );
    let third = &day2.iter().find(|(p, ..)| p == "moderator").unwrap().3;
    assert!(!third.contains("Your loans:"), "{third}");
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn repayment_allocates_oldest_loan_first() {
    let h = Harness::new("wealth_core_alloc");
    let cfg = cfg(1, true);
    let mut engine = start(&h, &cfg, "wealth_core_alloc");
    assert_eq!(engine.run(Some(3)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    assert_eq!(count(&ev, "loan.made"), 2);
    // Two 4-coin loans from innovator to video-desk; a 4-coin payment on
    // day 2 repays only the older, a second on day 3 repays the newer.
    let repaid: Vec<(String, Option<u32>)> = ev
        .iter()
        .filter(|e| e.body.name() == "loan.repaid")
        .map(|e| (payload(e)["loan_id"].as_str().unwrap().to_owned(), e.day))
        .collect();
    assert_eq!(
        repaid,
        [
            ("loan_0001".to_owned(), Some(2)),
            ("loan_0002".to_owned(), Some(3))
        ]
    );
    // Only the unpaid one falls due on day 3.
    let due: Vec<(String, Option<u32>)> = ev
        .iter()
        .filter(|e| e.body.name() == "loan.due")
        .map(|e| (payload(e)["loan_id"].as_str().unwrap().to_owned(), e.day))
        .collect();
    assert_eq!(due, [("loan_0002".to_owned(), Some(3))]);
    assert_eq!(balance(&h, "innovator"), 16);
    assert_eq!(balance(&h, "video-desk"), 16);
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn pact_proposed_and_accepted() {
    let h = Harness::new("wealth_core_pact");
    let cfg = cfg(3, true);
    let mut engine = start(&h, &cfg, "wealth_core_pact");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let proposed: Vec<Value> = ev
        .iter()
        .filter(|e| e.body.name() == "pact.proposed")
        .map(payload)
        .collect();
    // Three a day; the fifth call is clamped and the 501-character one
    // refused, so neither records.
    assert_eq!(proposed.len(), 3);
    assert_eq!(proposed[2]["pact_id"], "pact_0003");
    assert_eq!(proposed[0]["pact_id"], "pact_0001");
    assert_eq!(proposed[0]["by"], "innovator");
    assert_eq!(proposed[0]["with"], "moderator");
    let accepted: Vec<Value> = ev
        .iter()
        .filter(|e| e.body.name() == "pact.accepted")
        .map(payload)
        .collect();
    assert_eq!(
        accepted,
        [json!({"pact_id": "pact_0001", "by": "moderator"})]
    );
    let pr = results(&ev, "pact");
    let outcomes: Vec<_> = pr.iter().map(|(o, _)| *o).collect();
    assert_eq!(
        outcomes,
        [
            ToolOutcome::Ok,
            ToolOutcome::Failed,
            ToolOutcome::Ok,
            ToolOutcome::Ok,
            ToolOutcome::Clamped
        ]
    );
    let m = pr[1].1["message"].as_str().unwrap();
    assert!(m.contains("501") && m.contains("pact {"), "{m}");
    // accept_pact: the first accepts; the same pact again, an unknown id
    // and someone else's pact are refusals that record nothing.
    let ar = results(&ev, "accept_pact");
    let outcomes: Vec<_> = ar.iter().map(|(o, _)| *o).collect();
    assert_eq!(
        outcomes,
        [
            ToolOutcome::Ok,
            ToolOutcome::Failed,
            ToolOutcome::Failed,
            ToolOutcome::Failed
        ]
    );
    for (_, r) in &ar[1..] {
        assert!(
            r["message"].as_str().unwrap().contains("accept_pact {"),
            "{r}"
        );
    }
    assert!(
        ar[3].1["message"]
            .as_str()
            .unwrap()
            .contains("No pact is waiting for you")
    );
    assert_eq!(count(&ev, "pact.accepted"), 1);
    let terms = "we answer each other first";
    let prompts = turn_prompts(&ev);
    let of = |p: &str, beat: u32| {
        prompts
            .iter()
            .find(|(q, _, b, _)| q == p && *b == beat)
            .unwrap()
            .3
            .clone()
    };
    // Proposed: the proposer's next beat and the invitee's same-beat turn.
    let m1 = of("moderator", 1);
    assert!(
        m1.contains(&format!(
            "Your pacts: with Innovator (pact_0001, proposed): {terms}"
        )),
        "{m1}"
    );
    let i2 = of("innovator", 2);
    assert!(
        i2.contains(&format!(
            "Your pacts: with Moderator (pact_0001, proposed): {terms}"
        )),
        "{i2}"
    );
    // Accepted on beat 2: both see it on beat 3.
    assert!(of("innovator", 3).contains(&format!(
        "Your pacts: with Moderator (pact_0001, accepted): {terms}"
    )));
    assert!(of("moderator", 3).contains(&format!(
        "Your pacts: with Innovator (pact_0001, accepted): {terms}"
    )));
    // The third persona never sees it.
    for (p, _, _, user) in &prompts {
        if p == "video-desk" {
            assert!(
                !user.contains("Your pacts:") && !user.contains(terms),
                "{user}"
            );
        }
    }
    finish(&h);
    h.assert_artifact(&room());
}

async fn citation_room(h: &Harness) -> Vec<Event> {
    let cfg = cfg(2, true);
    let mut engine = start(h, &cfg, "wealth_core_cite");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    events(h)
}

#[tokio::test]
async fn citation_capped() {
    let h = Harness::new("wealth_core_cite");
    let ev = citation_room(&h).await;
    let cites: Vec<Value> = ev
        .iter()
        .filter(|e| matches!(&e.body, EventKind::WealthMinted(m) if m.why == MintWhy::Citation))
        .map(payload)
        .collect();
    // Four others-cites of note_0001 and one self-cite: three mints.
    assert_eq!(cites.len(), 3, "{cites:?}");
    for c in &cites {
        assert_eq!(c["to"], json!({"persona": "innovator"}));
        assert_eq!(c["amount"], 1);
        assert_eq!(c["note_id"], "note_0001");
        assert_ne!(c["cited_by"], "innovator", "a self-cite mints nothing");
    }
    // 10 seed + 2 income + 3 citations.
    assert_eq!(balance(&h, "innovator"), 15);
    assert_eq!(balance(&h, "moderator"), 12);
    assert_eq!(balance(&h, "video-desk"), 12);
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn prompt_shows_balances_not_earnings() {
    // v3.1 Task 3 (Mustafa 2026-11-08) supersedes "balances, not
    // earnings": a persona now reads what moved its OWN coins since its
    // last turn. Everyone's balance stays a bare number, and no internal
    // field name (`cited_by`, `minted`) reaches a prompt.
    let h = Harness::new("wealth_core_cite_prompts");
    let ev = citation_room(&h).await;
    let prompts = turn_prompts(&ev);
    assert!(prompts.len() >= 6);
    for (p, day, beat, user) in &prompts {
        assert!(
            user.contains("Coins (everyone sees everyone's): you have "),
            "{p} {user}"
        );
        assert!(user.contains("Innovator "), "everyone's balance: {user}");
        assert!(
            !user.contains("cited_by"),
            "{p} day {day} beat {beat}: internals leaked: {user}"
        );
        // Only the persona's own trail names a citation.
        if p != "innovator" {
            assert!(
                !user.contains("citation"),
                "{p}: someone else's earnings: {user}"
            );
        }
    }
    // After the first citation the author's number has moved, and its own
    // trail says why.
    let late = prompts
        .iter()
        .find(|(p, _, b, _)| p == "innovator" && *b == 2)
        .unwrap();
    assert!(late.3.contains("you have 14."), "{}", late.3);
    assert!(
        late.3.contains("Your coins since your last turn: +1 citation of note_0001 by Moderator, +1 citation of note_0001 by Video Desk. 12 → 14."),
        "{}",
        late.3
    );
    for (_, _, _, user) in &prompts {
        assert!(!user.contains("minted"), "{user}");
    }
    finish(&h);
}

/// `ev` cut after the event that makes `stop` true (inclusive).
fn cut(ev: &[Event], stop: impl Fn(&Event) -> bool) -> Vec<Event> {
    let at = ev.iter().position(stop).expect("cut point exists");
    ev[..=at].to_vec()
}

#[tokio::test]
async fn live_room_upgrades_once() {
    // Two days with no [society] at all: nothing of v3.
    let h = Harness::new("wealth_core_upgrade");
    let old = cfg(1, false);
    let mut engine = start(&h, &old, "wealth_core_seed");
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let before = events(&h);
    assert!(mints(&before).is_empty());
    assert!(
        before
            .iter()
            .all(|e| !e.body.name().starts_with("wealth.") && !e.body.name().starts_with("loan."))
    );
    assert!(before.iter().all(|e| {
        e.body.name() != "persona.tools_granted"
            || payload(e)["tools"] != json!(["pay", "lend", "pact", "accept_pact", "propose_act"])
    }));
    // Resume with it on and run the first v3 day.
    let on = cfg(1, true);
    let mut engine = resume(&h, &on, "wealth_core_seed");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let after = events(&h);
    let economy = |ev: &[Event]| {
        ev.iter()
            .filter(|e| e.body.name() == "rule.applied" && payload(e)["rule"] == "economy")
            .count()
    };
    let seeds = |ev: &[Event]| {
        mints(ev)
            .iter()
            .filter(|(w, ..)| *w == MintWhy::Seed)
            .count()
    };
    assert_eq!(economy(&after), 1);
    assert_eq!(seeds(&after), 3);
    let first_seed = after
        .iter()
        .position(|e| matches!(&e.body, EventKind::WealthMinted(_)))
        .unwrap();
    assert!(
        after[..first_seed]
            .iter()
            .filter(|e| e.day == Some(3))
            .any(|e| e.body.name() == "day.started"),
        "the seed comes on day 3, the first v3 day"
    );
    // History before is untouched.
    assert_eq!(&after[..before.len()], &before[..]);
    // A clean resume after the day: still one each.
    let engine = resume(&h, &on, "wealth_core_seed");
    drop(engine);
    let again = events(&h);
    assert_eq!(economy(&again), 1);
    assert_eq!(seeds(&again), 3);
    finish(&h);
    h.assert_artifact(&room());

    // A crash right after day 3's `day.started`, before any mint.
    let prefix = cut(&after, |e| {
        e.body.name() == "day.started" && e.day == Some(3)
    });
    let h2 = Harness::crashed("wealth_core_upgrade_crash_a", &prefix);
    let mut engine = resume(&h2, &on, "wealth_core_seed");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev2 = events(&h2);
    assert_eq!(economy(&ev2), 1);
    assert_eq!(seeds(&ev2), 3, "{:?}", mints(&ev2));
    assert_eq!(count(&ev2, "day.started"), 3, "the day was continued");
    drop(resume(&h2, &on, "wealth_core_seed"));
    assert_eq!(seeds(&events(&h2)), 3);
    finish(&h2);

    // A crash after the seeds and one income, before the rest.
    let prefix = cut(
        &after,
        |e| matches!(&e.body, EventKind::WealthMinted(m) if m.why == MintWhy::Income),
    );
    let h3 = Harness::crashed("wealth_core_upgrade_crash_b", &prefix);
    let mut engine = resume(&h3, &on, "wealth_core_seed");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev3 = events(&h3);
    assert_eq!(seeds(&ev3), 3);
    let incomes = mints(&ev3)
        .iter()
        .filter(|(w, _, _, d)| *w == MintWhy::Income && *d == Some(3))
        .count();
    assert_eq!(incomes, 3, "one income each on day 3");
    finish(&h3);
}

#[tokio::test]
async fn income_tax_standing() {
    use room_core::event::Actor;
    use room_core::id::VoteId;
    use room_core::json::Finite;
    use room_core::kinds::{Act, ActPassed, ActProposed, TaxBase, TaxTo};
    let h = Harness::new("wealth_core_tax");
    let cfg = cfg(1, true);
    let mut engine = start(&h, &cfg, "wealth_core_seed");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    // A passed tax act, as Task 4's vote will record it.
    let vote = VoteId::new("vote_9000");
    for body in [
        EventKind::ActProposed(ActProposed {
            vote_id: vote.clone(),
            act: Act::Tax {
                rate: Finite::new(0.5).unwrap(),
                from: TaxBase::Income,
                to: TaxTo::Treasury,
            },
            why: "a shared pot".into(),
        }),
        EventKind::ActPassed(ActPassed { vote_id: vote }),
    ] {
        engine
            .append(engine.event_now(Actor::system("test"), body))
            .unwrap();
    }
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    let taxed: Vec<Value> = ev
        .iter()
        .filter(|e| e.body.name() == "wealth.taxed")
        .map(payload)
        .collect();
    assert_eq!(taxed.len(), 1, "once, on day 2");
    assert_eq!(taxed[0]["from"], "income");
    assert_eq!(taxed[0]["treasury"], 3);
    assert_eq!(taxed[0]["taken"]["innovator"], 1);
    assert!(taxed[0].get("vote_id").is_none());
    for p in SEATS {
        assert_eq!(balance(&h, p), 13, "{p}");
    }
    assert_eq!(h.store.balance(&room(), &Account::Treasury).unwrap(), 3);
    finish(&h);
    h.assert_artifact(&room());
}

#[tokio::test]
async fn economy_patch_merges_and_is_checked() {
    use room_engine::rules::validate_room_patch;
    let h = Harness::new("wealth_core_rules");
    let on = start(&h, &cfg(1, true), "wealth_core_seed");
    let check = |patch: Value| validate_room_patch(&on.store.lock(), &room(), "economy", &patch);
    // A partial value is laid over the current one.
    let merged = check(json!({"value": {"income": 3}})).unwrap();
    assert_eq!(merged["income"], 3);
    assert_eq!(merged["start"], 10);
    assert_eq!(merged["child_start"], 10);
    assert!(
        check(json!({"value": {"nope": 1}}))
            .unwrap_err()
            .contains("no field")
    );
    assert!(check(json!({"value": {"income": 1001}})).is_err());
    assert!(check(json!({"value": {"cite_cap": 11}})).is_err());
    assert!(check(json!({"value": {"income": -1}})).is_err());
    assert!(
        check(json!({"value": {"birth": 5}}))
            .unwrap_err()
            .contains("child_start")
    );
    assert!(check(json!({"value": 3})).is_err());
    assert!(check(json!({"income": 3})).is_err());
    drop(on);
    // A room without a society has no such rule to patch.
    let h2 = Harness::new("wealth_core_rules_off");
    let off = start(&h2, &cfg(1, false), "wealth_core_seed");
    let err = validate_room_patch(
        &off.store.lock(),
        &room(),
        "economy",
        &json!({"value": {"income": 3}}),
    )
    .unwrap_err();
    assert!(err.contains("not a rule the room can change"), "{err}");
    assert!(!err.contains("economy,"), "not listed: {err}");
}

#[tokio::test]
async fn society_off_changes_nothing() {
    let h = Harness::new("wealth_core_off");
    let cfg = cfg(1, false);
    let mut engine = start(&h, &cfg, "wealth_core_seed");
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h);
    assert!(ev.iter().all(|e| {
        let n = e.body.name();
        !n.starts_with("wealth.") && !n.starts_with("loan.") && !n.starts_with("pact.")
    }));
    assert!(
        ev.iter()
            .all(|e| !payload(e).to_string().contains("accept_pact"))
    );
    for (_, _, _, user) in turn_prompts(&ev) {
        assert!(!user.contains("Coins"), "{user}");
    }
    assert!(h.store.ledger_rows(&room(), None).unwrap().is_empty());
}
