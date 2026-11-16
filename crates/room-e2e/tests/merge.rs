//! v4 Task 4 (v4 design §4, §9, §12, §13; plan V1, V2, V3, Review Focus
//! 1–4): two rooms become one. With `[society] neighbours = true`:
//!
//! - `merge {room}` needs a tie (V1), no agreed merge pending on either
//!   side, and at most 32 living together; checked at proposal and again
//!   at the close. Passed once it is `merge.offered`; passed by the other
//!   room while the offer is live it is `merge.agreed` in both logs, one
//!   transaction. V2: the host has more living; on a tie, the older room.
//! - The absorbed room, at its next day start (after its envoys and its
//!   admitted departures): waits while its envoy is away; no envoy arrives
//!   there; every resident departs `reason: merged` with its coins; the
//!   treasury goes to the host's (two halves, one transaction); its ties
//!   close (`merged`), open foundings and a pending invite lapse;
//!   `room.merged`, a closing report, `room.ended {merged}`.
//! - The host, at its next day start: the arrival batch (colliding seed
//!   ids renamed once), then `merge.received`.
//! - Both rooms read the agreement in their prompts until it is carried
//!   out.
//!
//! The mock is `merge.mock.json`: one section per scenario, one list per
//! room, plus `common`.
//!
//! Ways it can fail: an agreement in one log only, or in two transactions;
//! the wrong host (count or tie-break); a merge without a tie, over 32, or
//! while another is pending; an envoy arriving in or away from the absorbed
//! room when it merges; a resident left behind or departed twice; the
//! treasury lost, doubled or paid twice after a stop; a colliding id not
//! renamed, or a loan stranded by the rename; a tie of the host closed, or
//! one of the absorbed left open; a merged room that runs again, holds its
//! slot, or does not replay alone; a refill after merged departures; a
//! stop at any point of the execution that loses or repeats a step; a
//! persona-facing line that names an attack or advises; coins not
//! conserved per room.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{EventKind, ToolOutcome};
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, EngineError, Resumer, RoomSetup};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{Plan, RoomEnd, plan_rooms_for, run_rooms};
use room_llm::{BudgetGate, GateCaps, MockTransport};
use serde_json::{Value, json};

mod common;

const BASE_SEED: u64 = 7;
const ON: &str = "[society]\nwealth = true\nincome = 2\nneighbours = true\n";
const EMBED_PRICE: f64 = 0.02;

fn cfg(rooms: u32, population: u32, rounds: u32) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = {rooms}\npopulation = {population}\nrounds_per_day = {rounds}\n\
             min_day_seconds = 0\ncost_pressure_usd_per_day = 3.0\n\
             [persona]\nmutation_rate = 0.0\nstagnation_days = 9\n{ON}"
        ),
        75.0,
        12.0,
        5.0,
    ))
}

fn mock(scenario: &str, room: &str) -> Arc<MockTransport> {
    let path = room_e2e::fixture_path("merge.mock.json");
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut chat: Vec<Value> = all[scenario][room].as_array().cloned().unwrap_or_default();
    chat.extend(all["common"].as_array().unwrap().iter().cloned());
    Arc::new(
        MockTransport::from_fixture_json(&json!({ "chat": chat }).to_string())
            .unwrap()
            .requiring_judge(),
    )
}

#[derive(Clone)]
struct RoomSpec {
    id: &'static str,
    index: u32,
    seeds: Vec<&'static str>,
    cfg: OuterConfig,
}

fn spec(id: &'static str, index: u32, seeds: &[&'static str], cfg: OuterConfig) -> RoomSpec {
    RoomSpec {
        id,
        index,
        seeds: seeds.to_vec(),
        cfg,
    }
}

/// room_1 (moderator, cfo, skeptic), room_2 (moderator, cfo, optimist) and
/// room_3 (moderator, ethicist, futurist): three of three.
fn three_rooms() -> Vec<RoomSpec> {
    let c = cfg(4, 3, 3);
    vec![
        spec("room_1", 1, &["moderator", "cfo", "skeptic"], c.clone()),
        spec("room_2", 2, &["moderator", "cfo", "optimist"], c.clone()),
        spec("room_3", 3, &["moderator", "ethicist", "futurist"], c),
    ]
}

fn library(ids: &[&str]) -> Vec<room_core::seed::Seed> {
    load_seeds(&room_e2e::seeds_dir())
        .unwrap()
        .into_iter()
        .filter(|s| ids.contains(&s.id.as_str()))
        .collect()
}

fn gate(h: &Harness, cfg: &OuterConfig) -> BudgetGate {
    BudgetGate::new(h.shared_store(), GateCaps::of(cfg))
}

fn router(h: &Harness, cfg: &OuterConfig, scenario: &str, room: &str) -> room_llm::Router {
    room_e2e::mock_router_embedded(cfg, mock(scenario, room), h.kill_switch(), EMBED_PRICE)
}

fn start(h: &Harness, g: &BudgetGate, scenario: &str, rooms: &[RoomSpec]) -> Vec<Engine> {
    rooms
        .iter()
        .map(|r| {
            Engine::start_with_gate(
                g.clone(),
                &r.cfg,
                Arc::new(router(h, &r.cfg, scenario, r.id)),
                Arc::new(room_e2e::NoSearch),
                h.kill_switch(),
                RoomSetup {
                    room_id: RoomId::new(r.id),
                    rng_seed: room_rng_seed(BASE_SEED, r.index),
                    seeds: library(&r.seeds),
                    nudge: None,
                },
            )
            .unwrap()
        })
        .collect()
}

fn resume_one(h: &Harness, g: &BudgetGate, scenario: &str, r: &RoomSpec) -> Engine {
    Engine::resume_with_gate(
        g.clone(),
        &r.cfg,
        Arc::new(router(h, &r.cfg, scenario, r.id)),
        Arc::new(room_e2e::NoSearch),
        h.kill_switch(),
        RoomId::new(r.id),
        Resumer::Restart,
    )
    .unwrap()
}

