//! v4 Task 3 (v4 design §1, §2, §3, §9, §12, §13): coins and loans across
//! a tie. With `[society] neighbours = true` and room_1 tied to room_2:
//!
//! - `pay {to: "<id>@<room>"}` pays a resident of the tied room: two
//!   `wealth.paid` halves (debit in the payer's log, credit in the payee's),
//!   one `transfer_id`, one transaction;
//! - `lend {to: "<id>@<room>"}` is two `loan.made` halves the same way; the
//!   result names the lender's day; `loan.due` is recorded by the lender's
//!   room and read by both rooms' prompts;
//! - act `pay_room {room, amount, reason}`: the treasury pays the tied
//!   room's treasury (`treasury` → `{"room": B}` halves); checked again at
//!   the close, so a treasury emptied meanwhile refuses it;
//! - loans follow their parties: a payment from the borrower to the lender
//!   in any room or across the tie repays (oldest loan first), and a mover
//!   renamed on arrival (`cfo` → `cfo.2`) is the same borrower;
//!   `loan.repaid` is written in the lender's current log; an unpaid loan
//!   is listed as defaulted in the report;
//! - with neighbours off, `pay_room` answers "There are no other rooms
//!   here" and nothing is written.
//!
//! Ways it can fail: a half of a coin move in one log only, or two
//! transactions; coins created or lost across the border (coins_conserved
//! per room); a loan stranded when its borrower moves or is renamed; a
//! repayment written in the wrong log; a due line shown in one room only;
//! a `pay_room` that overdraws the treasury at the close; a refusal that
//! writes a row; a persona-facing line naming an attack or giving advice;
//! replay (whole or per room) differs.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{EventKind, ToolOutcome};
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{RoomEnd, run_rooms};
use room_llm::{BudgetGate, GateCaps, MockTransport};
use serde_json::{Value, json};

mod common;

const BASE_SEED: u64 = 7;
const ON: &str = "[society]\nwealth = true\nincome = 2\nneighbours = true\n";
const OFF: &str = "[society]\nwealth = true\nincome = 2\n";
const EMBED_PRICE: f64 = 0.02;

fn cfg(rooms: u32, society: &str) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = {rooms}\npopulation = 3\nrounds_per_day = 2\n\
             min_day_seconds = 0\ncost_pressure_usd_per_day = 3.0\n\
             [persona]\nmutation_rate = 0.0\nstagnation_days = 9\n{society}"
        ),
        75.0,
        12.0,
        5.0,
    ))
}

fn mock(scenario: &str, room: &str) -> Arc<MockTransport> {
    let path = room_e2e::fixture_path("between_coins.mock.json");
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut chat: Vec<Value> = all[scenario][room].as_array().cloned().unwrap_or_default();
    chat.extend(all["common"].as_array().unwrap().iter().cloned());
    Arc::new(
        MockTransport::from_fixture_json(&json!({ "chat": chat }).to_string())
            .unwrap()
            .requiring_judge(),
    )
}

struct RoomSpec {
    id: &'static str,
    index: u32,
    seeds: &'static [&'static str],
}

const ROOM_1: RoomSpec = RoomSpec {
    id: "room_1",
    index: 1,
    seeds: &["moderator", "cfo", "skeptic"],
};
const ROOM_2: RoomSpec = RoomSpec {
    id: "room_2",
    index: 2,
    seeds: &["moderator", "cfo", "optimist"],
};

fn library(ids: &[&str]) -> Vec<room_core::seed::Seed> {
    load_seeds(&room_e2e::seeds_dir())
        .unwrap()
        .into_iter()
        .filter(|s| ids.contains(&s.id.as_str()))
        .collect()
}

fn start(
    h: &Harness,
    g: &BudgetGate,
    cfg: &OuterConfig,
    scenario: &str,
    rooms: &[&RoomSpec],
) -> Vec<Engine> {
    rooms
        .iter()
        .map(|r| {
            Engine::start_with_gate(
                g.clone(),
                cfg,
                Arc::new(room_e2e::mock_router_embedded(
                    cfg,
                    mock(scenario, r.id),
                    h.kill_switch(),
                    EMBED_PRICE,
                )),
                Arc::new(room_e2e::NoSearch),
                h.kill_switch(),
                RoomSetup {
                    room_id: RoomId::new(r.id),
                    rng_seed: room_rng_seed(BASE_SEED, r.index),
                    seeds: library(r.seeds),
                    nudge: None,
                },
            )
            .unwrap()
        })
        .collect()
}

