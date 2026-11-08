//! Wants and scarce speaking time (v2.2 Task 5b; design v2.2 G17–G19).
//!
//! Scenarios, each in a room with the trait library:
//! - `wants`: a room of three plus a forced child, one day of one beat;
//!   every persona's expressed want is the plain last line of its self
//!   block, in its turn and reflection prompts.
//! - `wants_in_philosophy`: founders whose seed philosophy already holds
//!   their want's words.
//! - `allowance` (`allowance.mock.json`): three personas, two speaking
//!   beats each, five beats a day. Beat 1: the innovator speaks and gives
//!   the floor to video-desk, so it has no voice left; beat 2: the
//!   Moderator spends its last; beat 3: video-desk spends its last (it had
//!   three); beat 4 has nobody to call, so the day ends. Day 2: everyone
//!   has two again.
//! - `allowance_cap` (`allowance_cap.mock.json`): five personas, two beats
//!   each, three beats a day; on beat 1 everyone else gives the Moderator
//!   the floor, and only three gifts land.
//!
//! Ways it can fail, each covered below:
//! - The want is missing from a persona's own prompt, labelled as a trait,
//!   placed away from the philosophy, shown twice when the philosophy
//!   already says it, or a hidden want (or another persona's want) leaks
//!   into a prompt (`wants_inherited_like_traits`,
//!   `want_not_repeated_when_in_philosophy`).
//! - A gift is not recorded, or recorded when refused; the giver keeps the
//!   beat it gave; the receiver cannot use it the same day; silence or a
//!   pure tool turn uses up a beat (`allowance_given_and_spent`).
//! - A persona receives more than three a day; beats carry over to the
//!   next day (`allowance_capped_and_expires`).
//! - A voiceless persona is still called (a model call it cannot use),
//!   is not announced once in the transcript, misses what was said while
//!   it was voiceless, or its silence keeps the day running
//!   (`voiceless_persona_not_called`).
//! - A live room gets the rule twice, or a room without a library gets it
//!   at all (`live_room_gets_speak_beats_once`).
//! - Live projections differ from their replay (every scenario).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, By, ByKind, Event, Provenance, read_jsonl};
use room_core::id::{RoomId, SessionId};
use room_core::kinds::{BirthKind, EventKind, RuleApplied};
use room_core::traits::{TraitKind, TraitLibrary};
use room_e2e::{Harness, NoSearch};
use room_engine::birth;
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::export;
use room_engine::personas::load_seeds;
use serde_json::{Value, json};

const ROOM: &str = "room-wants";
const SEED: u64 = 7;

fn library() -> Arc<TraitLibrary> {
    Arc::new(TraitLibrary::load(&room_e2e::traits_dir()).unwrap())
}

fn cfg(knobs: &str) -> OuterConfig {
    room_e2e::with_traits(room_e2e::mock_config(knobs))
}

fn start_with(h: &Harness, cfg: &OuterConfig, fixture: &str, only: Option<&[&str]>) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, Arc::new(h.mock(fixture)), kill.clone(), None);
    let mut seeds = load_seeds(&room_e2e::seeds_dir()).unwrap();
    if let Some(only) = only {
        seeds.retain(|s| only.contains(&s.id.as_str()));
    }
    Engine::start(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: SEED,
            seeds,
            nudge: None,
        },
    )
    .unwrap()
}

fn resume(h: &Harness, cfg: &OuterConfig, fixture: &str, room: &str) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, Arc::new(h.mock(fixture)), kill.clone(), None);
    Engine::resume(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(room),
    )
    .unwrap()
}

fn force_rule(engine: &mut Engine, rule: &str, value: Value) {
    let (from, _) = engine
        .store
        .lock()
        .current_rule(&engine.room_id, rule)
        .unwrap()
        .unwrap();
    let body = EventKind::RuleApplied(RuleApplied {
        rule: rule.into(),
        from_version: Some(from),
        to_version: from + 1,
        value,
        provenance: Provenance {
            by: By {
                kind: ByKind::System,
                id: "test".into(),
                via: "test".into(),
            },
            reason: "test".into(),
            evidence: vec![],
        },
    });
    engine
        .append(engine.event(Actor::system("test"), body))
        .unwrap();
}