/// Every room of `rooms` the store has not ended, resumed for `days`.
async fn resume(h: &Harness, scenario: &str, rooms: &[RoomSpec], days: u32) -> Vec<RoomEnd> {
    let g = gate(h, &rooms[0].cfg);
    let engines: Vec<Engine> = rooms
        .iter()
        .filter(|r| !h.store.room_ended(&RoomId::new(r.id)).unwrap())
        .map(|r| resume_one(h, &g, scenario, r))
        .collect();
    run_rooms(engines, Some(days), common::hour(h), None).await
}

fn outcome(ends: &[RoomEnd], room: &str) -> DayOutcome {
    let e = ends
        .iter()
        .find(|e| e.room_id.as_str() == room)
        .unwrap_or_else(|| panic!("no ending for {room}"));
    *e.outcome
        .as_ref()
        .unwrap_or_else(|err| panic!("{room} failed: {err}"))
}

async fn run(name: &str, scenario: &str, rooms: &[RoomSpec], days: u32) -> (Harness, Vec<RoomEnd>) {
    let h = Harness::new(name);
    let g = gate(&h, &rooms[0].cfg);
    let ends = run_rooms(
        start(&h, &g, scenario, rooms),
        Some(days),
        common::hour(&h),
        None,
    )
    .await;
    for e in &ends {
        assert!(
            e.outcome.is_ok(),
            "{}: {:?}",
            e.room_id,
            e.outcome.as_ref().err()
        );
    }
    drop(g);
    (h, ends)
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

fn one<'a>(ev: &'a [Event], kind: &str) -> &'a Event {
    let all = of_kind(ev, kind);
    assert_eq!(all.len(), 1, "{kind}: {}", all.len());
    all[0]
}

fn living(h: &Harness, room: &str) -> Vec<String> {
    h.store
        .living_personas(&RoomId::new(room))
        .unwrap()
        .into_iter()
        .map(|p| p.persona_id.to_string())
        .collect()
}

/// `(day, persona, user prompt, tools)` of every turn request.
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

fn refusals(ev: &[Event]) -> Vec<String> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r)
                if r.tool == "propose_act" && r.outcome == ToolOutcome::Failed =>
            {
                Some(r.result["message"].as_str()?.to_owned())
            }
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

fn treasury(h: &Harness, room: &str) -> i64 {
    h.store
        .balance(&RoomId::new(room), &room_core::kinds::Account::Treasury)
        .unwrap()
}

/// The main scenario: three rooms of three, tied in pairs; room_1 and
/// room_2 agree to merge on day 2 (three living each: room_1, the older,
/// hosts); room_2 executes at its day 3 start, room_1 receives at its
/// day 4 start.
async fn main_run(name: &str) -> (Harness, Vec<RoomEnd>) {
    run(name, "main", &three_rooms(), 4).await
}