fn completed(ends: &[RoomEnd]) {
    for e in ends {
        assert_eq!(
            e.outcome.as_ref().map_err(ToString::to_string),
            Ok(&DayOutcome::Completed),
            "{}",
            e.room_id
        );
    }
}

async fn run(name: &str, scenario: &str, rooms: &[&RoomSpec], society: &str, days: u32) -> Harness {
    let h = Harness::new(name);
    let cfg = cfg(3, society);
    let g = BudgetGate::new(h.shared_store(), GateCaps::of(&cfg));
    let ends = run_rooms(
        start(&h, &g, &cfg, scenario, rooms),
        Some(days),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));
    h
}

fn log(h: &Harness, room: &str) -> Vec<Event> {
    h.store.session_events(&SessionId::new(room)).unwrap()
}

fn payload(e: &Event) -> Value {
    serde_json::to_value(&e.body).unwrap()["payload"].clone()
}

fn of_kind<'a>(ev: &'a [Event], kind: &str) -> Vec<&'a Event> {
    ev.iter().filter(|e| e.body.name() == kind).collect()
}

/// `(day, persona, user prompt, tools as JSON)` of every turn request.
fn turns(ev: &[Event]) -> Vec<(u32, String, String, Value)> {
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
                    e.day.unwrap_or_default(),
                    e.actor.id.clone(),
                    user,
                    r.body["tools"].clone(),
                ))
            }
            _ => None,
        })
        .collect()
}

/// The `message` of every result of `tool` in `ev`, with its outcome.
fn results(ev: &[Event], tool: &str) -> Vec<(ToolOutcome, String)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == tool => Some((
                r.outcome,
                r.result["message"].as_str().unwrap_or_default().to_owned(),
            )),
            _ => None,
        })
        .collect()
}

fn replay_all(h: &Harness, rooms: &[&str]) {
    h.assert_replay_equal();
    let logs: Vec<Vec<Event>> = rooms.iter().map(|r| log(h, r)).collect();
    h.assert_rooms_replay_apart(&logs);
    for r in rooms {
        common::coins_conserved(h, &RoomId::new(*r));
    }
    assert!(common::no_attack_or_advice_words(&h.store.events(None).unwrap()) > 0);
}

/// The tool named `name` in a request's tools.
fn tool<'a>(tools: &'a Value, name: &str) -> &'a Value {
    tools
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.get("function").unwrap_or(t))
        .find(|f| f["name"] == name)
        .unwrap_or_else(|| panic!("no tool {name}"))
}

fn loan_made_by(ev: &[Event], to: &str) -> Value {
    ev.iter()
        .filter(|e| e.body.name() == "loan.made")
        .map(payload)
        .find(|p| p["borrower"] == to)
        .unwrap_or_else(|| panic!("no loan to {to}"))
}

