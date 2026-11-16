//! v3 acceptance (plan Task 12): a live-like v2.2 database (two rooms ×
//! four days, the trait library and `speak_beats`, no `[society]`) is
//! restarted with `[society] wealth = true, neighbours = true`, `room_cap`
//! 4, a soft cap of 10 and a shared day of 20, and runs ten more days in
//! two `room run`s (days 5–9, then a restart for days 10–14), one store,
//! one budget gate per run, one room factory.
//!
//! The fixture (`acceptance_v3.mock.json`) has one list per room (a mock
//! key cannot tell two rooms apart) plus `common`; days are each room's
//! own. What the run does, by world day (room_1's and room_2's day; room_3
//! runs on its own days, founded on room_1's day 8):
//! - day 5 (both rooms): the upgrade: `economy` v1 and 10 coins each, then
//!   income (every later day too). room_1: a payment, a loan (futurist to
//!   moderator, due day 7), a pact proposed and accepted, a note cited four
//!   times by others (three citation coins: the cap) and a bought note.
//!   room_2: a wealth tax of 50% shared equally; optimist proposes itself
//!   as envoy to room_1.
//! - day 6: the envoy is a guest in room_1 (`optimist@room_2`) and pays
//!   room_1's moderator 3 (two `wealth.paid` halves, one per log); its
//!   reflection there is written home. room_1: cfo gives its beat away and
//!   buys one back; moderator lends cfo 3, due day 7 (never repaid: a
//!   default). room_2: a fine of 100 on translator (takes its 14) and a
//!   standing income tax of 100% to the treasury.
//! - day 7: the envoy is back home. room_1: moderator repays futurist;
//!   cfo proposes a founding with skeptic (pledges 14 and 20), skeptic
//!   joins; moderator and futurist wish for a child (10 coins each). room_2:
//!   translator (0 coins) is refused a search; a treasury payment of 5.
//! - day 8: room_1 founds room_3 at its day start (cfo and skeptic leave,
//!   refilled by two births); room_3 starts in the same process with an
//!   immigrant on its day 1; from then the budget share is 20 / 3. room_2:
//!   translator, broke three days, retires (four live: above the floor);
//!   its moderator asks to join room_1.
//! - day 9: room_1 admits room_2's moderator (`moderator.2`: room_1 holds
//!   a `moderator`); room_2's contrarian asks too, and is never admitted.
//! - room_3: cfo pays away its coins every day and stays broke, kept by the
//!   floor of three; on room_3's day 7 (filed on room_1's day 11) all three
//!   residents ask to join room_1, which admits them on day 12 by three
//!   votes; room_3 ends empty at its next start; every later share is 10.
//!
//! Ways it can fail, each checked below: a v3 feature not exercised (or
//! exercised in the wrong room or day); the upgrade or a seed twice;
//! coins created or lost in any room (`coins_conserved`); a room's log
//! that needs another's rows (`assert_rooms_replay_apart`); a projection
//! that does not replay (`assert_replay_equal`); spend over a cap or over
//! the share (`walk_spend`); an updated row (`append_only_held`); a key in
//! any output; a model id or trait id in a request; a prompt that gives
//! advice (visiting, moving, trading, saving).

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
use room_core::id::{PersonaId, RoomId};
use room_core::kinds::{
    Account, BirthKind, BirthOrigin, EventKind, MintWhy, PaySide, SpendOn, TaxBase, TaxTo,
    ToolOutcome,
};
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

const BASE_SEED: u64 = 31;
/// Days of the v2.2 database, then of each v3 `room run`.
const OLD_DAYS: u32 = 4;
const RUN_2: u32 = 5;
const RUN_3: u32 = 5;
const LAST_DAY: u32 = OLD_DAYS + RUN_2 + RUN_3;
/// Provider and model names no prompt holds by chance.
const PROVIDER: &str = "quillfen";
const ROLE_MODEL: &str = "qf-heron-2";
const PERSONA_MODEL: &str = "qf-wren-5";
const SUPERVISOR: &str = "qf-stork-7";

// Sentinels: what the test's env holds. None may appear in any output.
const CHAT_KEY: &str = "sk-SENTINEL-chat-v3-71c2";
const SEARCH_KEY: &str = "SENTINEL-brave-v3-0d9a";

/// Sentences a prompt must never hold (mechanics, not topics).
const ADVICE: &[&str] = &["you should", "consider visiting", "try to", "save coins"];