#[tokio::test]
async fn merge_agreed_and_executed() {
    let (h, ends) = main_run("merge").await;
    assert_eq!(outcome(&ends, "room_2"), DayOutcome::Merged);
    assert_eq!(outcome(&ends, "room_1"), DayOutcome::Completed);
    assert_eq!(outcome(&ends, "room_3"), DayOutcome::Completed);
    let (r1, r2, r3) = (log(&h, "room_1"), log(&h, "room_2"), log(&h, "room_3"));

    // Agreement: room_1 offered on its day 2, room_2's pass agreed.
    let offered = one(&r1, "merge.offered");
    assert_eq!(payload(offered)["room"], "room_2");
    assert_eq!(offered.day, Some(2));
    assert!(
        of_kind(&r2, "merge.offered").is_empty(),
        "the counter agrees"
    );
    let (a1, a2) = (one(&r1, "merge.agreed"), one(&r2, "merge.agreed"));
    assert_eq!(payload(a1), payload(a2), "one fact in both logs");
    let agreed = payload(a2);
    // V2: three living each, so the room that started first hosts.
    assert_eq!(agreed["host"], "room_1");
    assert_eq!(agreed["absorbed"], "room_2");
    assert_eq!(agreed["offers"], json!([payload(offered)["offer_id"]]));
    assert_eq!(a2.day, Some(2));
    assert_eq!(
        common::two_halves_are_one_transaction(&h.store, "merge.agreed", "merge_id"),
        1
    );
    let merge_id = agreed["merge_id"].as_str().unwrap().to_owned();

    // Prompt lines in both rooms between agreement and execution.
    let host_line = format!(
        "This room and room_2 agreed to merge ({merge_id}). room_2 ends at its next day start \
         and its residents move here."
    );
    let absorbed_line = format!(
        "This room and room_1 agreed to merge ({merge_id}). This room ends at its next day \
         start and its residents move to room_1."
    );
    let seen = |ev: &[Event], line: &str| -> Vec<u32> {
        turns(ev)
            .iter()
            .filter(|t| t.2.contains(line))
            .map(|t| t.0)
            .collect()
    };
    let host_days = seen(&r1, &host_line);
    assert!(host_days.contains(&3), "{host_days:?}");
    assert!(
        !host_days.contains(&4),
        "gone once carried out: {host_days:?}"
    );
    assert!(
        seen(&r2, &absorbed_line).contains(&2),
        "the rest of room_2's day 2"
    );
    let (_, _, _, tools) = &turns(&r1)[0];
    let act = tools
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.get("function").unwrap_or(t))
        .find(|f| f["name"] == "propose_act")
        .unwrap();
    let desc = act["description"].as_str().unwrap();
    assert!(
        desc.contains(
            "room's treasury. merge has `room` (a tied room): if that room also passes merge \
             naming this room within 3 of this room's days, the room with fewer living \
             residents (on a tie, the newer room) ends at its next day start; its residents \
             move into the other room with their philosophy, memories and coins, its treasury \
             is added to the other's, and the other room's rules stay. endow has"
        ),
        "{desc}"
    );
    assert!(
        act["parameters"]["properties"]["act"]["enum"]
            .to_string()
            .contains("\"merge\"")
    );

    // Execution at room_2's day 3 start.
    let departed: Vec<Value> = of_kind(&r2, "persona.departed")
        .into_iter()
        .map(payload)
        .filter(|d| d["reason"] == "merged")
        .collect();
    assert_eq!(departed.len(), 3, "{departed:?}");
    assert!(
        departed
            .iter()
            .all(|d| d["to"] == "room_1" && d["day"] == 3)
    );
    let merged = one(&r2, "room.merged");
    let m = payload(merged);
    assert_eq!(m["merge_id"], merge_id.as_str());
    assert_eq!(m["into"], "room_1");
    assert_eq!(m["residents"], json!(["moderator", "optimist", "cfo"]));
    let ended = one(&r2, "room.ended");
    assert_eq!(payload(ended)["reason"], "merged");
    assert!(ended.seq > merged.seq);
    assert!(living(&h, "room_2").is_empty());

    // Treasury combined: all of it, two halves, one transaction.
    let paid = m["treasury"].as_u64().unwrap();
    assert!(paid > 0, "the income tax filled room_2's treasury");
    assert_eq!(treasury(&h, "room_2"), 0);
    let debit = of_kind(&r2, "wealth.paid")
        .into_iter()
        .map(payload)
        .find(|p| p["to"] == json!({"room": "room_1"}))
        .unwrap();
    assert_eq!(debit["amount"].as_u64(), Some(paid));
    assert_eq!(debit["from"], "treasury");
    let credit = of_kind(&r1, "wealth.paid")
        .into_iter()
        .map(payload)
        .find(|p| p["transfer_id"] == debit["transfer_id"])
        .unwrap();
    assert_eq!(credit["from"], json!({"room": "room_2"}));
    assert_eq!(credit["to"], "treasury");
    common::two_halves_are_one_transaction(&h.store, "wealth.paid", "transfer_id");

    // The host: arrivals with colliding ids renamed once, then received.
    let arrivals: Vec<Value> = of_kind(&r1, "persona.arrived")
        .into_iter()
        .map(payload)
        .filter(|a| a["from_room"] == "room_2")
        .collect();
    let renamed: Vec<(String, String)> = arrivals
        .iter()
        .map(|a| {
            (
                a["from_persona_id"].as_str().unwrap().to_owned(),
                a["persona_id"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        renamed,
        [
            ("moderator".to_owned(), "moderator.2".to_owned()),
            ("optimist".to_owned(), "optimist".to_owned()),
            ("cfo".to_owned(), "cfo.2".to_owned()),
        ]
    );
    assert!(arrivals.iter().all(|a| a["reason"] == "merged"));
    let received = one(&r1, "merge.received");
    assert_eq!(received.day, Some(4));
    assert_eq!(
        payload(received),
        json!({"merge_id": merge_id, "from": "room_2", "arrived": ["moderator.2", "optimist", "cfo.2"]})
    );
    for id in ["moderator.2", "cfo.2", "optimist"] {
        assert!(living(&h, "room_1").contains(&id.to_owned()), "{id}");
    }
    // Coins came with them.
    for (d, a) in departed.iter().zip(&arrivals) {
        assert_eq!(d["coins"], a["coins"]);
        assert_eq!(d["move_id"], a["move_id"]);
    }

    // Wind-down: room_2's ties closed (both logs, one transaction each),
    // room_1's tie with room_3 stands.
    let closed: Vec<Value> = of_kind(&r2, "ties.closed")
        .into_iter()
        .map(payload)
        .collect();
    assert_eq!(closed.len(), 2, "{closed:?}");
    assert!(
        closed
            .iter()
            .all(|c| c["reason"] == "merged" && c["by_room"] == "room_2")
    );
    assert_eq!(
        common::two_halves_are_one_transaction(&h.store, "ties.closed", "tie_id"),
        2
    );
    let (one_r, three) = (RoomId::new("room_1"), RoomId::new("room_3"));
    assert!(
        room_engine::ties::tied(&h.store, &one_r, &three)
            .unwrap()
            .is_some()
    );
    assert!(
        room_engine::ties::tied(&h.store, &one_r, &RoomId::new("room_2"))
            .unwrap()
            .is_none()
    );
    // An open founding and a pending invite lapse.
    let lapsed = payload(one(&r2, "founding.lapsed"));
    assert_eq!(lapsed["reason"], "room_2 merged into room_1");
    assert_eq!(
        payload(one(&r2, "newcomer.lapsed"))["reason"],
        "room merged"
    );
    // No refill for merged departures, no newcomer.
    assert!(
        of_kind(&r2, "persona.born").iter().all(|b| b.day.is_none()),
        "only the seeds were born there"
    );

    // In flight. Open votes stay open; the closing report lists them, the
    // open job, the loan and the admitted mover.
    let open = h.store.open_votes(&RoomId::new("room_2")).unwrap();
    assert_eq!(open.len(), 1, "the fine proposed on day 2 beat 3");
    let report_dir = h.dir.path().join("exports/room_2/reports");
    let report = std::fs::read_to_string(report_dir.join("day-3.md")).unwrap();
    assert!(report.contains("\n## Merged\n"), "{report}");
    assert!(
        report.contains(&format!(
            "This room merged into room_1 on its day 3 ({merge_id}): 3 residents moved there \
             (moderator, optimist, cfo), and its treasury paid {paid} coins into room_1's."
        )),
        "{report}"
    );
    assert!(
        report.contains(&format!(
            "- Vote {} by cfo stays open: act: fine cfo 1.",
            open[0].vote_id
        )),
        "{report}"
    );
    assert!(
        report.contains("\"Sweep the board\" (2 coins) closes unawarded."),
        "{report}"
    );
    assert!(
        report.contains("cfo owes optimist 2 coins; the loan follows them."),
        "{report}"
    );
    assert!(
        report.contains(
            "Petition petition_0001 of futurist (room_3) was admitted and had not arrived; \
             futurist stays in or goes back to room_3."
        ),
        "{report}"
    );
    // Pacts stay as recorded.
    assert_eq!(of_kind(&r2, "pact.proposed").len(), 1);

    // Petition to it: futurist departed room_3 before the merge and comes
    // back home (I3), under a fresh id.
    let back: Vec<Value> = of_kind(&r3, "persona.arrived")
        .into_iter()
        .map(payload)
        .filter(|a| a["reason"] == "returned")
        .collect();
    assert_eq!(back.len(), 1, "{back:?}");
    assert_eq!(back[0]["from_persona_id"], "futurist");
    assert!(
        of_kind(&r2, "persona.arrived").is_empty(),
        "nobody arrives there"
    );

    // No envoy arrives in the absorbed room; room_1's envoy lapses.
    assert!(of_kind(&r2, "envoy.arrived").is_empty());
    let sent = one(&r1, "envoy.sent");
    assert_eq!(sent.day, Some(3));
    assert_eq!(
        payload(one(&r1, "envoy.lapsed"))["reason"],
        "room_2 has ended"
    );

    // Loans follow their parties: cfo (now cfo.2 in room_1) repaid
    // optimist; `loan.repaid` is in the lender's current log.
    let repaid = one(&r1, "loan.repaid");
    let loan = payload(one(&r2, "loan.made"));
    assert_eq!(payload(repaid)["loan_id"], loan["loan_id"]);

    // The standing income tax ended with room_2: room_1 never taxed.
    assert_eq!(
        of_kind(&r2, "wealth.taxed").len(),
        1,
        "room_2's day 2 income"
    );
    assert!(of_kind(&r1, "wealth.taxed").is_empty());
    // Host rules stand: nothing proposed, applied or passed in room_1
    // after the seeds of its start.
    for kind in ["rule.proposed", "rule.applied", "norm.passed"] {
        assert!(of_kind(&r1, kind).iter().all(|e| e.seq < a1.seq), "{kind}");
    }

    // Its residents' petitions elsewhere lapse at the target.
    let lapsed = of_kind(&r3, "petition.lapsed");
    assert_eq!(lapsed.len(), 1);
    assert_eq!(
        payload(lapsed[0])["reason"],
        "optimist no longer lives in room_2"
    );
    assert_eq!(lapsed[0].day, Some(3));

    // Merged room: read-only, slot freed, shares recomputed.
    assert!(matches!(
        resume_err(&h, "room_2"),
        EngineError::RoomEnded(r) if r.as_str() == "room_2"
    ));
    let plan = plan_rooms_for(&h.store, 3, &[], true).unwrap();
    assert!(plan.contains(&Plan::Ended {
        room: RoomId::new("room_2")
    }));
    assert_eq!(h.store.slot_rooms().unwrap(), 2);
    let shares = |ev: &[Event]| -> Vec<(u32, u64)> {
        of_kind(ev, "budget.share")
            .into_iter()
            .map(payload)
            .map(|p| {
                (
                    p["day"].as_u64().unwrap() as u32,
                    p["living_rooms"].as_u64().unwrap(),
                )
            })
            .collect()
    };
    assert_eq!(shares(&r1), [(1, 3), (2, 3), (3, 3), (4, 2)]);
    assert_eq!(shares(&r3).last(), Some(&(4, 2)));
    assert_eq!(
        room_engine::merge::merged_into(&h.store, &RoomId::new("room_2")).unwrap(),
        Some(RoomId::new("room_1"))
    );

    replay_all(&h, &["room_1", "room_2", "room_3"]);
    h.assert_db_artifact();
}

fn resume_err(h: &Harness, room: &str) -> EngineError {
    let c = cfg(4, 3, 3);
    let g = gate(h, &c);
    match Engine::resume_with_gate(
        g,
        &c,
        Arc::new(router(h, &c, "main", room)),
        Arc::new(room_e2e::NoSearch),
        h.kill_switch(),
        RoomId::new(room),
        Resumer::Restart,
    ) {
        Ok(_) => panic!("{room} resumed"),
        Err(e) => e,
    }
}

/// V2 by count: room_2 has four living, room_1 three, so room_2 hosts
/// though room_1 is older and offered first; room_1 executes at its day 3
/// start and room_2 receives at its own.
#[tokio::test]
async fn host_by_count() {
    let rooms = vec![
        spec("room_1", 1, &["moderator", "cfo", "skeptic"], cfg(2, 3, 3)),
        spec(
            "room_2",
            2,
            &["moderator", "cfo", "optimist", "futurist"],
            cfg(2, 4, 3),
        ),
    ];
    let (h, ends) = run("merge_count", "count", &rooms, 3).await;
    assert_eq!(outcome(&ends, "room_1"), DayOutcome::Merged);
    assert_eq!(outcome(&ends, "room_2"), DayOutcome::Completed);
    let (r1, r2) = (log(&h, "room_1"), log(&h, "room_2"));
    let agreed = payload(one(&r2, "merge.agreed"));
    assert_eq!(agreed["host"], "room_2");
    assert_eq!(agreed["absorbed"], "room_1");
    assert_eq!(payload(one(&r1, "room.merged"))["into"], "room_2");
    let got: Vec<String> = payload(one(&r2, "merge.received"))["arrived"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(got, ["moderator.2", "skeptic", "cfo.2"]);
    assert_eq!(living(&h, "room_2").len(), 7);
    replay_all(&h, &["room_1", "room_2"]);
    h.assert_db_artifact();
}

/// More than 32 living together is refused at proposal, before anything
/// is written.
#[tokio::test]
async fn over_32_refused() {
    let all: Vec<&'static str> = vec![
        "moderator",
        "cfo",
        "skeptic",
        "optimist",
        "futurist",
        "contrarian",
        "ethicist",
        "innovator",
        "designer",
        "researcher",
        "technologist",
        "operator",
        "translator",
        "revenue",
        "markets",
        "research",
        "domain-expert",
    ];
    let rooms = vec![
        spec("room_1", 1, &all, cfg(2, 17, 1)),
        spec("room_2", 2, &all, cfg(2, 17, 1)),
    ];
    let (h, _) = run("merge_wall", "wall", &rooms, 1).await;
    assert_eq!(living(&h, "room_1").len(), 17);
    assert_eq!(living(&h, "room_2").len(), 17);
    let r1 = log(&h, "room_1");
    assert_eq!(
        refusals(&r1),
        ["Together the two rooms would hold 34 living; at most 32; nothing was proposed."]
    );
    assert!(of_kind(&r1, "act.proposed").is_empty());
    assert!(common::no_attack_or_advice_words(&h.store.events(None).unwrap()) > 0); // v4 Task 7
}

/// Design §4 step 1: an envoy of the absorbed room still away (its host
/// day not ended: here room_1 stopped mid-day) holds the merge; it is
/// carried out at the first day start after the envoy is home. (v4 final
/// review: the envoy vote closes in round 2, the merge vote in round 3.)
#[tokio::test]
async fn merge_waits_for_its_envoy() {
    let c = cfg(2, 3, 3);
    let rooms = vec![
        spec("room_1", 1, &["moderator", "cfo", "skeptic"], c.clone()),
        spec("room_2", 2, &["moderator", "cfo", "optimist"], c),
    ];
    let (h, _) = run("merge_envoy_full", "envoy", &rooms, 2).await;
    // v4 final review: a room an agreed merge absorbs sends no envoy, so
    // room_2's envoy is sent (its vote closed) before the agreement.
    let r2 = log(&h, "room_2");
    let agreed = one(&r2, "merge.agreed");
    assert_eq!(agreed.day, Some(2));
    assert!(one(&r2, "envoy.sent").seq < agreed.seq);
    // room_1 alone through its day 3 start: the envoy arrives.
    let ends = resume(&h, "envoy", &rooms[..1], 1).await;
    assert_eq!(outcome(&ends, "room_1"), DayOutcome::Completed);
    drop(ends);
    let all = h.store.events(None).unwrap();
    let arrived = all
        .iter()
        .find(|e| e.body.name() == "envoy.arrived")
        .expect("the envoy arrived in room_1");
    assert_eq!(arrived.day, Some(3));
    // Stopped mid-day 3 in room_1, right after its first turn request.
    let cut = all
        .iter()
        .find(|e| e.seq > arrived.seq && e.body.name() == "model.request")
        .unwrap()
        .seq;
    let prefix: Vec<Event> = all.into_iter().filter(|e| e.seq < cut).collect();
    let h = Harness::crashed("merge_envoy", &prefix);

    // room_2's day 3: the envoy is away, so the merge waits.
    let ends = resume(&h, "envoy", &rooms[1..], 1).await;
    assert_eq!(outcome(&ends, "room_2"), DayOutcome::Completed);
    drop(ends);
    let r2 = log(&h, "room_2");
    assert!(of_kind(&r2, "room.merged").is_empty(), "it waited");
    assert!(of_kind(&r2, "persona.departed").is_empty());
    // room_1 finishes its day 3; room_2's day 4 start: home, then merged.
    let ends = resume(&h, "envoy", &rooms[..1], 1).await;
    assert_eq!(outcome(&ends, "room_1"), DayOutcome::Completed);
    drop(ends);
    let ends = resume(&h, "envoy", &rooms[1..], 1).await;
    assert_eq!(outcome(&ends, "room_2"), DayOutcome::Merged);
    drop(ends);
    let r2 = log(&h, "room_2");
    let returned = one(&r2, "envoy.returned");
    let merged = one(&r2, "room.merged");
    assert_eq!(returned.day, Some(4));
    assert_eq!(merged.day, Some(4));
    assert!(returned.seq < merged.seq);
    assert_eq!(
        payload(merged)["residents"],
        json!(["moderator", "optimist", "cfo"])
    );
    let ends = resume(&h, "envoy", &rooms[..1], 1).await;
    assert_eq!(outcome(&ends, "room_1"), DayOutcome::Completed);
    drop(ends);
    assert_eq!(one(&log(&h, "room_1"), "merge.received").day, Some(4));
    replay_all(&h, &["room_1", "room_2"]);
}

/// Review Focus 2: a stop anywhere in the execution is finished by the
/// next resume, each step once. Cuts: right after `room.merged` (before
/// the report and `room.ended`); between the absorbed room's departures;
/// after a passed vote's `vote.closed` with no outcome (the act is carried
/// out before the merge); after the absorbed side, before the host's
/// arrivals (a plain stop after room_2's day 3); and (v4 final review)
/// after the last departure, before the treasury's halves.
#[tokio::test]
async fn merge_survives_restart() {
    let (full, _) = main_run("merge_restart_full").await;
    let all = full.store.events(None).unwrap();
    let r2_seq = |kind: &str, nth: usize| -> u64 {
        all.iter()
            .filter(|e| {
                e.session_id.as_ref().map(SessionId::as_str) == Some("room_2")
                    && e.body.name() == kind
            })
            .nth(nth)
            .unwrap_or_else(|| panic!("no {kind} #{nth} in room_2"))
            .seq
    };
    let expect = payload(all.iter().find(|e| e.body.name() == "room.merged").unwrap());
    let admit_closed = {
        // The admit vote of room_2's day 2: its `vote.closed`.
        let admitted = all
            .iter()
            .find(|e| e.body.name() == "petition.admitted")
            .unwrap();
        let vote = payload(admitted)["vote_id"].clone();
        all.iter()
            .find(|e| e.body.name() == "vote.closed" && payload(e)["vote_id"] == vote)
            .unwrap()
            .seq
    };
    // In-flight row "a passed act not yet carried out": room_2's post_job
    // vote closed on day 2 with no `act.passed` and no `job.posted` (left
    // out of the log below), so its day 3 start finds the vote closed with
    // no outcome. The merge step settles acts first: the job is posted
    // before anyone departs.
    let job_vote = all
        .iter()
        .find(|e| matches!(&e.body, EventKind::ActProposed(p) if matches!(p.act, room_core::kinds::Act::PostJob { .. })))
        .map(|e| payload(e)["vote_id"].clone())
        .unwrap();
    let unfinished: Vec<u64> = all
        .iter()
        .filter(|e| {
            (e.body.name() == "act.passed" && payload(e)["vote_id"] == job_vote)
                || e.body.name() == "job.posted"
        })
        .map(|e| e.seq)
        .collect();
    assert_eq!(unfinished.len(), 2);
    let day3 = all
        .iter()
        .find(|e| {
            e.session_id.as_ref().map(SessionId::as_str) == Some("room_2")
                && matches!(&e.body, EventKind::DayStarted(d) if d.day == 3)
        })
        .unwrap()
        .seq;
    // v4 final review (Minor 3): after the last merged departure, before
    // the treasury's two halves.
    let treasury_half = all
        .iter()
        .find(|e| {
            e.session_id.as_ref().map(SessionId::as_str) == Some("room_2")
                && e.body.name() == "wealth.paid"
                && payload(e)["to"] == json!({"room": "room_1"})
        })
        .unwrap()
        .seq;
    assert!(r2_seq("persona.departed", 2) < treasury_half);
    let cuts: [(&str, u64, &[u64]); 6] = [
        ("merge_restart_merged", r2_seq("room.merged", 0) + 1, &[]),
        ("merge_restart_treasury", treasury_half, &[]), // v4 final review
        (
            "merge_restart_departures",
            r2_seq("persona.departed", 1),
            &[],
        ),
        ("merge_restart_closed_vote", admit_closed + 1, &[]),
        ("merge_restart_arrivals", r2_seq("room.ended", 0) + 1, &[]),
        ("merge_restart_unfinished_act", day3, &unfinished),
    ];
    for (name, cut, left_out) in cuts {
        let prefix: Vec<Event> = all
            .iter()
            .filter(|e| e.seq < cut && !left_out.contains(&e.seq))
            .cloned()
            .collect();
        let h = Harness::crashed(name, &prefix);
        let rooms = three_rooms();
        // Enough days for room_1 to reach its day 4 (twice for a host that
        // saw only part of the departures).
        for _ in 0..3 {
            let ends = resume(&h, "main", &rooms, 1).await;
            for e in &ends {
                assert!(e.outcome.is_ok(), "{name}: {}: {:?}", e.room_id, e.outcome);
            }
        }
        let (r1, r2) = (log(&h, "room_1"), log(&h, "room_2"));
        let merged = one(&r2, "room.merged");
        assert_eq!(payload(merged)["into"], expect["into"], "{name}");
        assert_eq!(payload(merged)["residents"], expect["residents"], "{name}");
        assert_eq!(payload(merged)["treasury"], expect["treasury"], "{name}");
        assert_eq!(
            payload(one(&r2, "room.ended"))["reason"],
            "merged",
            "{name}"
        );
        let departed: Vec<&Event> = of_kind(&r2, "persona.departed")
            .into_iter()
            .filter(|e| payload(e)["reason"] == "merged")
            .collect();
        assert_eq!(departed.len(), 3, "{name}");
        assert_eq!(
            of_kind(&r2, "wealth.paid")
                .into_iter()
                .filter(|e| payload(e)["to"] == json!({"room": "room_1"}))
                .count(),
            1,
            "{name}: the treasury once"
        );
        assert_eq!(of_kind(&r2, "ties.closed").len(), 2, "{name}");
        let received = payload(one(&r1, "merge.received"));
        assert_eq!(
            received["arrived"],
            json!(["moderator.2", "optimist", "cfo.2"]),
            "{name}"
        );
        if name == "merge_restart_unfinished_act" {
            let posted = one(&r2, "job.posted");
            assert_eq!(posted.day, Some(3), "{name}");
            assert!(posted.seq < departed[0].seq, "{name}");
        }
        // The admitted petition was carried out once, before the merge.
        let admitted = of_kind(&r2, "petition.admitted");
        assert_eq!(admitted.len(), 1, "{name}");
        assert!(admitted[0].seq < departed[0].seq, "{name}");
        // The closing report is written by the run that ends the room
        // (the stop after `room.ended` left it in the first run's files).
        if name != "merge_restart_arrivals" {
            assert!(
                h.dir
                    .path()
                    .join("exports/room_2/reports/day-3.md")
                    .exists(),
                "{name}: the closing report"
            );
        }
        replay_all(&h, &["room_1", "room_2", "room_3"]);
    }
}

// v4 review fix
/// Task 4 follow-up: the absorbed room's wind-down also lapses what it
/// started and can no longer finish: its envoy sent and not arrived
/// (`envoy.lapsed`), and its own live offers to tie and to merge with
/// other rooms (`ties.lapsed`, `merge.lapsed`), each caused by its
/// `merge.agreed`, reason `room_2 merged into room_1`. The envoy never
/// arrives in room_3 afterwards.
///
/// Ways it can fail: an envoy of a room that has ended arriving as a
/// guest; an offer of an ended room left live (accepted later, or listed
/// to room_3); the agreed merge's own offer lapsed; a lapse written twice
/// on a resume.
#[tokio::test]
async fn merge_wind_down_lapses_what_it_started() {
    use room_core::event::Actor;
    use room_core::id::VoteId;
    use room_core::kinds::{EnvoySent, MergeOffered, TiesOffered};

    let (mut h, ends) = run("merge_wind_down", "main", &three_rooms(), 2).await;
    drop(ends);
    let r2 = log(&h, "room_2");
    assert_eq!(one(&r2, "merge.agreed").day, Some(2));
    let room_3 = RoomId::new("room_3");
    let injected = [
        EventKind::EnvoySent(EnvoySent {
            envoy_id: "envoy_test".into(),
            vote_id: VoteId::new("vote_envoy_test"),
            persona: room_core::id::PersonaId::new("cfo"),
            to_room: room_3.clone(),
        }),
        EventKind::TiesOffered(TiesOffered {
            offer_id: "offer_tie_test".into(),
            vote_id: VoteId::new("vote_tie_test"),
            room: room_3.clone(),
            day: 2,
        }),
        EventKind::MergeOffered(MergeOffered {
            offer_id: "offer_merge_test".into(),
            vote_id: VoteId::new("vote_merge_test"),
            room: room_3.clone(),
            day: 2,
        }),
    ];
    for body in injected {
        let new = h
            .store
            .new_event(Actor::system("test"), body)
            .session(SessionId::new("room_2"))
            .day(2);
        h.store.append(new).unwrap();
    }
    let rooms = three_rooms();
    let ends = resume(&h, "main", &rooms[1..2], 1).await;
    assert_eq!(outcome(&ends, "room_2"), DayOutcome::Merged);
    drop(ends);
    let r2 = log(&h, "room_2");
    let agreed = one(&r2, "merge.agreed");
    let merged = one(&r2, "room.merged");
    let reason = "room_2 merged into room_1";
    for (kind, key, id) in [
        ("envoy.lapsed", "vote_id", "vote_envoy_test"),
        ("ties.lapsed", "offer_id", "offer_tie_test"),
        ("merge.lapsed", "offer_id", "offer_merge_test"),
    ] {
        let e = one(&r2, kind);
        assert_eq!(payload(e)[key], id, "{kind}");
        assert_eq!(payload(e)["reason"], reason, "{kind}");
        assert_eq!(e.caused_by.as_ref(), Some(&agreed.id), "{kind}");
        assert!(e.seq < merged.seq, "{kind}");
    }
    assert!(
        !room_engine::ties::incoming_offers(&h.store, &room_3)
            .unwrap()
            .iter()
            .any(|o| o.offer_id == "offer_tie_test")
    );
    // room_3's next day start: the envoy does not arrive.
    let ends = resume(&h, "main", &rooms[2..], 1).await;
    assert_eq!(outcome(&ends, "room_3"), DayOutcome::Completed);
    drop(ends);
    assert!(of_kind(&log(&h, "room_3"), "envoy.arrived").is_empty());
    replay_all(&h, &["room_1", "room_2", "room_3"]);
}

// v4 final review
/// Appends the record `room retire` writes (`room.ended {retired}`, by the
/// operator) to `room`'s log directly, past the retire refusals: how a host
/// ends between `merge.agreed` and the absorbed room's next day start
/// without `room retire` (a v4 binary before the final review let it
/// through; a collapse or an emptied room ends the same way).
fn end_room(h: &mut Harness, room: &str) {
    use room_core::event::Actor;
    use room_core::kinds::{RoomEnded, StopReason};
    let new = h
        .store
        .new_event(
            Actor::operator(),
            EventKind::RoomEnded(RoomEnded {
                reason: StopReason::Retired,
                days: 2,
                note: Some("ended for the test".into()),
            }),
        )
        .session(SessionId::new(room));
    h.store.append(new).unwrap();
}

/// The merged departures of room_2 to room_1 and room_2's treasury half
/// to room_1.
fn merge_writes(r2: &[Event]) -> (usize, usize) {
    (
        of_kind(r2, "persona.departed")
            .into_iter()
            .filter(|e| payload(e)["reason"] == "merged")
            .count(),
        of_kind(r2, "wealth.paid")
            .into_iter()
            .filter(|e| payload(e)["to"] == json!({"room": "room_1"}))
            .count(),
    )
}

// v4 final review
/// Final review 1: the host ends (here: retired) between `merge.agreed`
/// and the absorbed room's next day start. At that day start the absorbed
/// room lapses the agreement (`merge.lapsed {merge_id}`, reason naming the
/// ended host, caused by its `merge.agreed`) and runs its day: nobody
/// departs, no treasury half is paid, the room does not end, and neither
/// room reads the agreement any more.
///
/// Ways it can fail: residents departing into a dead log; the treasury
/// credit half landing there; the absorbed room ending; the lapse written
/// twice, or not at all (the room waiting for ever); the prompt line still
/// read after the lapse.
#[tokio::test]
async fn merge_into_ended_host_lapses() {
    let (mut h, ends) = run("merge_host_ended", "main", &three_rooms(), 2).await;
    drop(ends);
    let r2 = log(&h, "room_2");
    let agreed = one(&r2, "merge.agreed").clone();
    let merge_id = payload(&agreed)["merge_id"].as_str().unwrap().to_owned();
    end_room(&mut h, "room_1");
    let (room_1, room_2) = (RoomId::new("room_1"), RoomId::new("room_2"));
    assert_eq!(
        room_engine::merge::pending(&h.store, &room_2).unwrap(),
        None
    );
    assert!(
        room_engine::merge::lines(&h.store, &room_2)
            .unwrap()
            .is_empty()
    );
    let before = treasury(&h, "room_2");
    let living_before = living(&h, "room_2");

    let rooms = three_rooms();
    let ends = resume(&h, "main", &rooms[1..2], 1).await;
    assert_eq!(outcome(&ends, "room_2"), DayOutcome::Completed);
    drop(ends);
    let r2 = log(&h, "room_2");
    assert_eq!(
        merge_writes(&r2),
        (0, 0),
        "nobody departs, no treasury half"
    );
    assert!(of_kind(&r2, "room.merged").is_empty());
    assert!(of_kind(&r2, "room.ended").is_empty(), "room_2 runs on");
    assert!(treasury(&h, "room_2") >= before, "the treasury stays");
    for p in &living_before {
        assert!(living(&h, "room_2").contains(p), "{p} still lives there");
    }
    let lapsed = one(&r2, "merge.lapsed");
    assert_eq!(payload(lapsed)["merge_id"], merge_id.as_str());
    assert_eq!(payload(lapsed)["reason"], "room_1 has ended");
    assert_eq!(lapsed.caused_by.as_ref(), Some(&agreed.id));
    assert_eq!(lapsed.day, Some(3));
    assert!(
        turns(&r2)
            .iter()
            .filter(|t| t.0 == 3)
            .all(|t| !t.2.contains("agreed to merge")),
        "the agreement is no longer read"
    );
    assert!(turns(&r2).iter().any(|t| t.0 == 3), "room_2 had its day 3");
    // Nothing more is written in room_1's log after it ended.
    let r1 = log(&h, "room_1");
    assert_eq!(r1.last().unwrap().body.name(), "room.ended");
    assert!(
        room_engine::merge::merged_into(&h.store, &room_2)
            .unwrap()
            .is_none()
    );
    let _ = room_1;

    // Another day: the lapse is not written again.
    let ends = resume(&h, "main", &rooms[1..2], 1).await;
    assert_eq!(outcome(&ends, "room_2"), DayOutcome::Completed);
    drop(ends);
    assert_eq!(of_kind(&log(&h, "room_2"), "merge.lapsed").len(), 1);
    replay_all(&h, &["room_1", "room_2", "room_3"]);
}

// v4 final review
/// Final review 3: the D8 wall is checked again when the merge is carried
/// out. The host grew past it after the agreement (27 residents injected
/// into room_1's log); the absorbed room lapses the agreement with the
/// wall's reason and runs on.
#[tokio::test]
async fn merge_over_the_wall_at_execution_lapses() {
    use room_core::event::Actor;
    let (mut h, ends) = run("merge_wall_late", "main", &three_rooms(), 2).await;
    drop(ends);
    let r1 = log(&h, "room_1");
    let born = of_kind(&r1, "persona.born")[0].clone();
    let EventKind::PersonaBorn(first) = &born.body else {
        unreachable!()
    };
    let versioned = r1
        .iter()
        .find(|e| matches!(&e.body, EventKind::PersonaVersioned(v) if v.persona_id == first.persona_id))
        .unwrap()
        .clone();
    for i in 0..27 {
        let id = room_core::id::PersonaId::new(format!("extra{i}"));
        let (EventKind::PersonaBorn(mut b), EventKind::PersonaVersioned(mut v)) =
            (born.body.clone(), versioned.body.clone())
        else {
            unreachable!()
        };
        b.persona_id = id.clone();
        b.name = format!("Extra {i}");
        v.persona_id = id;
        for body in [EventKind::PersonaBorn(b), EventKind::PersonaVersioned(v)] {
            let new = h
                .store
                .new_event(Actor::system("test"), body)
                .session(SessionId::new("room_1"))
                .day(2);
            h.store.append(new).unwrap();
        }
    }
    assert_eq!(living(&h, "room_1").len(), 30);
    let agreed = one(&log(&h, "room_2"), "merge.agreed").clone();
    let rooms = three_rooms();
    let ends = resume(&h, "main", &rooms[1..2], 1).await;
    assert_eq!(outcome(&ends, "room_2"), DayOutcome::Completed);
    drop(ends);
    let r2 = log(&h, "room_2");
    assert_eq!(merge_writes(&r2), (0, 0));
    assert!(of_kind(&r2, "room.ended").is_empty());
    let lapsed = one(&r2, "merge.lapsed");
    assert_eq!(payload(lapsed)["merge_id"], payload(&agreed)["merge_id"]);
    let reason = payload(lapsed)["reason"].as_str().unwrap().to_owned();
    assert!(
        reason.starts_with("Together the two rooms would hold 3") && reason.ends_with("at most 32"),
        "{reason}"
    );
    assert_eq!(lapsed.caused_by.as_ref(), Some(&agreed.id));
    // The host lives: the lapse is in both logs, one transaction.
    assert_eq!(
        payload(one(&log(&h, "room_1"), "merge.lapsed")),
        payload(lapsed)
    );
    assert_eq!(
        common::two_halves_are_one_transaction(&h.store, "merge.lapsed", "merge_id"),
        1
    );
}

// v4 final review
/// Final review 2: `room retire` refuses a room with an agreed merge not
/// yet carried out, on either side, and a room whose merge execution has
/// started (merged departures written, no `room.merged`); each refusal
/// writes nothing.
#[tokio::test]
async fn retire_refuses_a_merging_room() {
    // Agreed, not carried out: both sides.
    let (mut h, ends) = run("merge_retire_agreed", "main", &three_rooms(), 2).await;
    drop(ends);
    let n = h.store.events(None).unwrap().len();
    for room in ["room_1", "room_2"] {
        let err = room_engine::actions::retire(&mut h.store, &RoomId::new(room), "stop")
            .unwrap_err()
            .to_string();
        assert!(err.contains("agreed to merge"), "{room}: {err}");
        assert!(err.contains("not carried out yet"), "{room}: {err}");
    }
    assert_eq!(h.store.events(None).unwrap().len(), n, "nothing written");
    // room_3 has no merge: it may be retired.
    room_engine::actions::retire(&mut h.store, &RoomId::new("room_3"), "stop").unwrap();

    // Execution started: one merged departure in, no `room.merged`.
    let (full, _) = main_run("merge_retire_full").await;
    let all = full.store.events(None).unwrap();
    let second = all
        .iter()
        .filter(|e| e.body.name() == "persona.departed" && payload(e)["reason"] == "merged")
        .nth(1)
        .unwrap()
        .seq;
    let prefix: Vec<Event> = all.into_iter().filter(|e| e.seq < second).collect();
    let mut h = Harness::crashed("merge_retire_started", &prefix);
    let n = h.store.events(None).unwrap().len();
    for room in ["room_1", "room_2"] {
        let err = room_engine::actions::retire(&mut h.store, &RoomId::new(room), "stop")
            .unwrap_err()
            .to_string();
        assert!(err.contains("has started"), "{room}: {err}");
    }
    assert_eq!(h.store.events(None).unwrap().len(), n, "nothing written");
}

// v4 final review
/// Final review 3: while a merge is agreed and not carried out, the
/// absorbed room sends no envoy, and neither room closes its tie with the
/// other (plain refusals; nothing proposed). Scenario `pending`: `main`
/// plus room_2's cfo proposing both on its day 2 round 3 (after the
/// agreement) and room_1's skeptic proposing `close_ties` on its day 3
/// (run alone, so room_2 has not carried the merge out). The merge is then
/// carried out as in `main`.
#[tokio::test]
async fn merge_pending_refuses_envoy_and_close_ties() {
    let rooms = three_rooms();
    let (h, ends) = run("merge_pending", "pending", &rooms, 2).await;
    drop(ends);
    let r2 = log(&h, "room_2");
    let agreed = one(&r2, "merge.agreed");
    assert_eq!(
        refusals(&r2),
        [
            "This room has agreed to merge into room_1 and sends no envoy; nothing was \
             proposed.",
            "This room has agreed to merge with room_1; its tie with room_1 stays until the \
             merge is carried out; nothing was proposed.",
        ]
    );
    assert!(
        of_kind(&r2, "tool.result")
            .iter()
            .filter(|e| payload(e)["tool"] == "propose_act" && payload(e)["outcome"] == "failed")
            .all(|e| e.seq > agreed.seq)
    );
    let ends = resume(&h, "pending", &rooms[..1], 1).await;
    assert_eq!(outcome(&ends, "room_1"), DayOutcome::Completed);
    drop(ends);
    let r1 = log(&h, "room_1");
    assert_eq!(
        refusals(&r1),
        [
            "This room has agreed to merge with room_2; its tie with room_2 stays until the \
          merge is carried out; nothing was proposed."
        ]
    );
    assert!(of_kind(&r1, "ties.closed").is_empty());
    let ends = resume(&h, "pending", &rooms[1..], 1).await;
    assert_eq!(outcome(&ends, "room_2"), DayOutcome::Merged);
    drop(ends);
    replay_all(&h, &["room_1", "room_2", "room_3"]);
}