fn vitality(engine: &mut Engine, id: &room_core::id::PersonaId, delta: f64) {
    let body = EventKind::VitalityComputed(room_core::kinds::VitalityComputed {
        persona_id: id.clone(),
        rewrite_delta: room_core::json::Finite::new(delta).unwrap(),
        memory_novelty: room_core::json::Finite::new(0.5).unwrap(),
        relational_shift: room_core::json::Finite::new(0.0).unwrap(),
    });
    engine
        .append(engine.event_now(Actor::system("test"), body))
        .unwrap();
}

fn events_of(h: &Harness, room: &str) -> Vec<Event> {
    h.store.session_events(&SessionId::new(room)).unwrap()
}

fn payload(e: &Event) -> Value {
    serde_json::to_value(&e.body).unwrap()["payload"].clone()
}

fn of<'a>(ev: &'a [Event], kind: &str) -> Vec<&'a Event> {
    ev.iter().filter(|e| e.body.name() == kind).collect()
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}

/// One model request: its actor, day, beat, system and user text, tools.
#[derive(Debug, Clone)]
struct Req {
    seq: u64,
    day: u32,
    beat: u32,
    actor: String,
    system: String,
    user: String,
    tools: Vec<String>,
}

impl Req {
    fn is_turn(&self) -> bool {
        self.system.contains("\nHow the room works:\n")
    }
    fn is_reflection(&self) -> bool {
        self.system.contains("it is time to reflect")
    }
}

fn requests(ev: &[Event]) -> Vec<Req> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                let msgs = r.body["messages"].as_array()?;
                let get = |role: &str| {
                    msgs.iter()
                        .filter(|m| m["role"] == role)
                        .map(|m| s(&m["content"]))
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                let tools = r.body["tools"]
                    .as_array()
                    .map(|t| t.iter().map(|t| s(&t["function"]["name"])).collect())
                    .unwrap_or_default();
                Some(Req {
                    seq: e.seq,
                    day: e.day.unwrap_or_default(),
                    beat: e.round.unwrap_or_default(),
                    actor: e.actor.id.clone(),
                    system: get("system"),
                    user: get("user"),
                    tools,
                })
            }
            _ => None,
        })
        .collect()
}

/// `(day, beat, persona, text)` of every `turn.spoken`.
fn spoken(ev: &[Event]) -> Vec<(u32, u32, String, String)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::TurnSpoken(t) => Some((
                e.day.unwrap(),
                e.round.unwrap(),
                t.persona_id.to_string(),
                t.text.clone(),
            )),
            _ => None,
        })
        .collect()
}

/// `(day, beat, persona)` of every `turn.requested`.
fn asked(ev: &[Event]) -> Vec<(u32, u32, String)> {
    of(ev, "turn.requested")
        .iter()
        .map(|e| {
            (
                e.day.unwrap(),
                e.round.unwrap(),
                s(&payload(e)["persona_id"]),
            )
        })
        .collect()
}

/// Every persona's genes as last recorded: `(genotype wants, expressed)`.
fn wants(ev: &[Event]) -> BTreeMap<String, ([String; 2], String)> {
    let mut out = BTreeMap::new();
    for e in ev {
        match &e.body {
            EventKind::PersonaBorn(b) => {
                if let (Some(g), Some(x)) = (&b.genotype, &b.expressed) {
                    out.insert(
                        b.persona_id.to_string(),
                        (g[&TraitKind::Wants].clone(), x[&TraitKind::Wants].clone()),
                    );
                }
            }
            EventKind::PersonaGenotypeRecorded(r) => {
                out.insert(
                    r.persona_id.to_string(),
                    (
                        r.genotype[&TraitKind::Wants].clone(),
                        r.expressed[&TraitKind::Wants].clone(),
                    ),
                );
            }
            _ => {}
        }
    }
    out
}

/// The philosophy a persona's own prompt showed: between the self-block
/// header and the blank line before "How the room works" (turn) or the
/// reflection's instructions.
fn self_block(system: &str) -> &str {
    let at = system.find(", in your own words:\n").unwrap() + ", in your own words:\n".len();
    let rest = &system[at..];
    let end = ["\n\nHow the room works:", "\n\nCall reflect once."]
        .iter()
        .find_map(|m| rest.find(m))
        .unwrap();
    &rest[..end]
}