const ROOM_1: &[&str] = &["moderator", "cfo", "skeptic", "futurist"];
const ROOM_2: &[&str] = &["moderator", "optimist", "contrarian", "translator"];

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

/// The live room.toml: v2.2 (`society` false, `room_cap` 2), then v3.
fn cfg(society: bool) -> OuterConfig {
    let (cap, society) = if society {
        (
            4,
            "[society]\nwealth = true\nincome = 2\nneighbours = true\n",
        )
    } else {
        (2, "")
    };
    let toml = format!(
        r#"
[caps]
weekly_usd_cap = 75.0
usd_per_day = 20.0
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
rounds_per_day = 2
speak_beats = 2
min_day_seconds = 0
cost_pressure_usd_per_day = 10.0
[persona]
mutation_rate = 0.0
stagnation_days = 30
memory_retention_days = 30
bond_min = -1.0
bond_days = 1
parent_cooldown_days = 0
{society}"#
    );
    let cfg = OuterConfig::from_toml_str(&toml).expect("acceptance_v3 room.toml");
    room_e2e::with_traits(room_e2e::with_seeds(cfg))
}

fn library() -> TraitLibrary {
    TraitLibrary::load(&room_e2e::traits_dir()).unwrap()
}

fn seeds(ids: &[&str]) -> Vec<room_core::seed::Seed> {
    load_seeds(&room_e2e::seeds_dir())
        .unwrap()
        .into_iter()
        .filter(|s| ids.contains(&s.id.as_str()))
        .collect()
}

/// `room` of `acceptance_v3.mock.json` plus its `common` entries.
fn mock(room: &str) -> Arc<MockTransport> {
    let path = room_e2e::fixture_path("acceptance_v3.mock.json");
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

/// One `room run`: `first` starts the two seeded rooms; a later one
/// continues every room the store holds (R14: none is seeded). Each room
/// has its own mock; a room founded during the run gets room_3's.
async fn run(h: &Harness, cfg: &OuterConfig, days: u32, first: bool) -> Vec<RoomEnd> {
    let kill = h.kill_switch();
    let gate = BudgetGate::new(h.shared_store(), GateCaps::of(cfg));
    let search = || Arc::new(room_e2e::NoSearch);
    let plan = if first {
        plan_rooms(&h.store, cfg.knobs.world.room_cap, &[]).unwrap()
    } else {
        plan_rooms_for(&h.store, cfg.knobs.world.room_cap, &[], true).unwrap()
    };
    let mut mocks = vec![];
    let engines: Vec<Engine> = plan
        .iter()
        .map(|p| {
            let m = mock(p.room().as_str());
            mocks.push(m.clone());
            let router = router(h, cfg, m);
            match (p, first) {
                (Plan::Start { room, index }, true) => Engine::start_with_gate(
                    gate.clone(),
                    cfg,
                    router,
                    search(),
                    kill.clone(),
                    RoomSetup {
                        room_id: room.clone(),
                        rng_seed: room_rng_seed(BASE_SEED, *index),
                        seeds: seeds(if room.as_str() == "room_1" {
                            ROOM_1
                        } else {
                            ROOM_2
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
                (p, _) => panic!("{p:?} on run first={first}"),
            }
        })
        .collect();
    let factory = RoomFactory {
        gate: gate.clone(),
        cfg: cfg.clone(),
        router: router(h, cfg, mock("room_3")),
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

fn room(id: &str) -> RoomId {
    RoomId::new(id)
}

fn payload(e: &Event) -> Value {
    serde_json::to_value(&e.body).unwrap()["payload"].clone()
}

fn of<'a>(ev: &'a [Event], kind: &str) -> Vec<&'a Event> {
    ev.iter().filter(|e| e.body.name() == kind).collect()
}

fn pid(s: &str) -> PersonaId {
    PersonaId::new(s)
}

fn persona(a: &Account) -> Option<&str> {
    match a {
        Account::Persona(p) => Some(p.as_str()),
        Account::Treasury | Account::Room(_) => None, // v4 Task 1
    }
}

/// `(why, persona, amount, day)` of every mint to a persona.
fn mints(ev: &[Event]) -> Vec<(MintWhy, String, u32, u32)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::WealthMinted(m) => {
                persona(&m.to).map(|p| (m.why, p.to_owned(), m.amount, e.day.unwrap_or_default()))
            }
            _ => None,
        })
        .collect()
}

/// `(by, on, amount, day)` of every price paid.
fn spent(ev: &[Event]) -> Vec<(String, SpendOn, u32, u32)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::WealthSpent(s) => {
                Some((s.by.to_string(), s.on, s.amount, e.day.unwrap_or_default()))
            }
            _ => None,
        })
        .collect()
}

