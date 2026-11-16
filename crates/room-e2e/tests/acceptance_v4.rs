//! v4 acceptance (plan Task 8): a v3.2-shaped database (three rooms ×
//! three days under the v3.2 room.toml: `[society] wealth` and
//! `neighbours` on, no daily income, `room_cap` 4, a shared day of 20,
//! then world-desk profits into each treasury) is restarted with the v4
//! ship-time numbers, `room_cap = 5` and `usd_per_day = 25`, and runs in
//! two `room run`s (days 4–7, then a restart for days 8–11): one store,
//! one budget gate per run, one room factory.
//!
//! The fixture (`acceptance_v4.mock.json`) has one list per room plus
//! `common`; days are each room's own (room_1..room_3 share theirs; room_4
//! runs on its own days from its founding). What the run does:
//! - day 4: room_1 offers ties to room_2, room_2 counters (tied, both logs,
//!   one transaction) and offers room_3, which counters; room_3 sends its
//!   translator to room_1 as an envoy.
//! - day 5: the board (room_1 posts, room_2 answers; each reads the other's
//!   post); room_1's cfo pays `moderator@room_2` 2; room_1 passes `pay_room`
//!   of 5 to room_2; room_2's moderator lends `skeptic@room_1` 3, due on
//!   room_2's day 8. The guest `translator@room_3` asks room_1 to take it
//!   in; room_1 admits it the same day; room_3's next day start records its
//!   return and its departure; it arrives in room_1 on day 6.
//! - day 6: skeptic repays across the tie (`loan.repaid` in the lender's
//!   log); room_2's optimist, contrarian and ethicist propose and join a
//!   founding ("Lantern", 10 coins each) and room_2 passes `endow` of 15.
//! - day 7: room_2 founds room_4 (four rooms; budget shares 25 / 4) and
//!   refills only up to its `population` of 4; room_4 starts in the same
//!   process and its treasury receives the 15.
//! - restart; day 8: room_2 and room_3 (four living each) pass `merge`;
//!   room_2, the older, hosts. Day 9: room_3 departs whole, its treasury
//!   and tie close, `room.merged`, `room.ended {merged}`; day 10: room_2
//!   receives them, room_3's moderator renamed `moderator.2`, who posts on
//!   room_2's board with room_1. Shares are 25 / 3 again.
//!
//! Ways it can fail, each checked below: a v4 event (or a room account)
//! before the switch; a v4 feature not exercised, or in the wrong room or
//! day; a two-sided fact in one log, or in two transactions; coins created
//! or lost in any room, room halves included (`coins_conserved`); a share
//! that is not `usd_per_day` ÷ the rooms living then, or spend past it
//! (`walk_spend`); a room's log that needs another's rows
//! (`assert_rooms_replay_apart`); a projection that does not replay
//! (`assert_replay_equal`); an updated row (`append_only_held`); a key in
//! any output; a model id or trait id in a request; attack wording in
//! persona-facing text outside the personas' own words.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use common::{
    append_only_held, files_under, hour, no_model_in_requests, no_secret_in, room_events, rows,
    walk_spend,
};
use room_core::config::OuterConfig;
use room_core::event::{Event, read_jsonl, write_jsonl};
use room_core::id::RoomId;
use room_core::kinds::{Account, EventKind, PaySide};
use room_core::traits::TraitLibrary;
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, Resumer, RoomSetup};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{
    Plan, RoomEnd, RoomFactory, Stop, plan_rooms, plan_rooms_for, run_rooms, verdict,
};
use room_llm::{BudgetGate, GateCaps, MockTransport, Router, Secrets};
use serde_json::{Value, json};

const BASE_SEED: u64 = 41;
/// Days of the v3.2 database, then of each v4 `room run`.
const OLD_DAYS: u32 = 3;
const RUN_2: u32 = 4;
const RUN_3: u32 = 4;
const LAST_DAY: u32 = OLD_DAYS + RUN_2 + RUN_3;
/// Provider and model names no prompt holds by chance.
const PROVIDER: &str = "quillfen";
const ROLE_MODEL: &str = "qf-heron-2";
const PERSONA_MODEL: &str = "qf-wren-5";
const SUPERVISOR: &str = "qf-stork-7";