// ---------------------------------------------------------------- wants

#[tokio::test]
async fn wants_inherited_like_traits() {
    let lib = library();
    let h = Harness::new("wants");
    let cfg = cfg("[world]\npopulation = 3\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n");
    let mut engine = start_with(&h, &cfg, "wants", None);
    force_rule(
        &mut engine,
        "birth",
        json!({"child": 1.0, "clone": 0.0, "immigrant": 0.0}),
    );
    let founders: Vec<_> = engine
        .store
        .lock()
        .living_personas(&engine.room_id)
        .unwrap()
        .into_iter()
        .map(|p| p.persona_id)
        .collect();
    vitality(&mut engine, &founders[0], 0.5);
    vitality(&mut engine, &founders[1], 0.4);
    let (child, kind) = birth::one(&mut engine, None).await.unwrap().unwrap();
    assert_eq!(kind, BirthKind::Child);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events_of(&h, ROOM);
    let reqs = requests(&ev);
    let genes = wants(&ev);
    let living = h.store.living_personas(&RoomId::new(ROOM)).unwrap();
    let text = |id: &str| lib.get(id).unwrap().text.trim().to_owned();
    let expressed: BTreeSet<String> = genes.values().map(|(_, x)| x.clone()).collect();
    let mut shown = 0;
    let mut hidden_checked = 0;
    for (persona, (alleles, x)) in &genes {
        let want = text(x);
        let own: Vec<&Req> = reqs
            .iter()
            .filter(|r| &r.actor == persona && (r.is_turn() || r.is_reflection()))
            .collect();
        assert!(
            own.iter().any(|r| r.is_turn()) && own.iter().any(|r| r.is_reflection()),
            "{persona} had a turn and a reflection"
        );
        let philosophy = living
            .iter()
            .find(|p| p.persona_id.as_str() == persona)
            .unwrap()
            .philosophy
            .trim_end()
            .to_owned();
        for r in &own {
            let block = self_block(&r.system);
            if philosophy.contains(&want) {
                assert_eq!(block, philosophy, "{persona}");
                continue;
            }
            // The want is the block's plain last line, right after the
            // philosophy: no label, no heading, said once.
            assert_eq!(block, format!("{philosophy}\n{want}"), "{persona}");
            assert_eq!(r.system.matches(&want).count(), 1, "{persona}: once");
            shown += 1;
        }
        // Nobody else hears it: not another persona, the judge or the
        // chronicler (a birth's compose call shows the newborn's own
        // lines, and a persona expressing the same atom holds it too).
        for r in &reqs {
            let holds = genes
                .iter()
                .any(|(p, (_, xx))| p == &r.actor && text(xx) == want);
            if holds || r.tools.iter().any(|t| t == "compose") {
                continue;
            }
            assert!(
                !r.system.contains(&want) && !r.user.contains(&want),
                "{persona}'s want reached {} (seq {})",
                r.actor,
                r.seq
            );
        }
        // A recessive want stays silent everywhere.
        for hidden in alleles
            .iter()
            .filter(|a| *a != x && !expressed.contains(*a))
        {
            let t = text(hidden);
            for r in &reqs {
                assert!(
                    !r.system.contains(&t) && !r.user.contains(&t),
                    "{persona}'s hidden want reached {} (seq {})",
                    r.actor,
                    r.seq
                );
            }
            hidden_checked += 1;
        }
    }
    assert!(genes.contains_key(child.as_str()), "the child has genes");
    assert!(
        reqs.iter()
            .any(|r| r.actor == child.as_str() && r.is_turn() && {
                let want = text(&genes[child.as_str()].1);
                r.system.contains(&want)
            }),
        "the child's inherited want reaches its own turn"
    );
    assert!(shown >= 4, "only {shown} prompts showed a want line");
    assert!(hidden_checked >= 1, "no hidden want checked");
    h.assert_replay_equal();
}