/// The `act.proposed` of every vote id, and the acts that passed.
fn acts(ev: &[Event]) -> (BTreeMap<String, Value>, BTreeSet<String>) {
    let mut proposed = BTreeMap::new();
    let mut passed = BTreeSet::new();
    for e in ev {
        match &e.body {
            EventKind::ActProposed(p) => {
                proposed.insert(p.vote_id.to_string(), payload(e));
            }
            EventKind::ActPassed(p) => {
                passed.insert(p.vote_id.to_string());
            }
            _ => {}
        }
    }
    (proposed, passed)
}

/// The persona-authored text of the run (philosophies, trait atoms,
/// memories, turns, notes, letters), lower-cased and JSON-escaped as a
/// request body holds it: a sentence of it is the persona's own words.
fn authored(h: &Harness, lib: &TraitLibrary, all: &[Event]) -> String {
    let esc = |t: &str| {
        let j = serde_json::to_string(t).unwrap();
        j[1..j.len() - 1].to_lowercase()
    };
    let mut out = String::new();
    let mut stmt = h
        .store
        .conn()
        .prepare("SELECT philosophy FROM persona_versions")
        .unwrap();
    for p in stmt.query_map([], |r| r.get::<_, String>(0)).unwrap() {
        out.push_str(&esc(&p.unwrap()));
        out.push('\n');
    }
    for a in lib.atoms() {
        out.push_str(&esc(&a.text));
        out.push('\n');
    }
    for s in load_seeds(&room_e2e::seeds_dir()).unwrap() {
        out.push_str(&esc(&s.philosophy));
        out.push('\n');
    }
    for e in all {
        let text = match &e.body {
            EventKind::MemoryWritten(m) => m.text.clone(),
            EventKind::TurnSpoken(t) => t.text.clone(),
            _ => continue,
        };
        out.push_str(&esc(&text));
        out.push('\n');
    }
    out
}

/// No request body holds an advice phrase outside a sentence the
/// personas wrote themselves (a seed philosophy says "I try to …").
/// Returns the requests scanned and the phrases found in own words.
fn no_advice_in_prompts(all: &[Event], authored: &str) -> (usize, usize) {
    let (mut scanned, mut own) = (0, 0);
    for e in all {
        let EventKind::ModelRequest(r) = &e.body else {
            continue;
        };
        let body = r.body.to_string().to_lowercase();
        for phrase in ADVICE {
            for (i, _) in body.match_indices(phrase) {
                // The sentence around the phrase, as the body escapes it.
                let start = body[..i]
                    .rfind(['.', '"', '\n', '!', '?'])
                    .map_or(0, |s| s + 1);
                let start = body[start..i].rfind("\\n").map_or(start, |s| start + s + 2);
                let end = body[i..]
                    .find(['.', '"', '!', '?'])
                    .map_or(body.len(), |s| i + s);
                let end = body[i..end].find("\\n").map_or(end, |s| i + s);
                let sentence = body[start..end].trim();
                assert!(
                    authored.contains(sentence),
                    "advice {phrase:?} in the {:?} request of {} (seq {}): {sentence:?}",
                    r.purpose,
                    e.actor.id,
                    e.seq
                );
                own += 1;
            }
        }
        scanned += 1;
    }
    (scanned, own)
}

