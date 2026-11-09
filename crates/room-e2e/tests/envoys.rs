//! v3 Task 8 (v3 design §2, §7; plan R9, R10, R21, R22, Review Focus 1,
//! 3, 4): envoys and guests. With `[society] neighbours = true`:
//!
//! - a room votes `propose_act {act: send_envoy, terms: {persona, to_room}}`;
//!   a self-proposal is the envoy's consent, anyone else must call
//!   `accept_envoy {vote_id}`; a pass records `envoy.sent` (home log);
//! - the host's next day start records `envoy.arrived` (host log, at most
//!   one a day): the envoy is a guest there for that host day under the
//!   qualified id `<id>@<home>`, called after the residents with exactly
//!   `GUEST_TOOLS`; its self (philosophy, memories, coins) is read from
//!   home, and what it learns (reflection memories, memory accesses) is
//!   written to the home log;
//! - while away it is not called at home, not reflected, and does not count
//!   among the voters a home vote waits for; the home's next day start
//!   after the host day ended records `envoy.returned`;
//! - a payment between a guest and a resident is two `wealth.paid` halves,
//!   one per log, one `transfer_id`.
//!
//! Every scenario reads its room's mock from `envoys.mock.json`: one
//! section per scenario, one list per room (the guest is keyed
//! `"persona": "cfo@room_1"`), plus `common`.
//!
//! Ways it can fail: a guest call or its memories in the wrong log (replay
//! apart fails); the guest touching the host's `cfo` (balance, whispers,
//! turns); a guest offered a vote; an envoy called at home after its
//! arrival is recorded (overlapping days); a home vote waiting for an away
//! envoy; a second envoy out at once, or two arrivals in one host day; a
//! payment counted twice or lost across rooms.

use std::collections::BTreeMap;
use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::Event;
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{Account, EventKind, PaySide, ToolOutcome};
use room_core::search::BoxFuture;
use room_e2e::Harness;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::{load_seeds, room_rng_seed};
use room_engine::rooms::{RoomEnd, run_rooms};
use room_llm::{
    BudgetGate, CallKey, GateCaps, HttpRequest, HttpResponse, HttpTransport, MockTransport,
    TransportError,
};
use room_tools::tools::GUEST_TOOLS;
use serde_json::{Value, json};

mod common;

const BASE_SEED: u64 = 7;
const ON: &str = "[society]\nwealth = true\nincome = 2\nneighbours = true\n";
const EMBED_PRICE: f64 = 0.02;

fn cfg(rounds: u32, rooms: u32) -> OuterConfig {
    room_e2e::with_seeds(room_e2e::mock_config_caps(
        &format!(
            "[world]\nroom_cap = {rooms}\npopulation = 3\nrounds_per_day = {rounds}\n\
             min_day_seconds = 0\ncost_pressure_usd_per_day = 3.0\n\
             [persona]\nmutation_rate = 0.0\nstagnation_days = 9\n{ON}"
        ),
        75.0,
        12.0,
        5.0,
    ))
}

/// `section.room` of `envoys.mock.json` plus its `common` entries.
fn mock(scenario: &str, room: &str) -> Arc<MockTransport> {
    let path = room_e2e::fixture_path("envoys.mock.json");
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut chat: Vec<Value> = all[scenario][room].as_array().cloned().unwrap_or_default();
    chat.extend(all["common"].as_array().unwrap().iter().cloned());
    let json = json!({ "chat": chat }).to_string();
    Arc::new(
        MockTransport::from_fixture_json(&json)
            .unwrap()
            .requiring_judge(),
    )
}

/// The mock, but every call first yields to the other rooms' tasks: rooms
/// interleave at every model call, as they do with a real provider.
struct Yielding(Arc<MockTransport>);

impl HttpTransport for Yielding {
    fn send<'a>(
        &'a self,
        key: &'a CallKey,
        req: &'a HttpRequest,
    ) -> BoxFuture<'a, Result<HttpResponse, TransportError>> {
        Box::pin(async move {
            tokio::task::yield_now().await;
            self.0.send(key, req).await
        })
    }
}

struct RoomSpec {
    id: &'static str,
    index: u32,
    seeds: &'static [&'static str],
    cfg: OuterConfig,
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