#[tokio::test]
async fn want_not_repeated_when_in_philosophy() {
    let lib = library();
    let h = Harness::new("wants_in_philosophy");
    let cfg = cfg("[world]\npopulation = 6\nrounds_per_day = 1\n[persona]\nmutation_rate = 0.0\n");
    let only = [
        "moderator",
        "innovator",
        "dua",
        "groceries",
        "saraaa",
        "skeptic",
    ];
    let mut engine = start_with(&h, &cfg, "wants", Some(&only));
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events_of(&h, ROOM);
    let reqs = requests(&ev);
    let living = h.store.living_personas(&RoomId::new(ROOM)).unwrap();
    let mut inside = 0;
    for (persona, (_, x)) in wants(&ev) {
        let want = lib.get(&x).unwrap().text.trim().to_owned();
        let p = living
            .iter()
            .find(|p| p.persona_id.as_str() == persona)
            .unwrap();
        if !p.philosophy.contains(&want) {
            continue;
        }
        for r in reqs
            .iter()
            .filter(|r| r.actor == persona && (r.is_turn() || r.is_reflection()))
        {
            // The self block is the philosophy alone: nothing appended.
            assert_eq!(self_block(&r.system), p.philosophy.trim_end(), "{persona}");
            assert_eq!(r.system.matches(&want).count(), 1, "{persona}");
            inside += 1;
        }
    }
    assert!(inside >= 1, "no founder's philosophy held its want");
    h.assert_replay_equal();
}

// ------------------------------------------------------------ allowance

const ALLOWANCE_ROOM: &str = "[world]\npopulation = 3\nrounds_per_day = 5\nspeak_beats = 2\n\
     [persona]\nmutation_rate = 0.0\n";

async fn allowance_room(h: &Harness) -> Vec<Event> {
    let cfg = cfg(ALLOWANCE_ROOM);
    let mut engine = start_with(h, &cfg, "allowance", None);
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    events_of(h, ROOM)
}