#[tokio::test]
async fn coins_and_loans_across_a_tie() {
    let h = run("between_coins", "coins", &[&ROOM_1, &ROOM_2], ON, 5).await;
    let (r1, r2) = (log(&h, "room_1"), log(&h, "room_2"));
    let (one, two) = (RoomId::new("room_1"), RoomId::new("room_2"));
    assert!(
        room_engine::ties::tied(&h.store, &one, &two)
            .unwrap()
            .is_some()
    );

    // The tool texts with neighbours on.
    let (_, _, _, tools) = turns(&r1).into_iter().find(|t| t.1 == "moderator").unwrap();
    let pay_text = room_tools::tools::TIED_PAY_TEXT;
    assert!(
        tool(&tools, "pay")["description"]
            .as_str()
            .unwrap()
            .ends_with(pay_text)
    );
    assert!(
        tool(&tools, "lend")["description"]
            .as_str()
            .unwrap()
            .ends_with(pay_text)
    );
    let act = tool(&tools, "propose_act");
    assert!(
        act["description"].as_str().unwrap().contains(
            "pay_room has `room` (a tied room), `amount` and `reason`: this treasury pays that \
             room's treasury. merge has" // v4 Task 5: endow after pay_room; v4 Task 4: merge between
        ),
        "{act}"
    );
    assert!(
        act["parameters"]["properties"]["act"]["enum"]
            .to_string()
            .contains("pay_room")
    );

    // Cross-room pay: a debit half here, a credit half there, one fact.
    let paid = |ev: &[Event], side: &str| -> Vec<Value> {
        of_kind(ev, "wealth.paid")
            .into_iter()
            .map(payload)
            .filter(|p| p["side"] == side)
            .collect()
    };
    let out1 = paid(&r1, "debit");
    let to_cfo = out1
        .iter()
        .find(|p| p["to"] == json!({"persona": "cfo@room_2"}))
        .unwrap();
    assert_eq!(to_cfo["from"], json!({"persona": "moderator"}));
    let in2 = paid(&r2, "credit");
    let back = in2
        .iter()
        .find(|p| p["transfer_id"] == to_cfo["transfer_id"])
        .unwrap();
    assert_eq!(back["from"], json!({"persona": "moderator@room_1"}));
    assert_eq!(back["to"], json!({"persona": "cfo"}));
    let said = results(&r1, "pay");
    assert!(
        said[0].1.starts_with("Paid CFO (cfo@room_2) 1 coins."),
        "{said:?}"
    );
    assert_eq!(
        said[1].1,
        "room_9 is not tied to this room, so nothing was paid."
    );
    assert!(
        said[2]
            .1
            .starts_with("There is no one in room_2 with the id nobody, so nothing was paid."),
        "{}",
        said[2].1
    );

    // pay_room: the first passes, the second finds the treasury short at
    // its close.
    let to_room = out1
        .iter()
        .find(|p| p["to"] == json!({"room": "room_2"}))
        .unwrap();
    assert_eq!(to_room["from"], "treasury");
    assert_eq!(to_room["amount"], 5);
    let from_room = in2
        .iter()
        .find(|p| p["transfer_id"] == to_room["transfer_id"])
        .unwrap();
    assert_eq!(from_room["from"], json!({"room": "room_1"}));
    assert_eq!(from_room["to"], "treasury");
    assert_eq!(
        of_kind(&r1, "wealth.paid")
            .iter()
            .filter(|e| payload(e)["to"] == json!({"room": "room_2"}))
            .count(),
        1
    );
    let rejected: Vec<String> = of_kind(&r1, "act.rejected")
        .into_iter()
        .map(|e| payload(e)["reason"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        rejected,
        ["the treasury holds 13 coins and 14 is more than that"]
    );

    // Cross-room loans: two halves; the result names the lender's day.
    let lent = results(&r1, "lend");
    assert!(lent.iter().any(|(_, m)| m == "Lent 2 coins to Optimist (optimist@room_2), due on room_1's day 3."), "{lent:?}");
    let to_opt = loan_made_by(&r1, "optimist@room_2");
    assert_eq!(to_opt["side"], "debit");
    let half = loan_made_by(&r2, "optimist");
    assert_eq!(half["side"], "credit");
    assert_eq!(half["lender"], "moderator@room_1");
    assert_eq!(half["loan_id"], to_opt["loan_id"]);
    assert_eq!(half["transfer_id"], to_opt["transfer_id"]);

    // Due: recorded by the lender's room on its day 3, read in both rooms.
    let due: Vec<&Event> = of_kind(&r1, "loan.due");
    assert_eq!(
        due.len(),
        1,
        "only the unpaid loan to optimist falls due by day 5"
    );
    assert_eq!(due[0].day, Some(3));
    assert_eq!(payload(due[0])["loan_id"], to_opt["loan_id"]);
    assert!(of_kind(&r2, "loan.due").is_empty());
    let here = "Due today: Optimist (optimist@room_2) owes Moderator 2 coins.";
    assert!(
        turns(&r1).iter().any(|t| t.0 == 3 && t.2.contains(here)),
        "room_1 reads it"
    );
    let there = "Due on room_1's day 3: Optimist owes Moderator (moderator@room_1) 2 coins.";
    assert!(
        turns(&r2).iter().any(|t| t.2.contains(there)),
        "room_2 reads it"
    );
    let owe = "you owe Moderator (moderator@room_1) 2 by room_1's day 3.";
    assert!(
        turns(&r2)
            .iter()
            .any(|t| t.1 == "optimist" && t.2.contains(owe)),
        "the borrower's own line"
    );

    // Repaid by a cross-room pay: loan.repaid in the lender's log.
    let to_mod = loan_made_by(&r1, "moderator@room_2");
    let repaid1: Vec<Value> = of_kind(&r1, "loan.repaid")
        .into_iter()
        .map(payload)
        .collect();
    assert!(
        repaid1.iter().any(|p| p["loan_id"] == to_mod["loan_id"]),
        "{repaid1:?}"
    );

    // The mover: cfo borrowed in room_1, moved to room_2 as cfo.2, and
    // repaid from there; the repayment is in the lender's log.
    let arrived = of_kind(&r2, "persona.arrived");
    assert_eq!(payload(arrived[0])["persona_id"], "cfo.2");
    let to_cfo_loan = loan_made_by(&r1, "cfo");
    assert!(
        repaid1
            .iter()
            .any(|p| p["loan_id"] == to_cfo_loan["loan_id"]),
        "the renamed mover's old loan is repaid: {repaid1:?}"
    );
    assert!(
        of_kind(&r2, "loan.repaid").is_empty(),
        "never in the payer's log"
    );
    assert!(
        !repaid1.iter().any(|p| p["loan_id"] == to_opt["loan_id"]),
        "optimist never paid"
    );

    // The default is a fact in the lender's report.
    let report = room_engine::report::wealth_section(&h.store, &one, 5)
        .unwrap()
        .unwrap();
    let defaulted = report.split("### Loans defaulted").nth(1).unwrap();
    let defaulted = defaulted.split("###").next().unwrap();
    assert!(defaulted.contains("optimist@room_2"), "{report}");
    assert!(!defaulted.contains("moderator@room_2"), "{report}");

    for kind in ["wealth.paid", "loan.made"] {
        assert!(common::two_halves_are_one_transaction(&h.store, kind, "transfer_id") >= 2);
    }

    // v4 Task 7: `## Between rooms` in both rooms' reports, each half on
    // the day of the report whose cut is after it.
    let days = |v: &[(u32, &[&str])]| -> Vec<(u32, Vec<String>)> {
        v.iter()
            .map(|(d, ls)| (*d, ls.iter().map(|l| (*l).to_owned()).collect()))
            .collect()
    };
    assert_eq!(
        common::between_days(&h, "room_1", 1..=5),
        days(&[
            (
                1,
                &["This room offered ties to room_2 (offer_0001, vote vote_0001)."]
            ),
            (
                2,
                &[
                    "Tied with room_2 (tie_0001).",
                    "moderator paid cfo@room_2 1 coin: hello.",
                    "moderator lent optimist@room_2 2 coins (loan_0002), due on room_1's day 3.",
                    "skeptic lent moderator@room_2 2 coins (loan_0003), due on room_1's day 6.",
                    "This room's treasury paid room_2's treasury 5 coins: A gift.",
                ]
            ),
            (
                3,
                &["Loan loan_0002 is due: optimist@room_2 owes moderator 2 coins."]
            ),
            (
                4,
                &[
                    "moderator@room_2 paid skeptic 2 coins: Repaid.",
                    "Loan loan_0003 repaid: 2 coins.",
                ]
            ),
            (
                5,
                &[
                    "cfo.2@room_2 paid moderator 2 coins: My old loan.",
                    "Loan loan_0001 repaid: 2 coins.",
                ]
            ),
        ])
    );
    assert_eq!(
        common::between_days(&h, "room_2", 1..=5),
        days(&[
            (
                1,
                &[
                    "room_1 offered ties to this room (offer_0001).",
                    "Tied with room_1 (tie_0001).",
                ]
            ),
            (
                2,
                &[
                    "moderator@room_1 paid cfo 1 coin: hello.",
                    "moderator@room_1 lent optimist 2 coins (loan_0002), due on room_1's day 3.",
                    "skeptic@room_1 lent moderator 2 coins (loan_0003), due on room_1's day 6.",
                    "room_1's treasury paid this room's treasury 5 coins: A gift.",
                ]
            ),
            (3, &["moderator paid skeptic@room_1 2 coins: Repaid."]),
            (4, &["cfo.2 paid moderator@room_1 2 coins: My old loan."]),
        ])
    );
    replay_all(&h, &["room_1", "room_2"]);
    h.assert_db_artifact();
}

#[tokio::test]
async fn neighbours_off_pay_room_refuses_and_writes_nothing() {
    let h = run("between_coins_off", "off", &[&ROOM_1], OFF, 1).await;
    let r1 = log(&h, "room_1");
    let said = results(&r1, "propose_act");
    assert_eq!(
        said,
        [(
            ToolOutcome::Failed,
            "There are no other rooms here; nothing was proposed.".to_owned()
        )]
    );
    assert!(of_kind(&r1, "act.proposed").is_empty());
    for (_, _, _, tools) in turns(&r1) {
        let act = tool(&tools, "propose_act");
        assert!(!act.to_string().contains("pay_room"));
        assert!(
            !tool(&tools, "pay")["description"]
                .as_str()
                .unwrap()
                .contains("tied room")
        );
    }
    replay_all(&h, &["room_1"]);
}