// Sentinels: what the test's env holds. None may appear in any output.
const CHAT_KEY: &str = "sk-SENTINEL-chat-v4-5e1b";
const SEARCH_KEY: &str = "SENTINEL-brave-v4-77c0";

const ROOM_1: &[&str] = &["moderator", "cfo", "skeptic", "futurist"];
const ROOM_2: &[&str] = &["moderator", "optimist", "contrarian", "ethicist"];
const ROOM_3: &[&str] = &["moderator", "translator", "designer", "researcher"];

fn env(name: &str) -> Option<String> {
    Some(
        match name {
            "MOCK_API_KEY" => CHAT_KEY,
            "MOCK_SEARCH_KEY" => SEARCH_KEY,
            _ => return None,
        }
        .to_owned(),
    )
}

fn prices() -> String {
    let chat = |m: &str| {
        format!(
            r#"{{"provider": "{PROVIDER}", "model": "{m}", "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false}}"#
        )
    };
    format!(
        r#"{{"models": [{}, {}, {}],
        "search": [{{"provider": "brave", "usd_per_call": 0.005, "verified": false}}]}}"#,
        chat(ROLE_MODEL),
        chat(PERSONA_MODEL),
        chat(SUPERVISOR),
    )
}

/// The live room.toml: v3.2 (`room_cap` 4, a shared day of 20), then the
/// v4 ship-time numbers (`room_cap` 5, 25).
fn cfg(v4: bool) -> OuterConfig {
    let (cap, per_day) = if v4 { (5, 25.0) } else { (4, 20.0) };
    let toml = format!(
        r#"
[caps]
weekly_usd_cap = 175.0
usd_per_day = {per_day:.1}
usd_per_room_day = 10.0
max_tokens_per_call = 4096
search_calls_per_hour = 20

[providers.{PROVIDER}]
kind = "openai_compatible"
base_url = "mock://unused"
api_key_env = "MOCK_API_KEY"

[models]
moderator = {{ provider = "{PROVIDER}", model = "{ROLE_MODEL}" }}
persona = {{ provider = "{PROVIDER}", model = "{PERSONA_MODEL}" }}
supervisor = {{ provider = "{PROVIDER}", model = "{SUPERVISOR}" }}

[search]
kind = "brave"
base_url = "mock://unused"
api_key_env = "MOCK_SEARCH_KEY"

[paths]
db = "room.db"
exports = "exports"
kill_file = "KILL"

[world]
room_cap = {cap}
population = 4
rounds_per_day = 3
min_day_seconds = 0
cost_pressure_usd_per_day = 10.0
[persona]
mutation_rate = 0.0
stagnation_days = 30
memory_retention_days = 30
bond_min = -1.0
bond_days = 1
parent_cooldown_days = 0
[society]
wealth = true
neighbours = true
"#
    );
    let cfg = OuterConfig::from_toml_str(&toml).expect("acceptance_v4 room.toml");
    room_e2e::with_traits(room_e2e::with_seeds(cfg))
}

fn seeds(ids: &[&str]) -> Vec<room_core::seed::Seed> {
    load_seeds(&room_e2e::seeds_dir())
        .unwrap()
        .into_iter()
        .filter(|s| ids.contains(&s.id.as_str()))
        .collect()
}

/// `room` of `acceptance_v4.mock.json` plus its `common` entries.
fn mock(room: &str) -> Arc<MockTransport> {
    let path = room_e2e::fixture_path("acceptance_v4.mock.json");
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut chat: Vec<Value> = all[room].as_array().cloned().unwrap_or_default();
    chat.extend(all["common"].as_array().unwrap().iter().cloned());
    let json = json!({ "chat": chat }).to_string();
    Arc::new(
        MockTransport::from_fixture_json(&json)
            .unwrap()
            .requiring_judge(),
    )
}

fn router(h: &Harness, cfg: &OuterConfig, m: Arc<MockTransport>) -> Arc<Router> {
    Arc::new(room_e2e::transport_router_keyed(
        cfg,
        m,
        h.kill_switch(),
        &prices(),
        PROVIDER,
        &Secrets::from_lookup(cfg, env),
    ))
}

fn room(id: &str) -> RoomId {
    RoomId::new(id)
}