fn start(
    h: &Harness,
    gate: &BudgetGate,
    scenario: &str,
    rooms: &[RoomSpec],
    yielding: bool,
) -> Vec<Engine> {
    let kill = h.kill_switch();
    rooms
        .iter()
        .map(|r| {
            let m = mock(scenario, r.id);
            let router = if yielding {
                let e = r.cfg.embeddings.as_ref().unwrap();
                let prices = format!(
                    r#"{{"models": [{{"provider": "mock", "model": "mock-1",
    "input_per_mtok": 1.0, "cached_per_mtok": 0.1, "output_per_mtok": 5.0, "verified": false}},
    {{"provider": "{p}", "model": "{m}", "input_per_mtok": {EMBED_PRICE:?},
    "cached_per_mtok": {EMBED_PRICE:?}, "output_per_mtok": 0.0, "verified": false}}],
    "search": [{{"provider": "brave", "usd_per_call": 0.005, "verified": false}}]}}"#,
                    p = room_llm::EMBEDDINGS_PROVIDER,
                    m = e.model,
                );
                room_e2e::transport_router_keyed(
                    &r.cfg,
                    Arc::new(Yielding(m)),
                    kill.clone(),
                    &prices,
                    "mock",
                    &room_llm::Secrets::from_lookup(&r.cfg, |_| None),
                )
            } else {
                room_e2e::mock_router_embedded(&r.cfg, m, kill.clone(), EMBED_PRICE)
            };
            Engine::start_with_gate(
                gate.clone(),
                &r.cfg,
                Arc::new(router),
                Arc::new(room_e2e::NoSearch),
                kill.clone(),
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

fn engines(ends: Vec<RoomEnd>) -> Vec<Engine> {
    ends.into_iter().map(|e| e.engine.unwrap()).collect()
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

/// `(day, persona key, user prompt, tool names)` of every turn request.
fn turn_requests(ev: &[Event]) -> Vec<(u32, String, String, Vec<String>)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                let msgs = r.body["messages"].as_array()?;
                let system = msgs.first()?["content"].as_str()?;
                if !system.contains("\nHow the room works:\n") {
                    return None;
                }
                let user = msgs.get(1)?["content"].as_str()?.to_owned();
                let tools = r.body["tools"]
                    .as_array()
                    .map(|ts| {
                        ts.iter()
                            .filter_map(|t| {
                                t["function"]["name"]
                                    .as_str()
                                    .or_else(|| t["name"].as_str())
                                    .map(str::to_owned)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Some((e.day.unwrap_or_default(), e.actor.id.clone(), user, tools))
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
}

fn two(rounds: u32) -> [RoomSpec; 2] {
    [
        RoomSpec {
            id: "room_1",
            index: 1,
            seeds: &["moderator", "cfo", "skeptic"],
            cfg: cfg(rounds, 3),
        },
        RoomSpec {
            id: "room_2",
            index: 2,
            seeds: &["moderator", "cfo", "optimist"],
            cfg: cfg(1, 3),
        },
    ]
}

/// The round trip, run once per test that reads it.
async fn round_trip(name: &str) -> Harness {
    let h = Harness::new(name);
    let rooms = two(1);
    let g = gate(&h, &rooms[0].cfg);
    let ends = run_rooms(
        start(&h, &g, "round_trip", &rooms, false),
        Some(3),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));
    h
}

fn turn_of<'a>(ev: &'a [Event], persona: &str) -> Vec<&'a Event> {
    ev.iter()
        .filter(|e| matches!(&e.body, EventKind::TurnSpoken(t) if t.persona_id.as_str() == persona))
        .collect()
}

#[tokio::test]
async fn envoy_round_trip() {
    let h = round_trip("envoys").await;
    let (r1, r2) = (log(&h, "room_1"), log(&h, "room_2"));

    // Day 2 in room_1: the self-proposed vote passes and the envoy is sent.
    let sent = of_kind(&r1, "envoy.sent");
    assert_eq!(sent.len(), 1);
    let s = payload(sent[0]);
    assert_eq!(s["persona"], "cfo");
    assert_eq!(s["to_room"], "room_2");
    assert_eq!(sent[0].day, Some(2));
    let envoy_id = s["envoy_id"].as_str().unwrap().to_owned();
    assert!(
        of_kind(&r1, "envoy.agreed").is_empty(),
        "a self-proposal is consent"
    );
    assert!(
        of_kind(&r1, "envoy.arrived").is_empty(),
        "the arrival is the host's"
    );

    // room_2's day 2 start: the arrival, under the qualified id.
    let arrived = of_kind(&r2, "envoy.arrived");
    assert_eq!(arrived.len(), 1);
    let a = payload(arrived[0]);
    assert_eq!(a["envoy_id"], envoy_id.as_str());
    assert_eq!(a["guest_id"], "cfo@room_1");
    assert_eq!(a["persona"], "cfo");
    assert_eq!(a["from_room"], "room_1");
    assert_eq!(a["day"], 2);
    assert_eq!(arrived[0].day, Some(2));
    let started2 = r2
        .iter()
        .find(|e| matches!(&e.body, EventKind::DayStarted(s) if s.day == 2))
        .unwrap();
    assert_eq!(arrived[0].caused_by.as_ref(), Some(&started2.id));
    for kind in ["envoy.sent", "envoy.returned"] {
        assert!(of_kind(&r2, kind).is_empty(), "{kind} in room_2's log");
    }

    // room_2's residents see the envoy line on day 2, as a fact.
    let line = "CFO, an envoy from room_1, is here today.";
    let reqs = turn_requests(&r2);
    let residents_day2: Vec<&(u32, String, String, Vec<String>)> = reqs
        .iter()
        .filter(|(d, who, _, _)| *d == 2 && !who.contains('@'))
        .collect();
    assert_eq!(residents_day2.len(), 3);
    assert!(residents_day2.iter().all(|(_, _, u, _)| u.contains(line)));
    assert!(
        reqs.iter()
            .filter(|(d, _, _, _)| *d != 2)
            .all(|(_, _, u, _)| !u.contains("an envoy from")),
        "only while it is here"
    );

    // The guest is called after the residents, and speaks.
    let requested: Vec<String> = r2
        .iter()
        .filter(|e| e.day == Some(2))
        .filter_map(|e| match &e.body {
            EventKind::TurnRequested(t) => Some(t.persona_id.to_string()),
            _ => None,
        })
        .collect();
    let mut seats: Vec<String> = h
        .store
        .living_personas(&RoomId::new("room_2"))
        .unwrap()
        .into_iter()
        .map(|p| p.persona_id.to_string())
        .collect();
    seats.push("cfo@room_1".to_owned());
    assert_eq!(requested, seats, "residents in seat order, then the guest");
    let spoken = turn_of(&r2, "cfo@room_1");
    assert_eq!(spoken.len(), 1);
    let EventKind::TurnSpoken(t) = &spoken[0].body else {
        unreachable!()
    };
    assert_eq!(t.text, "Greetings from room_1.");
    assert_eq!(spoken[0].actor.id, "cfo@room_1");
    // It whispered room_2's own cfo, and noted the commons.
    let whispers: Vec<Value> = of_kind(&r2, "whisper.sent")
        .iter()
        .map(|e| payload(e))
        .collect();
    assert_eq!(whispers.len(), 1);
    assert_eq!(whispers[0]["from"], "cfo@room_1");
    assert_eq!(whispers[0]["to"], "cfo");
    let notes: Vec<Value> = of_kind(&r2, "commons.noted")
        .iter()
        .map(|e| payload(e))
        .collect();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0]["persona"], "cfo@room_1");

    // It paid room_2's moderator 3: a debit half at home, a credit half here.
    let paid1: Vec<&Event> = of_kind(&r1, "wealth.paid");
    let paid2: Vec<&Event> = of_kind(&r2, "wealth.paid");
    assert_eq!(paid1.len(), 1);
    assert_eq!(paid2.len(), 1);
    let EventKind::WealthPaid(debit) = &paid1[0].body else {
        unreachable!()
    };
    let EventKind::WealthPaid(credit) = &paid2[0].body else {
        unreachable!()
    };
    assert_eq!(debit.side, PaySide::Debit);
    assert_eq!(credit.side, PaySide::Credit);
    assert_eq!(debit.transfer_id, credit.transfer_id);
    assert_eq!((debit.amount, credit.amount), (3, 3));
    assert_eq!(debit.from, Account::Persona(PersonaId::new("cfo")));
    assert_eq!(
        debit.to,
        Account::Persona(PersonaId::new("moderator@room_2"))
    );
    assert_eq!(credit.from, Account::Persona(PersonaId::new("cfo@room_1")));
    assert_eq!(credit.to, Account::Persona(PersonaId::new("moderator")));

    // room_2's reflection writes the guest's memory into room_1's log.
    let guest_memory = "In room_2 I met their own CFO";
    let written: Vec<&Event> = of_kind(&r1, "memory.written")
        .into_iter()
        .filter(|e| {
            payload(e)["text"]
                .as_str()
                .unwrap()
                .starts_with(guest_memory)
        })
        .collect();
    assert_eq!(written.len(), 1);
    assert_eq!(payload(written[0])["persona_id"], "cfo");
    assert!(
        of_kind(&r2, "memory.written")
            .iter()
            .all(|e| !payload(e)["text"]
                .as_str()
                .unwrap()
                .starts_with(guest_memory)),
        "never in the host's log"
    );
    // Its relationship memory names the host's moderator as room_1 names it.
    let about: Vec<Value> = of_kind(&r1, "memory.written")
        .iter()
        .map(|e| payload(e))
        .filter(|p| p["text"] == "Their moderator made me welcome.")
        .collect();
    assert_eq!(about.len(), 1);
    assert_eq!(about[0]["about_persona_id"], "moderator@room_2");
    // The guest was reflected in room_2, after the residents.
    let reflected: Vec<String> = of_kind(&r2, "model.request")
        .iter()
        .filter(|e| e.day == Some(2))
        .filter(|e| {
            serde_json::to_string(&payload(e))
                .unwrap()
                .contains("it is time to reflect")
        })
        .map(|e| e.actor.id.clone())
        .collect();
    assert_eq!(reflected.last().map(String::as_str), Some("cfo@room_1"));
    assert_eq!(reflected.len(), 4);

    // room_1's next day start: home again.
    let returned = of_kind(&r1, "envoy.returned");
    assert_eq!(returned.len(), 1);
    let ret = payload(returned[0]);
    assert_eq!(ret["envoy_id"], envoy_id.as_str());
    assert_eq!(ret["host"], "room_2");
    assert_eq!(ret["host_day"], 2);
    assert_eq!(returned[0].day, Some(3));
    // ...and cfo's room_1 prompt retrieves what it remembers of room_2.
    let p1 = turn_requests(&r1);
    assert!(
        p1.iter()
            .any(|(d, who, u, _)| *d == 3 && who == "cfo" && u.contains(guest_memory)),
        "cfo remembers room_2 at home"
    );
    replay_all(&h, &["room_1", "room_2"]);
    h.assert_db_artifact();
}