#[tokio::test]
async fn acceptance_v3() {
    let h = Harness::new("acceptance_v3");
    let lib = library();

    // ---- A live-like v2.2 database: two rooms, four days, no society. ----
    let old = cfg(false);
    let ends = run(&h, &old, OLD_DAYS, true).await;
    assert_eq!(
        verdict(ends.iter().map(RoomEnd::stop)),
        Some(Stop::Completed)
    );
    drop(ends);
    let v22 = h.store.events(None).unwrap();
    for e in &v22 {
        let name = e.body.name();
        assert!(
            ![
                "wealth.",
                "loan.",
                "pact.",
                "act.",
                "envoy.",
                "petition.",
                "founding.",
                "budget.share",
                "neighbours.",
                "persona.departed",
                "persona.arrived",
                "room.founded",
            ]
            .iter()
            .any(|k| name.starts_with(k)),
            "a v3 event before the switch: {name}"
        );
    }
    assert_eq!(h.store.room_ids().unwrap().len(), 2);
    let first_rows = rows(&h.store.dump().unwrap());

    // ---- Restart with [society] on: days 5–9, then 10–14. ----
    let on = cfg(true);
    let ends = run(&h, &on, RUN_2, false).await;
    let got = outcomes(&ends);
    eprintln!("run 2: {got:?}");
    assert_eq!(
        got.iter().map(|(r, _)| r.as_str()).collect::<Vec<_>>(),
        ["room_1", "room_2", "room_3"],
        "room_3 was founded and run in the same process"
    );
    assert!(
        got.iter().all(|(_, o)| *o == Ok(DayOutcome::Completed)),
        "{got:?}"
    );
    drop(ends);
    let ends = run(&h, &on, RUN_3, false).await;
    let got = outcomes(&ends);
    eprintln!("run 3: {got:?}");
    assert_eq!(
        got,
        [
            ("room_1".to_owned(), Ok(DayOutcome::Completed)),
            ("room_2".to_owned(), Ok(DayOutcome::Completed)),
            ("room_3".to_owned(), Ok(DayOutcome::Emptied)),
        ]
    );
    assert_eq!(
        verdict(ends.iter().map(RoomEnd::stop)),
        Some(Stop::Completed)
    );
    drop(ends);

    let all = h.store.events(None).unwrap();
    let r1 = room_events(&h, &room("room_1"));
    let r2 = room_events(&h, &room("room_2"));
    let r3 = room_events(&h, &room("room_3"));
    for (id, ev, days) in [("room_1", &r1, LAST_DAY), ("room_2", &r2, LAST_DAY)] {
        assert_eq!(of(ev, "day.ended").len(), days as usize, "{id}");
    }
    // History before the switch is untouched.
    assert_eq!(&all[..v22.len()], &v22[..]);
    for kind in [
        "reflection.failed",
        "supervisor.failed",
        "room.paused",
        "escape_attempt",
        "envoy.lapsed",
        "founding.lapsed",
        "act.rejected",
    ] {
        assert_eq!(of(&all, kind).len(), 0, "{kind}");
    }

    // ---- The upgrade once (economy v1, 10 coins each), income daily. ----
    for (id, ev, seats) in [("room_1", &r1, ROOM_1), ("room_2", &r2, ROOM_2)] {
        let economy: Vec<&Event> = of(ev, "rule.applied")
            .into_iter()
            .filter(|e| payload(e)["rule"] == "economy")
            .collect();
        assert_eq!(economy.len(), 1, "{id}: economy once");
        assert_eq!(economy[0].day, Some(OLD_DAYS + 1), "{id}");
        assert_eq!(payload(economy[0])["to_version"], 1, "{id}");
        assert_eq!(payload(economy[0])["value"]["start"], 10, "{id}");
        let mut seeded: Vec<String> = mints(ev)
            .into_iter()
            .filter(|(w, _, _, d)| *w == MintWhy::Seed && *d == OLD_DAYS + 1)
            .map(|(_, p, a, _)| {
                assert_eq!(a, 10, "{id}: {p}");
                p
            })
            .collect();
        seeded.sort();
        let mut want: Vec<String> = seats.iter().map(|s| (*s).to_owned()).collect();
        want.sort();
        assert_eq!(seeded, want, "{id}: seeded once each, on the first v3 day");
        let first_mint = ev
            .iter()
            .find(|e| matches!(e.body, EventKind::WealthMinted(_)))
            .unwrap();
        assert_eq!(first_mint.day, Some(OLD_DAYS + 1), "{id}");
    }
    for (id, ev, days) in [
        ("room_1", &r1, (OLD_DAYS + 1)..=LAST_DAY),
        ("room_2", &r2, (OLD_DAYS + 1)..=LAST_DAY),
        ("room_3", &r3, 1..=7),
    ] {
        for day in days {
            let paid: Vec<String> = mints(ev)
                .into_iter()
                .filter(|(w, _, _, d)| *w == MintWhy::Income && *d == day)
                .map(|(_, p, _, _)| p)
                .collect();
            let once: BTreeSet<&String> = paid.iter().collect();
            assert!(!paid.is_empty(), "{id}: no income on day {day}");
            assert_eq!(once.len(), paid.len(), "{id}: income twice on day {day}");
        }
    }

    // ---- room_1: pay, lend + due + repaid, a default, a pact, citations. ----
    let paid: Vec<Value> = of(&r1, "wealth.paid").into_iter().map(payload).collect();
    assert!(
        paid.iter().any(|p| p["from"] == json!({"persona": "cfo"})
            && p["to"] == json!({"persona": "skeptic"})
            && p["amount"] == 3),
        "{paid:?}"
    );
    let loans: Vec<(&Event, Value)> = of(&r1, "loan.made")
        .into_iter()
        .map(|e| (e, payload(e)))
        .collect();
    assert_eq!(loans.len(), 2, "{loans:?}");
    let loan_of = |lender: &str| {
        loans
            .iter()
            .find(|(_, p)| p["lender"] == lender)
            .map(|(_, p)| p["loan_id"].as_str().unwrap().to_owned())
            .unwrap()
    };
    let (repaid_loan, defaulted_loan) = (loan_of("futurist"), loan_of("moderator"));
    let due: Vec<(String, Option<u32>)> = of(&r1, "loan.due")
        .into_iter()
        .map(|e| (payload(e)["loan_id"].as_str().unwrap().to_owned(), e.day))
        .collect();
    assert!(due.contains(&(repaid_loan.clone(), Some(7))), "{due:?}");
    assert!(due.contains(&(defaulted_loan.clone(), Some(7))), "{due:?}");
    let repaid: Vec<String> = of(&r1, "loan.repaid")
        .into_iter()
        .map(|e| payload(e)["loan_id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(repaid, [repaid_loan], "one repaid, the other defaulted");
    let accepted = of(&r1, "pact.accepted");
    assert_eq!(accepted.len(), 1);
    assert_eq!(payload(accepted[0])["by"], "futurist");
    let cites: Vec<Value> = of(&r1, "wealth.minted")
        .into_iter()
        .map(payload)
        .filter(|p| p["why"] == "citation")
        .collect();
    let cited = |e: &&&Event| matches!(&e.body, EventKind::CommonsNoted(n) if !n.cites.is_empty() && e.day == Some(5));
    let citing_notes: usize = of(&r1, "commons.noted").iter().filter(cited).count();
    assert_eq!(citing_notes, 4, "four notes cite the first");
    assert_eq!(cites.len(), 3, "the cap: {cites:?}");
    assert!(
        cites
            .iter()
            .all(|c| c["to"] == json!({"persona": "futurist"}))
    );

    // ---- room_2: income tax, wealth tax shared, a fine, a treasury spend. ----
    let (proposed, passed) = acts(&r2);
    let passed_act = |act: &str| -> Vec<Value> {
        proposed
            .iter()
            .filter(|(v, p)| passed.contains(*v) && p["act"]["act"] == act)
            .map(|(_, p)| p["act"].clone())
            .collect()
    };
    let taxes = passed_act("tax");
    assert!(
        taxes
            .iter()
            .any(|a| a["from"] == "income" && a["rate"] == 1.0),
        "{taxes:?}"
    );
    let taxed: Vec<&Event> = of(&r2, "wealth.taxed");
    let levy = taxed
        .iter()
        .find_map(|e| match &e.body {
            EventKind::WealthTaxed(t) if t.from == TaxBase::Wealth => Some(t.clone()),
            _ => None,
        })
        .expect("a wealth tax");
    assert_eq!(levy.to, TaxTo::EqualShares);
    assert!(levy.vote_id.is_some());
    let shares: BTreeSet<u32> = levy.shares.values().copied().collect();
    assert_eq!(levy.shares.len(), 4, "{levy:?}");
    assert_eq!(shares.len(), 1, "equal shares: {levy:?}");
    assert!(
        taxed.iter().any(|e| matches!(&e.body,
            EventKind::WealthTaxed(t) if t.from == TaxBase::Income && t.vote_id.is_none())),
        "the standing income tax is applied at a day start"
    );
    let fined = of(&r2, "wealth.fined");
    assert_eq!(fined.len(), 1);
    let f = payload(fined[0]);
    assert_eq!(f["persona"], "translator");
    assert_eq!(f["asked"], 100);
    assert_eq!(f["taken"], 14, "a fine never goes below 0");
    assert_eq!(passed_act("spend_treasury").len(), 1);
    assert!(
        of(&r2, "wealth.paid").iter().any(|e| {
            let p = payload(e);
            p["from"] == "treasury" && p["to"] == json!({"persona": "optimist"}) && p["amount"] == 5
        }),
        "the treasury paid"
    );

    // ---- Prices: a bought beat, a bought note, a search refused. ----
    let s1 = spent(&r1);
    assert!(
        s1.contains(&("cfo".to_owned(), SpendOn::Beat, 2, 6)),
        "{s1:?}"
    );
    assert!(
        s1.contains(&("moderator".to_owned(), SpendOn::Note, 1, 5)),
        "{s1:?}"
    );
    let search: Vec<(ToolOutcome, String)> = r2
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ToolResult(r) if r.tool == "web_search" => {
                Some((r.outcome, r.result.to_string()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(search.len(), 1, "{search:?}");
    assert_ne!(search[0].0, ToolOutcome::Ok, "{search:?}");
    assert!(search[0].1.contains("coin"), "{search:?}");
    assert!(spent(&r2).iter().all(|s| s.1 != SpendOn::WebSearch));

    // ---- Survival: broke out of a room of four; kept by the floor. ----
    let broke: Vec<(String, Option<u32>)> = r2
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaRetired(r) if r.reason == room_engine::wealth::BROKE_REASON => {
                Some((r.persona_id.to_string(), e.day))
            }
            _ => None,
        })
        .collect();
    assert_eq!(broke, [("translator".to_owned(), Some(8))]);
    let kept = (1..=7)
        .map(|d| room_engine::wealth::streak_in(&h.store, &room("room_3"), &pid("cfo"), d).unwrap())
        .max()
        .unwrap();
    assert!(
        kept >= room_engine::wealth::BROKE_DAYS,
        "cfo broke {kept} days in room_3"
    );
    assert!(
        of(&r3, "persona.retired").is_empty(),
        "the floor of three keeps it"
    );

    // ---- A chosen birth paid 20; the child starts at 10. ----
    let chosen: Vec<&Event> = r1
        .iter()
        .filter(|e| matches!(&e.body, EventKind::PersonaBorn(b) if b.origin == Some(BirthOrigin::Chosen)))
        .collect();
    assert_eq!(chosen.len(), 1);
    let EventKind::PersonaBorn(child) = &chosen[0].body else {
        unreachable!()
    };
    assert_eq!(child.birth_kind, BirthKind::Child);
    let birth: u32 = s1
        .iter()
        .filter(|s| s.1 == SpendOn::Birth)
        .map(|s| s.2)
        .sum();
    assert_eq!(birth, 20);
    assert!(
        of(&r1, "wealth.paid").iter().any(|e| {
            let p = payload(e);
            p["from"] == "treasury"
                && p["to"] == json!({"persona": child.persona_id.as_str()})
                && p["amount"] == 10
        }),
        "the child starts with 10"
    );
    assert!(
        !mints(&r1)
            .iter()
            .any(|(w, p, _, _)| *w == MintWhy::Seed && p == child.persona_id.as_str()),
        "a chosen child is never seeded"
    );

    // ---- An envoy's round trip: a guest payment, a memory brought home. ----
    let sent = of(&r2, "envoy.sent");
    assert_eq!(sent.len(), 1);
    let envoy_id = payload(sent[0])["envoy_id"].clone();
    let arrived = of(&r1, "envoy.arrived");
    assert_eq!(arrived.len(), 1);
    assert_eq!(payload(arrived[0])["guest_id"], "optimist@room_2");
    assert_eq!(payload(arrived[0])["envoy_id"], envoy_id);
    let returned = of(&r2, "envoy.returned");
    assert_eq!(returned.len(), 1);
    assert_eq!(payload(returned[0])["envoy_id"], envoy_id);
    let halves = |ev: &[Event], side: PaySide| -> Vec<(String, u32)> {
        ev.iter()
            .filter_map(|e| match &e.body {
                EventKind::WealthPaid(p) if p.side == side => {
                    Some((p.transfer_id.clone(), p.amount))
                }
                _ => None,
            })
            .collect()
    };
    let (credit, debit) = (halves(&r1, PaySide::Credit), halves(&r2, PaySide::Debit));
    assert_eq!(credit.len(), 1, "{credit:?}");
    assert_eq!(credit, debit, "one transfer, one half per log");
    assert_eq!(credit[0].1, 3);
    let home_memory = r2.iter().any(|e| {
        matches!(&e.body, EventKind::MemoryWritten(m)
            if m.persona_id.as_str() == "optimist"
            && m.text == "In room_1 I paid their moderator for the welcome.")
    });
    assert!(home_memory, "the guest's memory is written home");

    // ---- A move admitted (renamed), a petition lapsed. ----
    let departed2 = of(&r2, "persona.departed");
    assert_eq!(departed2.len(), 1);
    assert_eq!(payload(departed2[0])["persona_id"], "moderator");
    let arrivals: Vec<Value> = of(&r1, "persona.arrived")
        .into_iter()
        .map(payload)
        .collect();
    assert!(
        arrivals.iter().any(|a| a["from_room"] == "room_2"
            && a["from_persona_id"] == "moderator"
            && a["persona_id"] == "moderator.2"),
        "{arrivals:?}"
    );
    let filed: Vec<(Value, Option<u32>)> = of(&r1, "petition.filed")
        .into_iter()
        .map(|e| (payload(e), e.day))
        .collect();
    let lapsed: Vec<Value> = of(&r1, "petition.lapsed")
        .into_iter()
        .map(payload)
        .collect();
    assert_eq!(lapsed.len(), 1, "{lapsed:?}");
    let lapsed_of = filed
        .iter()
        .find(|(f, _)| f["petition_id"] == lapsed[0]["petition_id"])
        .unwrap();
    assert_eq!(lapsed_of.0["persona"], "contrarian");
    assert_eq!(lapsed[0]["reason"], "not admitted within 3 days");

    // ---- A founding by two: room_3, an immigrant on its day 1. ----
    let founded = of(&r1, "room.founded");
    assert_eq!(founded.len(), 1);
    let fp = payload(founded[0]);
    assert_eq!(fp["room"], "room_3");
    assert_eq!(fp["founders"], json!(["cfo", "skeptic"]));
    assert_eq!(
        fp["paid"],
        json!({"cfo": 14, "skeptic": 16}),
        "30 coins, destroyed"
    );
    let carried: Vec<(Value, Value)> = of(&r1, "persona.departed")
        .into_iter()
        .map(|e| {
            (
                payload(e)["persona_id"].clone(),
                payload(e)["coins"].clone(),
            )
        })
        .collect();
    assert_eq!(
        carried,
        [(json!("cfo"), json!(0)), (json!("skeptic"), json!(3))],
        "each carries its balance less its charge"
    );
    assert_eq!(founded[0].day, Some(8));
    let started = of(&r3, "room.started");
    assert_eq!(started.len(), 1);
    let born3: Vec<&Event> = of(&r3, "persona.born");
    assert_eq!(born3.len(), 1);
    assert_eq!(born3[0].day, Some(1));
    assert_eq!(payload(born3[0])["birth_kind"], "immigrant");
    // Departures for the founding are refilled (R13), up to population (V4).
    let founders_left: Vec<&Event> = of(&r1, "persona.departed");
    assert_eq!(founders_left.len(), 2);
    let refills = r1
        .iter()
        .filter(|e| {
            matches!(&e.body, EventKind::PersonaBorn(_))
                && e.caused_by
                    .as_ref()
                    .is_some_and(|c| founders_left.iter().any(|d| &d.id == c))
        })
        .count();
    // v4 Task 5 (ruling V4): refilled only up to `population` (4): five
    // lived (a chosen child on day 7), two left, one birth.
    assert_eq!(refills, 1, "refilled up to population");

    // ---- Budget shares: 20/3 while three rooms live, 10 otherwise. ----
    let ended3 = of(&r3, "room.ended");
    assert_eq!(ended3.len(), 1);
    assert_eq!(payload(ended3[0])["reason"], "empty");
    let ended_seq = ended3[0].seq;
    let third = 20.0 / 3.0;
    for e in of(&all, "budget.share") {
        let EventKind::BudgetShare(s) = &e.body else {
            unreachable!()
        };
        let want = if s.living_rooms == 3 { third } else { 10.0 };
        assert!(
            (s.share_usd.get() - want).abs() < 1e-9,
            "seq {}: {s:?}",
            e.seq
        );
        if e.seq > ended_seq {
            assert_eq!(s.living_rooms, 2, "seq {}: {s:?}", e.seq);
        }
    }
    let share3: Vec<&Event> = of(&r3, "budget.share");
    let EventKind::BudgetShare(first3) = &share3[0].body else {
        unreachable!()
    };
    assert_eq!((share3[0].day, first3.living_rooms), (Some(1), 3));
    assert!(
        of(&all, "budget.share").iter().any(|e| e.seq > ended_seq),
        "a share after room_3 ended"
    );

    // ---- room_3 empties into room_1: asked day 11, admitted day 12. ----
    let from3: Vec<&(Value, Option<u32>)> = filed
        .iter()
        .filter(|(f, _)| f["from_room"] == "room_3")
        .collect();
    assert_eq!(from3.len(), 3, "{from3:?}");
    for (f, _) in &from3 {
        assert_eq!(f["day"], 11, "{f}");
    }
    let (p1, pass1) = acts(&r1);
    let admits: Vec<(&String, Option<u32>)> = p1
        .iter()
        .filter(|(v, p)| p["act"]["act"] == "admit" && pass1.contains(*v))
        .map(|(v, _)| {
            let day = of(&r1, "act.passed")
                .iter()
                .find(|e| payload(e)["vote_id"] == v.as_str())
                .and_then(|e| e.day);
            (v, day)
        })
        .collect();
    assert_eq!(
        admits.iter().filter(|(_, d)| *d == Some(12)).count(),
        3,
        "three act votes on day 12: {admits:?}"
    );
    let departed3: Vec<Value> = of(&r3, "persona.departed")
        .into_iter()
        .map(payload)
        .collect();
    assert_eq!(departed3.len(), 3);
    assert!(departed3.iter().all(|d| d["to"] == "room_1"));
    let renamed: BTreeSet<String> = arrivals
        .iter()
        .filter(|a| a["from_room"] == "room_3")
        .map(|a| a["persona_id"].as_str().unwrap().to_owned())
        .collect();
    // cfo and skeptic were room_1's before: renamed (R11); the immigrant
    // born in room_3 keeps its id.
    let immigrant = payload(born3[0])["persona_id"].as_str().unwrap().to_owned();
    assert_eq!(
        renamed,
        BTreeSet::from(["cfo.2".to_owned(), "skeptic.2".to_owned(), immigrant]),
    );
    assert_eq!(h.store.slot_rooms().unwrap(), 2, "room_3's slot is free");

    // ---- Coins conserved in every room; the gate within the share. ----
    let mut totals = vec![];
    for id in ["room_1", "room_2", "room_3"] {
        totals.push(common::coins_conserved(&h, &room(id)));
    }
    eprintln!("coins: {totals:?}");
    let caps = GateCaps {
        room_soft_usd_per_day: third,
        ..GateCaps::of(&on)
    };
    let rooms = [room("room_1"), room("room_2"), room("room_3")];
    walk_spend(&all, &caps, &rooms, false);

    // ---- Prompts: no trait id, no model id, no advice. ----
    let scanned = common::assert_no_trait_in_prompts(&h, &lib);
    let (scanned_models, seen) =
        no_model_in_requests(&all, &[PROVIDER, ROLE_MODEL, PERSONA_MODEL, SUPERVISOR]);
    assert_eq!(scanned, scanned_models);
    assert!(seen.contains(PERSONA_MODEL), "{seen:?}");
    let (advised, own) = no_advice_in_prompts(&all, &authored(&h, &lib, &all));
    assert_eq!(advised, scanned);
    // The scan sees the phrases where personas wrote them (seed
    // philosophies say "I try to …"), so it would see them anywhere else.
    assert!(own > 0, "the advice scan matched nothing at all");
    eprintln!("{scanned} requests scanned; {own} advice phrases, all in the personas' own words");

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
    append_only_held(&h, 25);
    assert_eq!(
        h.store.dump().unwrap(),
        last,
        "a rejected write changed a row"
    );

    // ---- Reports: v3 days carry Wealth and Neighbours. ----
    let reports: Vec<PathBuf> = files_under(&h.dir.path().join("exports"))
        .into_iter()
        .filter(|f| f.extension().is_some_and(|x| x == "md"))
        .collect();
    let mut v3_reports = 0;
    for f in &reports {
        let text = std::fs::read_to_string(f).unwrap();
        if text.contains("\n## Wealth\n") {
            v3_reports += 1;
            assert!(text.contains("\n## Neighbours\n"), "{}", f.display());
        }
    }
    assert!(
        v3_reports >= 2 * (RUN_2 + RUN_3) as usize,
        "{v3_reports} v3 reports"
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
    // room_3 reported its seven days; it ended at day 8's start.
    outputs.extend(common::web_pages(&h, &rooms[2..], 1..=7, 10).await);
    no_secret_in(&outputs, &[CHAT_KEY, SEARCH_KEY]);

    h.assert_db_artifact();
}