/// One `room run`: `first` starts the three seeded rooms; a later one
/// continues every living room the store holds. Each room has its own
/// mock; a room founded during the run gets room_4's.
async fn run(h: &Harness, cfg: &OuterConfig, days: u32, first: bool) -> Vec<RoomEnd> {
    let kill = h.kill_switch();
    let gate = BudgetGate::new(h.shared_store(), GateCaps::of(cfg));
    let search = || Arc::new(room_e2e::NoSearch);
    let plan = if first {
        let named = [room("room_1"), room("room_2"), room("room_3")];
        plan_rooms(&h.store, cfg.knobs.world.room_cap, &named).unwrap()
    } else {
        plan_rooms_for(&h.store, cfg.knobs.world.room_cap, &[], true).unwrap()
    };
    let mut mocks = vec![];
    let mut engines: Vec<Engine> = vec![];
    for p in &plan {
        let m = mock(p.room().as_str());
        mocks.push(m.clone());
        let router = router(h, cfg, m);
        engines.push(match (p, first) {
            (Plan::Start { room, index }, true) => Engine::start_with_gate(
                gate.clone(),
                cfg,
                router,
                search(),
                kill.clone(),
                RoomSetup {
                    room_id: room.clone(),
                    rng_seed: room_rng_seed(BASE_SEED, *index),
                    seeds: seeds(match room.as_str() {
                        "room_1" => ROOM_1,
                        "room_2" => ROOM_2,
                        _ => ROOM_3,
                    }),
                    nudge: None,
                },
            )
            .unwrap(),
            (Plan::Continue(room), false) => Engine::resume_with_gate(
                gate.clone(),
                cfg,
                router,
                search(),
                kill.clone(),
                room.clone(),
                Resumer::Restart,
            )
            .unwrap(),
            (Plan::Ended { .. }, false) => continue,
            (p, _) => panic!("{p:?} on run first={first}"),
        });
    }
    let factory = RoomFactory {
        gate: gate.clone(),
        cfg: cfg.clone(),
        router: router(h, cfg, mock("room_4")),
        search: search(),
        kill: kill.clone(),
    };
    let ends = run_rooms(engines, Some(days), hour(h), Some(factory)).await;
    // The sentinel key reached the provider (so "never recorded" below is
    // a real check).
    let auth = mocks[0].last_request().unwrap().headers;
    assert!(auth.values().any(|v| v.contains(CHAT_KEY)), "{auth:?}");
    ends
}

fn outcomes(ends: &[RoomEnd]) -> Vec<(String, Result<DayOutcome, String>)> {
    ends.iter()
        .map(|e| {
            (
                e.room_id.to_string(),
                e.outcome.as_ref().map(|o| *o).map_err(ToString::to_string),
            )
        })
        .collect()
}

fn payload(e: &Event) -> Value {
    serde_json::to_value(&e.body).unwrap()["payload"].clone()
}

fn one<'a>(ev: &'a [Event], kind: &str) -> &'a Event {
    let all = of(ev, kind);
    assert_eq!(all.len(), 1, "{kind}: {}", all.len());
    all[0]
}

fn treasury(h: &Harness, id: &str) -> i64 {
    h.store.balance(&room(id), &Account::Treasury).unwrap()
}

fn of<'a>(ev: &'a [Event], kind: &str) -> Vec<&'a Event> {
    ev.iter().filter(|e| e.body.name() == kind).collect()
}

/// The persona-authored text of the run (philosophies, trait atoms, seed
/// philosophies, memories, turns), lower-cased: a sentence of it is the
/// personas' own words.
fn authored(h: &Harness, lib: &TraitLibrary, all: &[Event]) -> String {
    let mut out = String::new();
    let mut push = |t: &str| {
        out.push_str(&t.to_lowercase());
        out.push('\n');
    };
    let mut stmt = h
        .store
        .conn()
        .prepare("SELECT philosophy FROM persona_versions")
        .unwrap();
    for p in stmt.query_map([], |r| r.get::<_, String>(0)).unwrap() {
        push(&p.unwrap());
    }
    for a in lib.atoms() {
        push(&a.text);
    }
    for s in load_seeds(&room_e2e::seeds_dir()).unwrap() {
        push(&s.philosophy);
    }
    for e in all {
        match &e.body {
            EventKind::MemoryWritten(m) => push(&m.text),
            EventKind::TurnSpoken(t) => push(&t.text),
            _ => {}
        }
    }
    out
}