#[tokio::test]
async fn allowance_given_and_spent() {
    let h = Harness::new("allowance");
    let ev = allowance_room(&h).await;
    // The rule is seeded from the knob, after the other rules.
    let seeded: Vec<(String, Value)> = of(&ev, "rule.applied")
        .iter()
        .map(|e| (s(&payload(e)["rule"]), payload(e)["value"].clone()))
        .filter(|(r, _)| r == "speak_beats")
        .collect();
    assert_eq!(seeded, [("speak_beats".to_owned(), json!(2))]);
    // Everyone holds give_floor, granted once.
    let granted: Vec<String> = of(&ev, "persona.tools_granted")
        .iter()
        .filter(|e| payload(e)["tools"] == json!(["give_floor"]))
        .map(|e| s(&payload(e)["persona_id"]))
        .collect();
    assert_eq!(granted.len(), 3, "{granted:?}");
    // One gift, recorded by the giver, caused by its tool call.
    let given = of(&ev, "floor.given");
    assert_eq!(given.len(), 1);
    assert_eq!(
        payload(given[0]),
        json!({"from": "innovator", "to": "video-desk", "day": 1})
    );
    assert_eq!(given[0].actor.id, "innovator");
    // Day 1: two beats each, and video-desk the one it was given.
    let day1: Vec<(u32, String)> = spoken(&ev)
        .into_iter()
        .filter(|(d, _, _, t)| *d == 1 && !t.is_empty())
        .map(|(_, b, p, _)| (b, p))
        .collect();
    let count = |p: &str| day1.iter().filter(|(_, q)| q == p).count();
    assert_eq!(count("innovator"), 1, "spoke once and gave one away");
    assert_eq!(count("moderator"), 2);
    assert_eq!(count("video-desk"), 3, "two of its own and one given");
    // The prompt states the mechanic plainly, with what is left.
    let reqs = requests(&ev);
    let turn = |p: &str, d: u32, b: u32| {
        reqs.iter()
            .find(|r| r.is_turn() && r.actor == p && r.day == d && r.beat == b)
            .unwrap_or_else(|| panic!("no turn of {p} on day {d} beat {b}"))
            .clone()
    };
    let line = |left: u32| {
        format!(
            "You may speak in up to 2 beats a day ({left} left today). Silence costs nothing. \
             give_floor hands one of yours to someone else."
        )
    };
    assert!(turn("innovator", 1, 1).user.contains(&line(2)));
    assert!(turn("video-desk", 1, 2).user.contains(&line(2)));
    assert!(turn("video-desk", 1, 3).user.contains(&line(1)));
    assert!(turn("moderator", 1, 2).user.contains(&line(1)));
    assert!(
        turn("innovator", 1, 1)
            .tools
            .contains(&"give_floor".to_owned())
    );
    // The giver is told what came of it.
    let result = of(&ev, "tool.result")
        .into_iter()
        .find(|e| payload(e)["tool"] == "give_floor")
        .unwrap();
    assert_eq!(payload(result)["outcome"], "ok");
    // The report's Trades line.
    let report = room_engine::report::render(&h.store, &RoomId::new(ROOM), 1).unwrap();
    assert!(
        report.contains(
            "\nTrades: Innovator gave the floor to Video Desk (beat 1). \
             No voice left: Innovator (beat 1), Moderator (beat 2), Video Desk (beat 3).\n"
        ),
        "{report}"
    );
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn voiceless_persona_not_called() {
    let h = Harness::new("allowance_voiceless");
    let ev = allowance_room(&h).await;
    let asked = asked(&ev);
    let on = |d: u32, p: &str| -> Vec<u32> {
        asked
            .iter()
            .filter(|(dd, _, pp)| *dd == d && pp == p)
            .map(|(_, b, _)| *b)
            .collect()
    };
    assert_eq!(on(1, "innovator"), [1], "not called once voiceless");
    assert_eq!(on(1, "moderator"), [1, 2]);
    assert_eq!(on(1, "video-desk"), [1, 2, 3]);
    // Beat 4 had nobody left to call: the day ended (nothing asked late).
    assert!(asked.iter().all(|(d, b, _)| *d != 1 || *b <= 3));
    assert!(
        !requests(&ev)
            .iter()
            .any(|r| r.user.contains("MARK-LATE") || r.system.contains("MARK-LATE"))
    );
    // Announced once each, in the transcript, when it ran out.
    let spent: Vec<(u32, String)> = of(&ev, "floor.spent")
        .iter()
        .map(|e| (e.day.unwrap(), s(&payload(e)["persona_id"])))
        .collect();
    assert_eq!(
        spent,
        [
            (1, "innovator".to_owned()),
            (1, "moderator".to_owned()),
            (1, "video-desk".to_owned()),
            (2, "innovator".to_owned()),
            (2, "moderator".to_owned()),
            (2, "video-desk".to_owned()),
        ]
    );
    let md = export::transcript_md(&h.store, &RoomId::new(ROOM)).unwrap();
    let day1 = &md[..md.find("\n## Day 2\n").unwrap()];
    for name in ["Innovator", "Moderator"] {
        assert_eq!(
            day1.matches(&format!("\n· {name} has no voice left today\n"))
                .count(),
            1,
            "{md}"
        );
    }
    // It heard everything in its next called beat, the next day.
    let next = requests(&ev)
        .into_iter()
        .find(|r| r.is_turn() && r.actor == "innovator" && r.day == 2)
        .unwrap();
    for mark in ["MARK-M2", "MARK-V2", "MARK-V3"] {
        assert!(next.user.contains(mark), "missed {mark}:\n{}", next.user);
    }
    h.assert_replay_equal();
}

#[tokio::test]
async fn allowance_capped_and_expires() {
    let h = Harness::new("allowance_cap");
    let cfg = cfg(
        "[world]\npopulation = 5\nrounds_per_day = 3\nspeak_beats = 2\n\
         [persona]\nmutation_rate = 0.0\n",
    );
    let mut engine = start_with(&h, &cfg, "allowance_cap", None);
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events_of(&h, ROOM);
    let given = of(&ev, "floor.given");
    assert_eq!(given.len(), 3, "receiving is capped at 3 a day");
    assert!(given.iter().all(|e| payload(e)["to"] == "moderator"));
    let results: Vec<Value> = of(&ev, "tool.result")
        .into_iter()
        .filter(|e| payload(e)["tool"] == "give_floor")
        .map(payload)
        .collect();
    assert_eq!(results.len(), 4);
    assert_eq!(results[3]["outcome"], "clamped");
    assert!(
        s(&results[3]["result"]["message"]).contains("3"),
        "{results:?}"
    );
    // The refused giver kept its beat: it spoke in beat 2 too.
    let refused_by = of(&ev, "tool.called")
        .into_iter()
        .filter(|e| payload(e)["tool"] == "give_floor")
        .nth(3)
        .unwrap()
        .actor
        .id
        .clone();
    let day_beats = |d: u32, p: &str| -> Vec<u32> {
        spoken(&ev)
            .into_iter()
            .filter(|(dd, _, pp, t)| *dd == d && pp == p && !t.is_empty())
            .map(|(_, b, _, _)| b)
            .collect()
    };
    assert_eq!(day_beats(1, &refused_by), [1, 2]);
    // Day 1: the Moderator speaks in all three beats (it had five).
    assert_eq!(day_beats(1, "moderator"), [1, 2, 3]);
    // Day 2: nothing carried over: two beats, then no voice.
    assert_eq!(day_beats(2, "moderator"), [1, 2]);
    let reqs = requests(&ev);
    let first = reqs
        .iter()
        .find(|r| r.is_turn() && r.actor == "moderator" && r.day == 2)
        .unwrap();
    assert!(first.user.contains("(2 left today)"), "{}", first.user);
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn live_room_gets_speak_beats_once() {
    const ROOM_MAIN: &str = "room-main";
    let dir = room_e2e::fixture_path("main_day_one");
    let old: Vec<Event> = read_jsonl(&std::fs::read(dir.join("events.jsonl")).unwrap()).unwrap();
    let applied = |h: &Harness| -> Vec<(String, Value, String)> {
        of(&events_of(h, ROOM_MAIN), "rule.applied")
            .iter()
            .filter(|e| payload(e)["rule"] == "speak_beats")
            .map(|e| {
                let p = payload(e);
                (
                    s(&p["provenance"]["by"]["via"]),
                    p["value"].clone(),
                    e.actor.id.clone(),
                )
            })
            .collect()
    };
    // With a library: one system rule.applied, then give_floor granted.
    {
        let src = tempfile::tempdir().unwrap();
        let db = src.path().join("main.db");
        std::fs::copy(dir.join("room.db"), &db).unwrap();
        let h = Harness::migrated("live_room_gets_speak_beats_once", &db, &old);
        let cfg = room_e2e::with_traits(room_e2e::with_seeds(room_e2e::mock_config(
            room_e2e::V1_FIXTURE_KNOBS,
        )));
        let mut engine = resume(&h, &cfg, "tools_granted", ROOM_MAIN);
        // The knob's default 6, capped at the room's rounds_per_day.
        let (_, rounds) = h
            .store
            .current_rule(&RoomId::new(ROOM_MAIN), "rounds_per_day")
            .unwrap()
            .unwrap();
        let want = json!(6.min(rounds.as_u64().unwrap()));
        assert_eq!(
            applied(&h),
            [("v2_2_default".to_owned(), want, "rules".to_owned())]
        );
        assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
        drop(engine);
        drop(resume(&h, &cfg, "tools_granted", ROOM_MAIN));
        assert_eq!(applied(&h).len(), 1, "once");
        let ev = events_of(&h, ROOM_MAIN);
        assert!(
            of(&ev, "persona.tools_granted")
                .iter()
                .any(|e| payload(e)["tools"] == json!(["give_floor"])),
            "give_floor granted"
        );
        h.assert_replay_equal();
    }
    // Without a library: no allowance at all.
    {
        let src = tempfile::tempdir().unwrap();
        let db = src.path().join("main.db");
        std::fs::copy(dir.join("room.db"), &db).unwrap();
        let h = Harness::migrated("live_room_without_library", &db, &old);
        let cfg = room_e2e::with_seeds(room_e2e::mock_config(room_e2e::V1_FIXTURE_KNOBS));
        let mut engine = resume(&h, &cfg, "tools_granted", ROOM_MAIN);
        assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
        drop(engine);
        assert!(applied(&h).is_empty());
        let ev = events_of(&h, ROOM_MAIN);
        assert!(of(&ev, "floor.given").is_empty() && of(&ev, "floor.spent").is_empty());
        assert!(
            requests(&ev)
                .iter()
                .all(|r| !r.user.contains("left today") && !r.tools.contains(&"give_floor".into()))
        );
    }
}