#[tokio::test]
async fn guest_with_host_name_is_distinct() {
    let h = round_trip("envoys_distinct").await;
    let r2 = log(&h, "room_2");
    let room2 = RoomId::new("room_2");
    // room_2's cfo: three turns of its own, none of the guest's.
    assert_eq!(turn_of(&r2, "cfo").len(), 3);
    assert_eq!(turn_of(&r2, "cfo@room_1").len(), 1);
    for e in turn_of(&r2, "cfo") {
        assert_eq!(e.actor.id, "cfo");
    }
    // Its balance moved only by its own ledger rows (seed and income).
    let kinds: Vec<String> = h
        .store
        .ledger_rows(&room2, None)
        .unwrap()
        .into_iter()
        .filter(|r| r.account == "p:cfo")
        .map(|r| r.kind)
        .collect();
    assert!(kinds.iter().all(|k| k == "wealth.minted"), "{kinds:?}");
    // The guest holds no account here: the credit half credits only.
    let rows = h.store.ledger_rows(&room2, None).unwrap();
    assert!(rows.iter().all(|r| !r.account.contains('@')));
    let credit: Vec<(String, i64)> = rows
        .iter()
        .filter(|r| r.kind == "wealth.paid")
        .map(|r| (r.account.clone(), r.delta))
        .collect();
    assert_eq!(credit, [("p:moderator".to_owned(), 3)]);
    // Its whispers: the one the guest sent it; none sent as it.
    let whispers: Vec<Value> = of_kind(&r2, "whisper.sent")
        .iter()
        .map(|e| payload(e))
        .collect();
    assert!(whispers.iter().all(|w| w["from"] != "cfo"));
    // The transcript shows both: room_2's reflection prompts list each.
    let reflect_user: Vec<String> = of_kind(&r2, "model.request")
        .iter()
        .filter(|e| e.day == Some(2))
        .filter_map(|e| {
            let p = payload(e);
            let sys = p["body"]["messages"][0]["content"].as_str()?.to_owned();
            sys.contains("it is time to reflect").then(|| {
                p["body"]["messages"][1]["content"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
        })
        .collect();
    assert!(!reflect_user.is_empty());
    for u in &reflect_user {
        assert!(u.contains(", cfo: "), "{u}");
        assert!(u.contains(", cfo@room_1: Greetings from room_1."), "{u}");
    }
    // room_1's cfo kept its own coins: the debit half only.
    let room1 = RoomId::new("room_1");
    let paid: Vec<String> = h
        .store
        .ledger_rows(&room1, None)
        .unwrap()
        .into_iter()
        .filter(|r| r.account == "p:cfo" && r.kind == "wealth.paid")
        .map(|r| r.delta.to_string())
        .collect();
    assert_eq!(paid, ["-3"]);
    replay_all(&h, &["room_1", "room_2"]);
}

#[tokio::test]
async fn guest_cannot_vote() {
    let h = round_trip("envoys_vote").await;
    let r2 = log(&h, "room_2");
    // The guest's request offers exactly the guest tools.
    let guest: Vec<(u32, String, String, Vec<String>)> = turn_requests(&r2)
        .into_iter()
        .filter(|(_, who, _, _)| who == "cfo@room_1")
        .collect();
    assert_eq!(guest.len(), 1);
    let want: Vec<String> = GUEST_TOOLS.iter().map(|t| (*t).to_owned()).collect();
    assert_eq!(guest[0].3, want);
    // v3 Task 8 fix round 1: its open votes are facts, no call to vote.
    let prompt = &guest[0].2;
    assert!(
        prompt.contains("Open votes in this room (its residents vote):\n- vote_0002: "),
        "{prompt}"
    );
    for words in ["call vote", "abstaining", "You have not voted"] {
        assert!(!prompt.contains(words), "{words}: {prompt}");
    }
    // Its vote is denied by the gateway, recorded as for any persona.
    let denied = r2.iter().find(|e| {
        matches!(&e.body, EventKind::ToolResult(r) if r.tool == "vote"
            && r.outcome == ToolOutcome::Denied)
    });
    let denied = denied.expect("the guest's vote is denied");
    let called = r2
        .iter()
        .find(|e| Some(&e.id) == denied.caused_by.as_ref())
        .unwrap();
    assert_eq!(called.actor.id, "cfo@room_1");
    assert!(
        of_kind(&r2, "escape_attempt")
            .iter()
            .any(|e| payload(e)["tool"] == "vote"),
        "recorded as an unknown tool"
    );
    // room_2's open vote closes without it: three residents, no ballot of
    // the guest.
    let cast: Vec<Value> = of_kind(&r2, "vote.cast")
        .iter()
        .map(|e| payload(e))
        .collect();
    assert!(cast.iter().all(|c| c["voter"] != "cfo@room_1"));
    let closed: Vec<Value> = of_kind(&r2, "vote.closed")
        .iter()
        .map(|e| payload(e))
        .collect();
    assert_eq!(closed.len(), 1);
    let c = &closed[0];
    assert_eq!(c["vote_id"], "vote_0002");
    let total =
        c["yes"].as_u64().unwrap() + c["no"].as_u64().unwrap() + c["abstain"].as_u64().unwrap();
    assert_eq!(total, 3);
}

#[tokio::test]
async fn envoy_not_called_at_home_after_arrival() {
    let h = Harness::new("envoys_overlap");
    let rooms = two(2);
    let g = gate(&h, &rooms[0].cfg);
    let mut all = start(&h, &g, "overlap", &rooms, true);
    let room2 = all.pop().unwrap();
    let room1 = all.pop().unwrap();
    // room_1 alone: day 1 sends cfo (self-proposed, passed after beat 2).
    let ends = run_rooms(vec![room1], Some(1), common::hour(&h), None).await;
    completed(&ends);
    let mut es = engines(ends);
    assert_eq!(of_kind(&log(&h, "room_1"), "envoy.sent").len(), 1);
    // Both at once: room_1's day 2 is in flight when room_2's day 1 start
    // records the arrival (every model call yields to the other room).
    es.push(room2);
    let ends = run_rooms(es, Some(1), common::hour(&h), None).await;
    completed(&ends);
    let es = engines(ends);
    // One more day each: room_1's day 3 start brings cfo home.
    let ends = run_rooms(es, Some(1), common::hour(&h), None).await;
    completed(&ends);
    drop((ends, g));

    let (r1, r2) = (log(&h, "room_1"), log(&h, "room_2"));
    let arrived = of_kind(&r2, "envoy.arrived");
    assert_eq!(arrived.len(), 1);
    let returned = of_kind(&r1, "envoy.returned");
    assert_eq!(returned.len(), 1);
    let (from, to) = (arrived[0].seq, returned[0].seq);
    assert!(from < to);
    let requested: Vec<(u64, String, Option<u32>)> = r1
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::TurnRequested(t) => Some((e.seq, t.persona_id.to_string(), e.day)),
            _ => None,
        })
        .collect();
    // The days overlapped: room_1 asked someone of day 2 after the arrival.
    assert!(
        requested
            .iter()
            .any(|(seq, _, d)| *seq > from && *seq < to && *d == Some(2)),
        "room_1's day 2 was in flight at the arrival: {requested:?}"
    );
    assert!(
        requested
            .iter()
            .any(|(seq, _, d)| *seq < from && *d == Some(2)),
        "room_1's day 2 had begun before the arrival"
    );
    // ...and never cfo, until it was home.
    let away: Vec<&(u64, String, Option<u32>)> = requested
        .iter()
        .filter(|(seq, who, _)| who == "cfo" && *seq > from && *seq < to)
        .collect();
    assert!(away.is_empty(), "cfo called at home while away: {away:?}");
    assert!(
        requested
            .iter()
            .any(|(seq, who, _)| who == "cfo" && *seq > to),
        "cfo is called again once home"
    );
    // The home prompt says where it is.
    let line = "CFO is away as an envoy to room_2.";
    assert!(
        turn_requests(&r1)
            .iter()
            .any(|(d, who, u, _)| *d == 2 && who == "skeptic" && u.contains(line)),
        "room_1 is told"
    );
    // room_1's vote of day 2 closes without the away envoy.
    let closed: Vec<Value> = of_kind(&r1, "vote.closed")
        .iter()
        .map(|e| payload(e))
        .filter(|c| c["vote_id"] == "vote_0002")
        .collect();
    assert_eq!(closed.len(), 1);
    assert_eq!(
        (
            closed[0]["yes"].as_u64(),
            closed[0]["no"].as_u64(),
            closed[0]["abstain"].as_u64()
        ),
        (Some(2), Some(0), Some(0)),
        "two present voters"
    );
    // No reflection, no vitality for it at home on day 2.
    let vit: Vec<Value> = of_kind(&r1, "vitality.computed")
        .iter()
        .filter(|e| e.day == Some(2))
        .map(|e| payload(e))
        .collect();
    assert!(vit.iter().all(|v| v["persona_id"] != "cfo"), "{vit:?}");
    replay_all(&h, &["room_1", "room_2"]);
}

#[tokio::test]
async fn envoy_needs_consent() {
    let h = Harness::new("envoys_consent");
    let rooms = two(3);
    let g = gate(&h, &rooms[0].cfg);
    let ends = run_rooms(
        start(&h, &g, "consent", &rooms, false),
        Some(4),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));
    let r1 = log(&h, "room_1");
    // The vote naming skeptic passed on day 1; skeptic never accepted.
    let passed: Vec<&Event> = of_kind(&r1, "act.passed")
        .into_iter()
        .filter(|e| payload(e)["vote_id"] == "vote_0001")
        .collect();
    assert_eq!(passed.len(), 1);
    assert_eq!(passed[0].day, Some(1));
    let lapsed = of_kind(&r1, "envoy.lapsed");
    assert_eq!(lapsed.len(), 1);
    let l = payload(lapsed[0]);
    assert_eq!(l["vote_id"], "vote_0001");
    assert_eq!(l["persona"], "skeptic");
    assert_eq!(lapsed[0].day, Some(3), "two days after it passed");
    // v3.1 Task 5: skeptic read the offer in every turn of day 2, and not
    // once it lapsed.
    let day2 = turn_prompts_on(&r1, "skeptic", 2);
    assert!(!day2.is_empty());
    for p in &day2 {
        assert!(p.contains(OFFER), "{p}");
    }
    for p in turn_prompts_on(&r1, "skeptic", 3) {
        assert!(!p.contains("vote vote_0001)"), "{p}");
    }
    // Day 3: skeptic sends itself after all (its own proposal is its
    // consent); cfo's proposal that beat is refused (another envoy vote is
    // open), and so is its next once skeptic is out.
    let sent: Vec<Value> = of_kind(&r1, "envoy.sent")
        .iter()
        .map(|e| payload(e))
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["persona"], "skeptic");
    assert_eq!(sent[0]["vote_id"], "vote_0002");
    let refusals: Vec<(Option<u32>, Option<u32>, String)> = r1
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r)
                if r.tool == "propose_act" && r.outcome == ToolOutcome::Failed =>
            {
                Some((e.day, e.round, r.result["message"].as_str()?.to_owned()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(refusals.len(), 2, "{refusals:?}");
    assert_eq!((refusals[0].0, refusals[0].1), (Some(3), Some(1)));
    assert!(
        refusals[0].2.contains("envoy vote is open"),
        "{}",
        refusals[0].2
    );
    assert_eq!((refusals[1].0, refusals[1].1), (Some(3), Some(3)));
    assert!(refusals[1].2.contains("is out"), "{}", refusals[1].2);
    // The one arrival in room_2 is skeptic's, by vote_0002.
    let arrived: Vec<Value> = of_kind(&log(&h, "room_2"), "envoy.arrived")
        .iter()
        .map(|e| payload(e))
        .collect();
    assert_eq!(arrived.len(), 1);
    assert_eq!(arrived[0]["guest_id"], "skeptic@room_1");
    assert_eq!(arrived[0]["envoy_id"], sent[0]["envoy_id"]);
    replay_all(&h, &["room_1", "room_2"]);
}

#[tokio::test]
async fn one_envoy_per_host_day() {
    let h = Harness::new("envoys_per_day");
    let rooms = [
        RoomSpec {
            id: "room_1",
            index: 1,
            seeds: &["moderator", "cfo", "skeptic"],
            cfg: cfg(1, 3),
        },
        RoomSpec {
            id: "room_2",
            index: 2,
            seeds: &["moderator", "cfo", "optimist"],
            cfg: cfg(1, 3),
        },
        RoomSpec {
            id: "room_3",
            index: 3,
            seeds: &["moderator", "futurist", "ethicist"],
            cfg: cfg(1, 3),
        },
    ];
    let g = gate(&h, &rooms[0].cfg);
    let ends = run_rooms(
        start(&h, &g, "per_day", &rooms, false),
        Some(4),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));
    // Both sent on day 2; room_1's (the older) arrives on room_3's day 2,
    // room_2's on its day 3.
    for r in ["room_1", "room_2"] {
        let ev = log(&h, r);
        let sent = of_kind(&ev, "envoy.sent");
        assert_eq!(sent.len(), 1, "{r}");
        assert_eq!(sent[0].day, Some(2), "{r}");
    }
    let arrived: Vec<(String, u64)> = of_kind(&log(&h, "room_3"), "envoy.arrived")
        .iter()
        .map(|e| {
            let p = payload(e);
            (
                p["guest_id"].as_str().unwrap().to_owned(),
                p["day"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        arrived,
        [("cfo@room_1".to_owned(), 2), ("cfo@room_2".to_owned(), 3)]
    );
    // Each came home after its host day.
    let mut home: BTreeMap<String, u64> = BTreeMap::new();
    for r in ["room_1", "room_2"] {
        for e in of_kind(&log(&h, r), "envoy.returned") {
            home.insert(r.to_owned(), payload(e)["host_day"].as_u64().unwrap());
        }
    }
    assert_eq!(
        home,
        BTreeMap::from([("room_1".to_owned(), 2), ("room_2".to_owned(), 3)])
    );
    replay_all(&h, &["room_1", "room_2", "room_3"]);
}

// v3 Task 8 fix round 1: consent by accept_envoy. (a) the named persona
// agrees while the vote is open, then it passes: `envoy.agreed`, then
// `envoy.sent` caused by the `act.passed`; (b) it passes first and waits
// (no rejection, no second outcome while it waits), then the persona
// agrees: `envoy.agreed` and `envoy.sent` caused by it, together. Either
// way the one sent is the consenting persona, not the proposer.
async fn agree(name: &str, scenario: &str) -> (Harness, Vec<Event>) {
    let h = Harness::new(name);
    let rooms = two(2);
    let g = gate(&h, &rooms[0].cfg);
    let ends = run_rooms(
        start(&h, &g, scenario, &rooms, false),
        Some(2),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    drop((ends, g));
    let r1 = log(&h, "room_1");
    (h, r1)
}

// v3.1 Task 5
/// The user messages of `who`'s turn calls on `day`, in order.
fn turn_prompts_on(log: &[Event], who: &str, day: u32) -> Vec<String> {
    log.iter()
        .filter(|e| e.actor.id == who && e.day == Some(day) && e.turn_id.is_some())
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) if r.purpose == room_core::kinds::ModelPurpose::Chat => {
                r.body["messages"][1]["content"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .collect()
}

// v3.1 Task 5
const OFFER: &str = "The room voted to send you as an envoy to room_2 (vote vote_0001). It \
                     happens only if you call accept_envoy with that vote by the end of day 2; \
                     otherwise it lapses.";

fn proposer_of(r1: &[Event], vote: &str) -> String {
    of_kind(r1, "act.proposed")
        .into_iter()
        .find(|e| payload(e)["vote_id"] == vote)
        .map(|e| e.actor.id.clone())
        .unwrap()
}

#[tokio::test]
async fn accept_envoy_while_open_then_sent_on_pass() {
    let (h, r1) = agree("envoys_agree_open", "agree_open").await;
    let agreed = of_kind(&r1, "envoy.agreed");
    assert_eq!(agreed.len(), 1);
    assert_eq!(payload(agreed[0])["persona"], "skeptic");
    // v3.1 Task 5: while the vote is open, skeptic reads what it names.
    let named = turn_prompts_on(&r1, "skeptic", 1).into_iter().any(|p| {
        p.contains(
            "A vote is open on sending you as an envoy to room_2 (vote vote_0001). If it \
                 passes, it happens only if you call accept_envoy with that vote, before it \
                 passes or by the end of the day after; otherwise it lapses.",
        )
    });
    assert!(named, "{:?}", turn_prompts_on(&r1, "skeptic", 1));
    assert_eq!(agreed[0].actor.id, "skeptic");
    let passed = of_kind(&r1, "act.passed");
    assert_eq!(passed.len(), 1);
    let sent = of_kind(&r1, "envoy.sent");
    assert_eq!(sent.len(), 1);
    assert!(agreed[0].seq < passed[0].seq && passed[0].seq < sent[0].seq);
    assert_eq!(sent[0].caused_by.as_ref(), Some(&passed[0].id));
    assert_eq!(payload(sent[0])["persona"], "skeptic");
    assert_eq!(proposer_of(&r1, "vote_0001"), "moderator");
    let ok = r1.iter().any(|e| {
        matches!(&e.body, EventKind::ToolResult(r) if r.tool == "accept_envoy"
            && r.outcome == ToolOutcome::Ok)
    });
    assert!(ok);
    let arrived: Vec<Value> = of_kind(&log(&h, "room_2"), "envoy.arrived")
        .iter()
        .map(|e| payload(e))
        .collect();
    assert_eq!(arrived.len(), 1);
    assert_eq!(arrived[0]["guest_id"], "skeptic@room_1");
    replay_all(&h, &["room_1", "room_2"]);
}

#[tokio::test]
async fn accept_envoy_after_pass_sends_at_once() {
    let (h, r1) = agree("envoys_agree_late", "agree_late").await;
    let passed = of_kind(&r1, "act.passed");
    assert_eq!(passed.len(), 1);
    assert_eq!(passed[0].day, Some(1));
    // Waiting for consent is not an outcome to redo: no rejection.
    assert!(of_kind(&r1, "act.rejected").is_empty());
    let agreed = of_kind(&r1, "envoy.agreed");
    let sent = of_kind(&r1, "envoy.sent");
    assert_eq!((agreed.len(), sent.len()), (1, 1));
    assert_eq!(agreed[0].day, Some(2));
    assert_eq!(sent[0].caused_by.as_ref(), Some(&agreed[0].id));
    assert_eq!(sent[0].seq, agreed[0].seq + 1, "one transaction");
    assert_eq!(payload(sent[0])["persona"], "skeptic");
    assert_eq!(proposer_of(&r1, "vote_0001"), "moderator");
    assert!(of_kind(&r1, "envoy.lapsed").is_empty());
    // v3.1 Task 5: until it accepts, skeptic reads the offer every turn;
    // nobody else does.
    let day2 = turn_prompts_on(&r1, "skeptic", 2);
    assert!(!day2.is_empty());
    assert!(day2[0].contains(OFFER), "{}", day2[0]);
    for other in ["moderator", "cfo"] {
        for p in turn_prompts_on(&r1, other, 2) {
            assert!(!p.contains("send you as an envoy"), "{other}: {p}");
        }
    }
    replay_all(&h, &["room_1", "room_2"]);
}

// v3 Task 8 fix round 1 (R10): a resident admitted elsewhere while away as
// an envoy leaves once it is home, not while away. The host's records of
// the visit are written by the test as room_2's log would hold them (its
// day 2 not over), so room_1's day 2 start finds skeptic away.
#[tokio::test]
async fn admitted_envoy_departs_once_home() {
    let mut h = Harness::new("envoys_away_petition");
    let rooms = [
        RoomSpec {
            id: "room_1",
            index: 1,
            seeds: &["moderator", "cfo", "skeptic"],
            cfg: cfg(1, 3),
        },
        RoomSpec {
            id: "room_2",
            index: 2,
            seeds: &["moderator", "cfo", "optimist"],
            cfg: cfg(2, 3),
        },
    ];
    let g = gate(&h, &rooms[0].cfg);
    let ends = run_rooms(
        start(&h, &g, "away_petition", &rooms, false),
        Some(1),
        common::hour(&h),
        None,
    )
    .await;
    completed(&ends);
    let mut es = engines(ends);
    let room2 = es.pop().unwrap();
    let room1 = es.pop().unwrap();
    assert_eq!(of_kind(&log(&h, "room_2"), "petition.admitted").len(), 1);
    // skeptic is out as an envoy: sent by room_1, arrived in room_2's day 2.
    {
        let store = &mut h.store;
        let sent = store
            .new_event(
                room_core::event::Actor::system("envoys"),
                EventKind::EnvoySent(room_core::kinds::EnvoySent {
                    envoy_id: "envoy_0001".into(),
                    vote_id: room_core::id::VoteId::new("vote_0009"),
                    persona: PersonaId::new("skeptic"),
                    to_room: RoomId::new("room_2"),
                }),
            )
            .session(SessionId::new("room_1"))
            .day(1);
        store.append(sent).unwrap();
        let arrived = store
            .new_event(
                room_core::event::Actor::system("envoys"),
                EventKind::EnvoyArrived(room_core::kinds::EnvoyArrived {
                    envoy_id: "envoy_0001".into(),
                    persona: PersonaId::new("skeptic"),
                    guest_id: PersonaId::new("skeptic@room_1"),
                    name: "Skeptic".into(),
                    from_room: RoomId::new("room_1"),
                    day: 2,
                }),
            )
            .session(SessionId::new("room_2"))
            .day(2);
        store.append(arrived).unwrap();
    }
    // room_1's day 2: skeptic is away, so it does not leave yet.
    let ends = run_rooms(vec![room1], Some(1), common::hour(&h), None).await;
    completed(&ends);
    let room1 = engines(ends).pop().unwrap();
    assert!(of_kind(&log(&h, "room_1"), "persona.departed").is_empty());
    // room_2's day 2 ends; room_1's day 3 brings skeptic home, then it leaves.
    let ends = run_rooms(vec![room2], Some(1), common::hour(&h), None).await;
    completed(&ends);
    let ends = run_rooms(vec![room1], Some(1), common::hour(&h), None).await;
    completed(&ends);
    drop((ends, g));
    let r1 = log(&h, "room_1");
    let returned = of_kind(&r1, "envoy.returned");
    let departed = of_kind(&r1, "persona.departed");
    assert_eq!((returned.len(), departed.len()), (1, 1));
    assert_eq!(departed[0].day, Some(3));
    assert_eq!(payload(departed[0])["persona_id"], "skeptic");
    assert!(returned[0].seq < departed[0].seq);
}