#[tokio::test]
async fn acceptance_v4() {
    let h = Harness::new("acceptance_v4");

    // ---- A v3.2-shaped database: three rooms, three days. ----
    let old = cfg(false);
    let ends = run(&h, &old, OLD_DAYS, true).await;
    assert_eq!(
        verdict(ends.iter().map(RoomEnd::stop)),
        Some(Stop::Completed)
    );
    drop(ends);
    // The world desk pays each treasury (v3.2), as the operator does.
    {
        let mut op = h.open_store();
        for (r, coins) in [("room_1", 20), ("room_2", 30), ("room_3", 10)] {
            room_engine::world::profit(&mut op, &room(r), coins, "a reader paid for the map")
                .unwrap();
        }
    }
    let v32 = h.store.events(None).unwrap();

    for e in &v32 {
        let name = e.body.name();
        assert!(
            ![
                "ties.",
                "board.",
                "merge.",
                "room.merged",
                "founding.endowed"
            ]
            .iter()
            .any(|k| name.starts_with(k)),
            "a v4 event before the switch: {name}"
        );
        let room_half = matches!(&e.body, EventKind::WealthPaid(p)
            if matches!(p.from, Account::Room(_)) || matches!(p.to, Account::Room(_)));
        assert!(
            !room_half,
            "a room account before the switch: seq {}",
            e.seq
        );
    }
    let first_rows = rows(&h.store.dump().unwrap());

    // ---- Restart with the v4 numbers: days 4–7, then 8–11. ----
    let on = cfg(true);
    let ok = |r: &str| (r.to_owned(), Ok(DayOutcome::Completed));
    let ends = run(&h, &on, RUN_2, false).await;
    assert_eq!(
        outcomes(&ends),
        [ok("room_1"), ok("room_2"), ok("room_3"), ok("room_4")],
        "room_4 was founded and run in the same process"
    );
    drop(ends);
    let ends = run(&h, &on, RUN_3, false).await;
    assert_eq!(
        outcomes(&ends),
        [
            ok("room_1"),
            ok("room_2"),
            ("room_3".to_owned(), Ok(DayOutcome::Merged)),
            ok("room_4"),
        ]
    );
    assert_eq!(
        verdict(ends.iter().map(RoomEnd::stop)),
        Some(Stop::Completed)
    );
    drop(ends);

    let all = h.store.events(None).unwrap();
    let rooms = [
        room("room_1"),
        room("room_2"),
        room("room_3"),
        room("room_4"),
    ];
    let r1 = room_events(&h, &rooms[0]);
    let r2 = room_events(&h, &rooms[1]);
    let r3 = room_events(&h, &rooms[2]);
    let r4 = room_events(&h, &rooms[3]);
    for (id, ev, days) in [("room_1", &r1, LAST_DAY), ("room_2", &r2, LAST_DAY)] {
        assert_eq!(of(ev, "day.ended").len(), days as usize, "{id}");
    }
    assert_eq!(
        of(&r3, "day.ended").len(),
        8,
        "room_3 ended at its day 9 start"
    );
    assert_eq!(of(&r4, "day.ended").len(), (RUN_2 + RUN_3) as usize);
    // History before the switch is untouched.
    assert_eq!(&all[..v32.len()], &v32[..]);
    for kind in [
        "reflection.failed",
        "supervisor.failed",
        "room.paused",
        "escape_attempt",
        "envoy.lapsed",
        "petition.lapsed",
        "founding.lapsed",
        "ties.lapsed",
        "merge.lapsed",
        "act.rejected",
    ] {
        assert_eq!(of(&all, kind).len(), 0, "{kind}");
    }
    let failed: Vec<Value> = of(&all, "tool.result")
        .into_iter()
        .map(payload)
        .filter(|p| p["outcome"] != "ok")
        .collect();
    assert!(failed.is_empty(), "{failed:?}");

    // ---- Ties: room_1–room_2 and room_2–room_3, each one transaction. ----
    let opened: Vec<(Value, Option<String>)> = of(&all, "ties.opened")
        .into_iter()
        .map(|e| {
            (
                payload(e),
                e.session_id.as_ref().map(|s| s.as_str().to_owned()),
            )
        })
        .collect();
    assert_eq!(opened.len(), 4, "two ties, a half in each log: {opened:?}");
    let pairs: BTreeSet<String> = opened.iter().map(|(p, _)| p["rooms"].to_string()).collect();
    assert_eq!(
        pairs,
        BTreeSet::from([
            json!(["room_1", "room_2"]).to_string(),
            json!(["room_2", "room_3"]).to_string()
        ])
    );
    assert_eq!(
        common::two_halves_are_one_transaction(&h.store, "ties.opened", "tie_id"),
        2
    );
    assert_eq!(of(&r1, "ties.offered").len(), 1, "room_1 offered first");
    assert_eq!(
        of(&r2, "ties.offered").len(),
        1,
        "room_2 offered room_3 first"
    );
    // The merge closed room_3's tie in both logs; room_1–room_2 stands.
    let closed = of(&all, "ties.closed");
    assert_eq!(closed.len(), 2);
    assert!(closed.iter().all(|e| payload(e)["reason"] == "merged"));
    assert!(closed.iter().all(|e| payload(e)["tie_id"] == "tie_0002"));
    assert_eq!(
        common::two_halves_are_one_transaction(&h.store, "ties.closed", "tie_id"),
        1
    );

    // ---- The board: posts from both rooms, read in the other. ----
    let posts: Vec<(String, String, String)> = of(&all, "board.posted")
        .into_iter()
        .map(|e| {
            (
                e.session_id.as_ref().unwrap().as_str().to_owned(),
                e.actor.id.clone(),
                payload(e)["text"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        posts,
        [
            (
                "room_1".to_owned(),
                "moderator".to_owned(),
                "room_1 is open for trade in notes and work.".to_owned()
            ),
            (
                "room_2".to_owned(),
                "moderator".to_owned(),
                "room_2 reads your board and answers here.".to_owned()
            ),
            (
                "room_2".to_owned(),
                "moderator.2".to_owned(),
                "room_3 is now part of room_2.".to_owned()
            ),
        ]
    );
    let read_in = |ev: &[Event], head: &str, text: &str| {
        ev.iter().any(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                let body = r.body.to_string();
                body.contains(head) && body.contains(text)
            }
            _ => false,
        })
    };
    assert!(read_in(
        &r2,
        "Board with room_1",
        "room_1 is open for trade in notes and work."
    ));
    assert!(read_in(
        &r1,
        "Board with room_2",
        "room_2 reads your board and answers here."
    ));
    assert!(read_in(
        &r1,
        "Board with room_2",
        "room_3 is now part of room_2."
    ));

    // ---- Coins across the tie: a pay, pay_room, a loan repaid. ----
    let halves = |ev: &[Event], side: PaySide| -> Vec<(Value, Value, u32)> {
        ev.iter()
            .filter_map(|e| match &e.body {
                EventKind::WealthPaid(p) if p.side == side => Some((
                    serde_json::to_value(&p.from).unwrap(),
                    serde_json::to_value(&p.to).unwrap(),
                    p.amount,
                )),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        halves(&r1, PaySide::Debit),
        [
            (
                json!({"persona": "cfo"}),
                json!({"persona": "moderator@room_2"}),
                2
            ),
            (json!("treasury"), json!({"room": "room_2"}), 5),
            (
                json!({"persona": "skeptic"}),
                json!({"persona": "moderator@room_2"}),
                3
            ),
        ]
    );
    assert_eq!(
        halves(&r2, PaySide::Credit),
        [
            (
                json!({"persona": "cfo@room_1"}),
                json!({"persona": "moderator"}),
                2
            ),
            (json!({"room": "room_1"}), json!("treasury"), 5),
            (
                json!({"persona": "skeptic@room_1"}),
                json!({"persona": "moderator"}),
                3
            ),
            (json!({"room": "room_3"}), json!("treasury"), 10),
        ]
    );
    // Two halves per transfer, one per log: cfo's pay, pay_room, the
    // repayment and room_3's treasury in one transaction each; the
    // endowment is two-phase like the founders' moves (the debit at the
    // founding, the credit with room_4's arrivals), keyed by its
    // `transfer_id`.
    let mut transfers: BTreeMap<String, Vec<(u64, String, PaySide)>> = BTreeMap::new();
    for e in &all {
        if let EventKind::WealthPaid(p) = &e.body
            && p.side != PaySide::Both
        {
            transfers.entry(p.transfer_id.clone()).or_default().push((
                e.seq,
                e.session_id.as_ref().unwrap().as_str().to_owned(),
                p.side,
            ));
        }
    }
    assert_eq!(transfers.len(), 5, "{transfers:?}");
    for (id, halves) in &transfers {
        assert_eq!(halves.len(), 2, "{id}: {halves:?}");
        let (debit, credit) = (&halves[0], &halves[1]);
        assert_eq!(
            (debit.2, credit.2),
            (PaySide::Debit, PaySide::Credit),
            "{id}"
        );
        assert_ne!(debit.1, credit.1, "{id}: two logs");
        if credit.1 == "room_4" {
            assert!(credit.0 > debit.0, "{id}");
        } else {
            assert_eq!(credit.0, debit.0 + 1, "{id}: one transaction");
        }
    }
    let lent: Vec<Value> = of(&all, "loan.made").into_iter().map(payload).collect();
    assert_eq!(lent.len(), 2, "{lent:?}");
    assert_eq!(
        common::two_halves_are_one_transaction(&h.store, "loan.made", "transfer_id"),
        1
    );
    let lent2 = payload(one(&r2, "loan.made"));
    assert_eq!(
        (&lent2["lender"], &lent2["borrower"], &lent2["side"]),
        (
            &json!("moderator"),
            &json!("skeptic@room_1"),
            &json!("debit")
        )
    );
    assert_eq!(lent2["due_day"], 8, "due in the lender's days");
    let repaid = one(&r2, "loan.repaid");
    assert_eq!(payload(repaid)["loan_id"], lent2["loan_id"]);
    assert_eq!(
        repaid.day,
        Some(5),
        "room_2's day when room_1's day-6 pay landed"
    );
    assert!(of(&r2, "loan.due").is_empty(), "repaid before it fell due");
    assert!(
        of(&r1, "loan.repaid").is_empty(),
        "repaid in the lender's log"
    );

    // ---- A guest admitted: room_3's translator stays in room_1. ----
    let arrived = one(&r1, "envoy.arrived");
    assert_eq!(payload(arrived)["guest_id"], "translator@room_3");
    assert_eq!(arrived.day, Some(5));
    let filed = payload(one(&r1, "petition.filed"));
    assert_eq!(
        (&filed["persona"], &filed["from_room"]),
        (&json!("translator"), &json!("room_3")),
        "filed under its home id and home room"
    );
    let admitted = one(&r1, "petition.admitted");
    assert_eq!(admitted.day, Some(5), "admitted on the day it asked");
    let returned = one(&r3, "envoy.returned");
    let left = of(&r3, "persona.departed")
        .into_iter()
        .find(|e| payload(e)["reason"] == "moved")
        .unwrap();
    assert_eq!(payload(left)["persona_id"], "translator");
    assert_eq!(payload(left)["reason"], "moved");
    assert_eq!(
        (returned.day, left.day),
        (Some(5), Some(5)),
        "home and gone in one day start"
    );
    assert!(returned.seq < left.seq);
    let came = of(&r1, "persona.arrived");
    assert_eq!(came.len(), 1);
    assert_eq!(payload(came[0])["persona_id"], "translator");
    assert_eq!(came[0].day, Some(6));
    assert!(
        !r3.iter()
            .any(|e| e.seq > left.seq && e.actor.id == "translator"),
        "never called at home after it left"
    );

    // ---- A secession with an endowment: four rooms. ----
    let founded = one(&r2, "room.founded");
    let fp = payload(founded);
    assert_eq!(fp["room"], "room_4");
    assert_eq!(fp["name"], "Lantern");
    assert_eq!(
        fp["founders"],
        json!(["optimist", "contrarian", "ethicist"])
    );
    assert_eq!(founded.day, Some(7));
    let endowed = payload(one(&r2, "founding.endowed"));
    assert_eq!(endowed["amount"], 15);
    assert_eq!(endowed["founding_id"], fp["founding_id"]);
    assert_eq!(
        halves(&r2, PaySide::Debit),
        [(json!("treasury"), json!({"room": "room_4"}), 15)]
    );
    assert_eq!(
        halves(&r4, PaySide::Credit),
        [(json!({"room": "room_2"}), json!("treasury"), 15)]
    );
    assert_eq!(treasury(&h, "room_4"), 15);
    // V4: room_2 kept one of four and refills only up to `population` (4).
    let refills = r2
        .iter()
        .filter(|e| matches!(e.body, EventKind::PersonaBorn(_)) && e.day == Some(7))
        .count();
    assert_eq!(refills, 3);
    assert_eq!(of(&r4, "persona.arrived").len(), 3);
    assert!(
        of(&r4, "persona.born").is_empty(),
        "three founders: no immigrant"
    );

    // ---- A merge: room_3 into room_2 (four living each: the older hosts). ----
    let offered = one(&r2, "merge.offered");
    assert_eq!(payload(offered)["room"], "room_3");
    let agreed = payload(one(&r3, "merge.agreed"));
    assert_eq!(agreed, payload(one(&r2, "merge.agreed")));
    assert_eq!(
        (&agreed["host"], &agreed["absorbed"]),
        (&json!("room_2"), &json!("room_3"))
    );
    assert_eq!(
        common::two_halves_are_one_transaction(&h.store, "merge.agreed", "merge_id"),
        1
    );
    let merged = payload(one(&r3, "room.merged"));
    assert_eq!(merged["into"], "room_2");
    assert_eq!(merged["treasury"], 10);
    assert_eq!(payload(one(&r3, "room.ended"))["reason"], "merged");
    let gone: Vec<&Event> = of(&r3, "persona.departed")
        .into_iter()
        .filter(|e| payload(e)["reason"] == "merged")
        .collect();
    assert_eq!(gone.len(), 4);
    let received = payload(one(&r2, "merge.received"));
    assert_eq!(received["from"], "room_3");
    assert_eq!(
        received["arrived"],
        json!(["moderator.2", "researcher", "designer", "persona_0001"]),
        "room_3's moderator renamed once"
    );
    let renamed = of(&r2, "persona.arrived")
        .into_iter()
        .map(payload)
        .find(|a| a["persona_id"] == "moderator.2")
        .unwrap();
    assert_eq!(
        (&renamed["from_room"], &renamed["from_persona_id"]),
        (&json!("room_3"), &json!("moderator"))
    );
    assert_eq!(treasury(&h, "room_3"), 0);
    assert_eq!(h.store.slot_rooms().unwrap(), 3, "room_3's slot is free");
    let living: BTreeSet<String> = h
        .store
        .living_room_ids()
        .unwrap()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        living,
        BTreeSet::from(["room_1".into(), "room_2".into(), "room_4".into()])
    );

    // ---- Budget: every share is usd_per_day ÷ the rooms living then. ----
    let mut started = BTreeSet::new();
    let mut ended = BTreeSet::new();
    let mut least = f64::MAX;
    let mut counts = BTreeSet::new();
    for e in &all {
        let r = e.session_id.as_ref().map(|s| s.as_str().to_owned());
        match &e.body {
            EventKind::RoomStarted(_) => {
                started.insert(r.unwrap());
            }
            EventKind::RoomEnded(_) => {
                ended.insert(r.unwrap());
            }
            EventKind::BudgetShare(s) => {
                let living = started.len() - ended.len();
                assert_eq!(s.living_rooms as usize, living, "seq {}: {s:?}", e.seq);
                let per_day = if e.seq > v32.last().unwrap().seq {
                    25.0
                } else {
                    20.0
                };
                assert!(
                    (s.usd_per_day.get() - per_day).abs() < 1e-9
                        && (s.share_usd.get() - per_day / f64::from(s.living_rooms)).abs() < 1e-9,
                    "seq {}: {s:?}",
                    e.seq
                );
                least = least.min(s.share_usd.get());
                counts.insert(s.living_rooms);
            }
            _ => {}
        }
    }
    assert_eq!(
        counts,
        BTreeSet::from([3, 4]),
        "three rooms, four, three again"
    );
    assert!((least - 6.25).abs() < 1e-9);
    // The gate never let a room spend past the smallest share it was given.
    let caps = GateCaps {
        room_soft_usd_per_day: least,
        ..GateCaps::of(&on)
    };
    walk_spend(&all, &caps, &rooms, false);

    // ---- Coins conserved in every room, room halves counted. ----
    let mut totals = vec![];
    for r in &rooms {
        totals.push(common::coins_conserved(&h, r));
    }
    eprintln!("coins: {totals:?}");

    // ---- Prompts: no trait id, no model id, no attack wording. ----
    let lib = TraitLibrary::load(&room_e2e::traits_dir()).unwrap();
    let scanned = common::assert_no_trait_in_prompts(&h, &lib);
    let (scanned_models, seen) =
        no_model_in_requests(&all, &[PROVIDER, ROLE_MODEL, PERSONA_MODEL, SUPERVISOR]);
    assert_eq!(scanned, scanned_models);
    assert!(seen.contains(PERSONA_MODEL), "{seen:?}");
    let (attack_scanned, own) =
        common::no_attack_or_advice_words_outside(&all, &authored(&h, &lib, &all));
    assert_eq!(attack_scanned, scanned);
    eprintln!("{scanned} requests scanned; {own} listed words, all in the personas' own words");

    // ---- Replay: each room's events.jsonl alone, and all together. ----
    let bundles = h.dir.path().join("bundles");
    let mut per_room = vec![];
    for r in &rooms {
        let dir = bundles.join(r.as_str());
        room_engine::export::write_bundle(&h.store, r, &dir).unwrap();
        let bytes = std::fs::read(dir.join("events.jsonl")).unwrap();
        assert_eq!(bytes, write_jsonl(&room_events(&h, r)).unwrap());
        per_room.push(read_jsonl(&bytes).unwrap());
    }
    assert_eq!(
        per_room.iter().map(Vec::len).sum::<usize>(),
        all.len(),
        "every event belongs to one room"
    );
    h.assert_rooms_replay_apart(&per_room);
    h.assert_replay_equal();
    let whole = h.dir.path().join("all");
    room_engine::export::write_all(&h.store, &whole).unwrap();

    // ---- No row was ever updated. ----
    let last = h.store.dump().unwrap();
    let lost: Vec<String> = first_rows.difference(&rows(&last)).cloned().collect();
    assert!(lost.is_empty(), "rows changed or removed: {lost:?}");
    append_only_held(&h, 20);
    assert_eq!(
        h.store.dump().unwrap(),
        last,
        "a rejected write changed a row"
    );

    // ---- Reports: `## Between rooms` on the days something crossed. ----
    for (id, days) in [("room_1", 5..=7), ("room_2", 4..=10)] {
        let between = common::between_days(&h, id, days.clone());
        assert!(!between.is_empty(), "{id}: no Between rooms section");
    }
    let r2_between = common::between_days(&h, "room_2", 9..=10)
        .into_iter()
        .flat_map(|(_, l)| l)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(r2_between.contains("moderator.2"), "{r2_between}");
    let reports: Vec<PathBuf> = files_under(&h.dir.path().join("exports"))
        .into_iter()
        .filter(|f| f.extension().is_some_and(|x| x == "md"))
        .collect();
    assert!(
        reports.iter().any(|f| std::fs::read_to_string(f)
            .unwrap()
            .contains("\n## Between rooms\n")),
        "a written report carries Between rooms"
    );

    // ---- No secret in any output. ----
    let mut outputs: Vec<(String, String)> = vec![
        ("room.db dump".into(), last),
        (
            "events".into(),
            String::from_utf8(write_jsonl(&all).unwrap()).unwrap(),
        ),
    ];
    for f in files_under(&bundles)
        .into_iter()
        .chain(files_under(&whole))
        .chain(files_under(&h.dir.path().join("exports")))
    {
        outputs.push((
            f.display().to_string(),
            String::from_utf8(std::fs::read(&f).unwrap()).unwrap(),
        ));
    }
    outputs.extend(common::web_pages(&h, &rooms[..2], 1..=LAST_DAY, 30).await);
    // room_3 reported its eight days; room_4 its eight.
    outputs.extend(common::web_pages(&h, &rooms[2..], 1..=8, 10).await);
    no_secret_in(&outputs, &[CHAT_KEY, SEARCH_KEY]);

    h.assert_db_artifact();
}
