//! Run-harness checkpoint *selection and birth* (plan Task 10; design §5.4,
//! §5.11).
//!
//! Ways it can fail, each covered below:
//! - A persona that never rewrites and only repeats its seed memories is
//!   not nominated after `stagnation_days`, is nominated a day early, or is
//!   nominated and judged stagnant without being retired the same tick (or
//!   retired or judged twice; v2 Task 4).
//! - A retirement is not replaced, is replaced twice, or the birth does not
//!   say which retirement it replaces (`caused_by`).
//! - A child's parents are not the two living non-moderators with the
//!   highest mean `rewrite_delta`; it inherits more than five distilled
//!   notes per parent; its v1 is not `blend` or its v2 not `random:<op>`;
//!   the blend or mutate call does not force its tool (D12); its tools are
//!   not the standard list.
//! - Too few parents does not fall back to a clone, a clone pool that is
//!   used up does not fall back to an immigrant, an immigrant is a seed
//!   already seated, or a resumed engine (empty library) cannot find one.
//!   v2 Task 2 (D53): the immigrant is a mix of two unseated seeds.
//! - `mutation_rate = 1` leaves a persona unmutated, or a mutation version
//!   lacks `by = {mutation, <op>, random}`.
//! - A vote counts the ballot of a persona that retired before it closed.
//! - A retired Moderator leaves a chair behind (v2.1 Task 7: none).
//! - A process stopped mid-tick computes vitality twice, retires twice or
//!   births twice when it resumes.
//! - Live projections differ from their replay.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, ByKind, Event};
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{BirthKind, EventKind, MemoryKind, Mutation, PersonaRetired};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, EngineError, RoomSetup};
use room_engine::personas::{STANDARD_TOOLS, load_seeds};
use room_llm::MockTransport;

fn start(h: &Harness, room: &str, cfg: &OuterConfig, mock: Arc<MockTransport>) -> Engine {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, mock, kill.clone(), None);
    Engine::start(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(room),
            rng_seed: 7,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap()
}

fn resume(h: &Harness, room: &str, cfg: &OuterConfig, mock: Arc<MockTransport>) -> Engine {
    // v0 Task 10 fix round 1: resume needs the seed library.
    let cfg = &room_e2e::with_seeds(cfg.clone());
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, mock, kill.clone(), None);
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

fn events(h: &Harness, room: &str) -> Vec<Event> {
    h.store.session_events(&SessionId::new(room)).unwrap()
}

fn living(h: &Harness, room: &str) -> Vec<String> {
    h.store
        .living_personas(&RoomId::new(room))
        .unwrap()
        .into_iter()
        .map(|p| p.persona_id.to_string())
        .collect()
}

fn kinds(ev: &[Event], name: &str) -> Vec<Event> {
    ev.iter()
        .filter(|e| e.body.name() == name)
        .cloned()
        .collect()
}

fn births(ev: &[Event]) -> Vec<(Event, room_core::kinds::PersonaBorn)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaBorn(b) if b.birth_kind != BirthKind::Seed => {
                Some((e.clone(), b.clone()))
            }
            _ => None,
        })
        .collect()
}

fn versions(ev: &[Event], persona: &str) -> Vec<room_core::kinds::PersonaVersioned> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaVersioned(v) if v.persona_id.as_str() == persona => Some(v.clone()),
            _ => None,
        })
        .collect()
}

fn retired(ev: &[Event]) -> Vec<(Event, PersonaRetired)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaRetired(r) => Some((e.clone(), r.clone())),
            _ => None,
        })
        .collect()
}

const MAIN: &str = "room-selection-birth";

fn main_cfg() -> OuterConfig {
    room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 1\n\
         [persona]\nstagnation_days = 2\nmutation_rate = 0.0\nmemory_retention_days = 1\n\
         [social]\nseed_memories = \"rich\"\n",
    )
}

#[tokio::test]
async fn selection_birth() {
    let h = Harness::new("selection_birth");
    let cfg = main_cfg();
    let mock = Arc::new(h.mock("selection_birth"));
    let mut engine = start(&h, MAIN, &cfg, mock.clone());
    assert_eq!(
        living(&h, MAIN),
        ["innovator", "moderator", "video-desk", "translator"]
    );

    // Day 1: everyone gets vitality; translator is stagnant once, not yet
    // nominated.
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h, MAIN);
    assert_eq!(kinds(&ev, "vitality.computed").len(), 4);
    assert!(kinds(&ev, "stagnation.nominated").is_empty());
    let day1 = h
        .store
        .vitality_on(&RoomId::new(MAIN), &PersonaId::new("translator"), 1)
        .unwrap()
        .unwrap();
    assert_eq!(day1.rewrite_delta, 0.0);
    assert_eq!(
        day1.memory_novelty, 0.0,
        "translator repeats its seed memories"
    );
    let inno = h
        .store
        .vitality_on(&RoomId::new(MAIN), &PersonaId::new("innovator"), 1)
        .unwrap()
        .unwrap();
    assert!(inno.rewrite_delta > 0.05);

    // Day 2: translator is nominated, judged stagnant and retired in the tick; the child's
    // blend call fails with HTTP 400 (not retried, final review I1) and the process stops mid-tick.
    assert!(engine.run(Some(1)).await.is_err());
    drop(engine);
    let ev = events(&h, MAIN);
    // v2 Task 4 (D45): nominated, judged stagnant, and only then retired.
    let flagged = kinds(&ev, "stagnation.nominated");
    assert_eq!(flagged.len(), 1);
    let EventKind::StagnationNominated(f) = &flagged[0].body else {
        unreachable!()
    };
    assert_eq!(
        (f.persona_id.as_str(), f.signal.days, flagged[0].day),
        ("translator", 2, Some(2))
    );
    let judged = kinds(&ev, "supervisor.judged");
    assert_eq!(judged.len(), 1);
    let ret = retired(&ev);
    assert_eq!(ret.len(), 1);
    assert_eq!(ret[0].1.persona_id.as_str(), "translator");
    assert_eq!(ret[0].1.reason, "stagnation");
    assert_eq!(ret[0].0.caused_by.as_ref(), Some(&judged[0].id));
    assert!(births(&ev).is_empty());
    let vit_before = kinds(&ev, "vitality.computed").len();
    assert_eq!(vit_before, 8);

    // Resume: the tick continues; nothing is computed, nominated, judged or retired
    // twice, and exactly one birth replaces the retirement.
    let mut engine = resume(&h, MAIN, &cfg, mock.clone());
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h, MAIN);
    assert_eq!(kinds(&ev, "vitality.computed").len(), vit_before);
    assert_eq!(kinds(&ev, "stagnation.nominated").len(), 1);
    assert_eq!(kinds(&ev, "supervisor.judged").len(), 1, "not judged twice");
    assert_eq!(retired(&ev).len(), 1);
    assert_eq!(
        kinds(&ev, "day.started").len(),
        2,
        "day 2 was not started again"
    );
    assert_eq!(
        kinds(&ev, "turn.spoken").len(),
        8,
        "day 2's turns were not taken again"
    );
    let born = births(&ev);
    assert_eq!(born.len(), 1);
    let (born_ev, child) = &born[0];
    assert_eq!(born_ev.caused_by.as_ref(), Some(&ret[0].0.id));
    assert_eq!(born_ev.day, Some(2));
    assert_eq!(child.birth_kind, BirthKind::Child);
    let mut parents: Vec<&str> = child.parents.iter().map(PersonaId::as_str).collect();
    parents.sort_unstable();
    assert_eq!(parents, ["innovator", "video-desk"]);
    assert_eq!(child.generation, 1);
    // The top distilled notes of each parent (one each here), copied as
    // the child's own notes that link their originals.
    assert!(child.inherited_memory_ids.len() <= 10);
    assert_eq!(child.inherited_memory_ids.len(), 2);
    let copies: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::MemoryWritten(m)
                if m.persona_id == child.persona_id && m.kind == MemoryKind::Distilled =>
            {
                Some(m.clone())
            }
            _ => None,
        })
        .collect();
    let links: Vec<String> = copies.iter().flat_map(|m| m.links.clone()).collect();
    let originals: Vec<String> = child
        .inherited_memory_ids
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(links, originals);
    for m in &copies {
        assert!(
            m.text.starts_with("What innovator kept") || m.text.starts_with("What video-desk kept")
        );
    }
    // v2.1 Task 2 (O-R4): plus the room's tools.
    let standard: Vec<String> = STANDARD_TOOLS.iter().map(|t| (*t).to_owned()).collect();
    assert_eq!(
        child.tools_allowed,
        room_tools::tools::with_room_tools(&standard)
    );
    assert_eq!(child.name, "Kestrel");
    let cv = versions(&ev, child.persona_id.as_str());
    assert_eq!(cv.len(), 2);
    assert_eq!((cv[0].version, &cv[0].mutation), (1, &Mutation::Blend));
    assert_eq!(cv[0].provenance.by.kind, ByKind::Birth);
    assert_eq!(cv[0].provenance.by.via, "blend");
    assert!(!cv[0].provenance.evidence.is_empty());
    let Mutation::Random(op) = &cv[1].mutation else {
        panic!("v2 is {:?}", cv[1].mutation)
    };
    assert_eq!(cv[1].version, 2);
    assert_eq!(cv[1].provenance.by.kind, ByKind::Mutation);
    assert_eq!(&cv[1].provenance.by.id, op);
    assert_eq!(cv[1].provenance.by.via, "random");
    assert_eq!(cv[1].provenance.reason, format!("random mutation: {op}"));
    // Two relationship stubs, one about each parent.
    let stubs: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::MemoryWritten(m)
                if m.persona_id == child.persona_id && m.kind == MemoryKind::Relationship =>
            {
                Some(m.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(stubs.len(), 2);
    assert!(
        stubs
            .iter()
            .all(|m| m.text.starts_with("I am the child of "))
    );
    // The structured calls force their tool (D12).
    for tool in ["blend", "mutate"] {
        let reqs: Vec<_> = ev
            .iter()
            .filter_map(|e| match &e.body {
                EventKind::ModelRequest(r) if r.body["tools"][0]["function"]["name"] == tool => {
                    Some(r.body.clone())
                }
                _ => None,
            })
            .collect();
        assert!(!reqs.is_empty(), "{tool}");
        for r in reqs {
            assert_eq!(r["tool_choice"]["function"]["name"], tool);
        }
    }

    // Day 3: the child takes part; the room is back to 3 non-moderators.
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let now = living(&h, MAIN);
    assert_eq!(now.len(), 4);
    assert!(now.contains(&child.persona_id.to_string()));
    assert!(!now.contains(&"translator".to_owned()));
    assert_eq!(now.iter().filter(|p| p.as_str() != "moderator").count(), 3);
    drop(engine);
    let ev = events(&h, MAIN);
    assert!(
        kinds(&ev, "reflection.failed").is_empty(),
        "every structured call succeeded"
    );
    h.assert_artifact(&RoomId::new(MAIN));
    h.assert_replay_equal();
}

// v2.1 Task 7 (A12): the Moderator is an ordinary persona and may be a
// parent, so a room of three always has two parents after one stagnation
// retirement. To reach the fallbacks, the Moderator retires before day 2
// (it stands in for an earlier stagnation retirement, as in
// `vote_majority_counts_living_at_close`).
fn retire_moderator(engine: &mut Engine) {
    let body = EventKind::PersonaRetired(PersonaRetired {
        persona_id: PersonaId::new("moderator"),
        reason: "stagnation".into(),
        day: 1,
    });
    engine
        .append(engine.event(Actor::system("evolution"), body).day(1))
        .unwrap();
}

#[tokio::test]
async fn birth_falls_back_when_one_parent() {
    const ROOM: &str = "room-birth-fallback";
    let h = Harness::new("birth_fallback");
    let mut cfg = room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n\
         [persona]\nstagnation_days = 2\nmutation_rate = 0.0\n\
         [social]\nseed_memories = \"rich\"\n",
    );
    let mock = Arc::new(h.mock("birth_fallback"));
    let mut engine = start(&h, ROOM, &cfg, mock.clone());
    assert_eq!(living(&h, ROOM), ["innovator", "moderator", "video-desk"]);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);

    // A resumed engine has no library in memory: it reads the seeds dir.
    cfg = room_e2e::with_seeds(cfg); // ruling D41: relative, resolved
    let mut engine = resume(&h, ROOM, &cfg, mock);
    retire_moderator(&mut engine); // v2.1 Task 7
    // Day 2: the room votes population to 4, then one non-moderator
    // retires (v2 final fix wave: one stagnation retirement a day; the
    // other is deferred). Three births (v2.1 Task 7: the Moderator retired
    // first): one parent → two clones, then (every retired persona cloned)
    // an immigrant.
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h, ROOM);
    let ret: Vec<String> = retired(&ev)
        .into_iter()
        .map(|(_, r)| r.persona_id.to_string())
        .collect();
    assert_eq!(ret, ["moderator", "innovator"]); // v2.1 Task 7: see retire_moderator
    assert_eq!(kinds(&ev, "stagnation.deferred").len(), 1);
    let born = births(&ev);
    let got: Vec<BirthKind> = born.iter().map(|(_, b)| b.birth_kind).collect();
    assert_eq!(
        got,
        [BirthKind::Clone, BirthKind::Clone, BirthKind::Immigrant]
    );
    let mut cloned: Vec<String> = born[..2]
        .iter()
        .map(|(_, b)| b.parents[0].to_string())
        .collect();
    cloned.sort();
    assert_eq!(cloned, ["innovator", "moderator"]);
    for (_, b) in &born[..2] {
        let orig = h
            .store
            .current_version(&RoomId::new(ROOM), &b.parents[0])
            .unwrap()
            .unwrap()
            .philosophy;
        let v = versions(&ev, b.persona_id.as_str());
        assert_eq!(v.len(), 1);
        assert_eq!(
            v[0].philosophy, orig,
            "a clone is the retired persona's last text"
        );
        assert_eq!(v[0].provenance.by.via, "clone");
        assert_eq!(b.generation, 1);
    }
    let (imm_ev, imm) = &born[2];
    assert!(imm.parents.is_empty());
    // v2 Task 2 (D53): a mixed newcomer, a blend of two library seeds
    // never seated here, with both seeds' tools.
    let library = load_seeds(&room_e2e::seeds_dir()).unwrap();
    assert_eq!(imm.seeds.len(), 2, "{:?}", imm.seeds);
    assert_eq!(imm.mix_fallback, None);
    for s in &imm.seeds {
        let seed = library
            .iter()
            .find(|l| &l.id == s)
            .expect("the immigrant's seeds are library seeds");
        assert!(!["innovator", "moderator", "video-desk"].contains(&seed.id.as_str()));
        for t in &seed.tools_allowed {
            assert!(imm.tools_allowed.contains(t), "{t}");
        }
    }
    assert!(!library.iter().any(|l| l.id == imm.persona_id));
    // The second birth replaces no retirement: v2 Task 2, as a child, a
    // mixed newcomer is then caused by its accepted blend call.
    let cause = imm_ev.caused_by.clone().expect("caused by its blend");
    assert!(
        ev.iter()
            .any(|e| e.id == cause
                && matches!(&e.body, EventKind::ToolCalled(t) if t.tool == "blend")),
        "the second birth replaces no retirement"
    );
    // The clones replace the retirements.
    let mut causes: Vec<_> = born[..2].iter().map(|(e, _)| e.caused_by.clone()).collect();
    causes.sort();
    let mut rids: Vec<_> = retired(&ev).into_iter().map(|(e, _)| Some(e.id)).collect();
    rids.sort();
    assert_eq!(causes, rids);
    assert_eq!(living(&h, ROOM).len(), 4);
    assert!(kinds(&ev, "reflection.failed").is_empty());
    h.assert_replay_equal();
}

#[tokio::test]
async fn forced_mutation_rate_one_mutates_everyone() {
    const ROOM: &str = "room-forced-mutation";
    let h = Harness::new("forced_mutation");
    let cfg = room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 1\n\
         [persona]\nstagnation_days = 2\nmutation_rate = 1.0\n\
         [social]\nseed_memories = \"rich\"\n",
    );
    let mock = Arc::new(h.mock("selection_birth"));
    let mut engine = start(&h, ROOM, &cfg, mock);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h, ROOM);
    for p in living(&h, ROOM) {
        let v = versions(&ev, &p);
        let last = v.last().unwrap();
        let Mutation::Random(op) = &last.mutation else {
            panic!("{p} was not mutated: {:?}", last.mutation)
        };
        assert_eq!(last.provenance.by.kind, ByKind::Mutation);
        assert_eq!(&last.provenance.by.id, op);
        assert_eq!(last.provenance.reason, format!("random mutation: {op}"));
        assert!(last.provenance.evidence.is_empty());
    }
    h.assert_replay_equal();
}

#[tokio::test]
async fn vote_majority_counts_living_at_close() {
    const ROOM: &str = "room-vote-living";
    let h = Harness::new("vote_living");
    let cfg = room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n\
         [persona]\nstagnation_days = 5\nmutation_rate = 0.0\n",
    );
    let mock = Arc::new(h.mock("vote_living"));
    let mut engine = start(&h, ROOM, &cfg, mock);
    // Day 1: innovator proposes, video-desk votes yes; the vote stays open
    // (innovator has not had a turn since its call).
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h, ROOM);
    assert_eq!(kinds(&ev, "vote.cast").len(), 1);
    assert!(kinds(&ev, "vote.closed").is_empty());
    // video-desk retires before the vote closes (stands in for a
    // stagnation retirement, which the other tests drive end to end).
    let body = EventKind::PersonaRetired(PersonaRetired {
        persona_id: PersonaId::new("video-desk"),
        reason: "stagnation".into(),
        day: 1,
    });
    engine
        .append(engine.event(Actor::system("evolution"), body).day(1))
        .unwrap();
    // Day 2: innovator's turn closes it; video-desk's yes no longer counts.
    // The room is short one persona, so the day-2 tick births one.
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h, ROOM);
    let closed = kinds(&ev, "vote.closed");
    assert_eq!(closed.len(), 1);
    let EventKind::VoteClosed(c) = &closed[0].body else {
        unreachable!()
    };
    assert_eq!((c.yes, c.no, c.abstain, c.passed), (0, 0, 2, false));
    h.assert_replay_equal();
}

#[tokio::test]
async fn retired_moderator_needs_no_hand_off() {
    const ROOM: &str = "room-chair-handoff";
    let h = Harness::new("chair_handoff");
    let cfg = room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 1\n\
         [persona]\nstagnation_days = 2\nmutation_rate = 0.0\n\
         [social]\nseed_memories = \"rich\"\n",
    );
    let mock = Arc::new(h.mock("chair_handoff"));
    let mut engine = start(&h, ROOM, &cfg, mock);
    assert_eq!(engine.run(Some(3)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h, ROOM);
    let ret = retired(&ev);
    assert_eq!(ret.len(), 1);
    assert_eq!(ret[0].1.persona_id.as_str(), "moderator");
    // v2.1 Task 7 (A12): there is no chair, so nothing is handed off and
    // the day goes on in beats.
    assert!(ev.iter().all(|e| !matches!(&e.body,
        EventKind::RuleApplied(r) if r.rule == "chair")));
    assert!(
        ev.iter()
            .any(|e| e.day == Some(3) && matches!(e.body, EventKind::TurnSpoken(_)))
    );
    // The replacement is a child of the two other non-moderators.
    let born = births(&ev);
    assert_eq!(born.len(), 1);
    let mut parents: Vec<&str> = born[0].1.parents.iter().map(PersonaId::as_str).collect();
    parents.sort_unstable();
    assert_eq!(parents, ["innovator", "video-desk"]); // v2.1 Task 7: beats change the ranking
    assert!(kinds(&ev, "reflection.failed").is_empty());
    drop(engine);
    h.assert_replay_equal();
}

/// A seeds dir holding only `ids` (copies of the repo's seed files).
fn seeds_subset(h: &Harness, ids: &[&str]) -> std::path::PathBuf {
    let dir = h.dir.path().join("seeds-subset");
    std::fs::create_dir_all(&dir).unwrap();
    for id in ids {
        let file = format!("{id}.json");
        std::fs::copy(room_e2e::seeds_dir().join(&file), dir.join(&file)).unwrap();
    }
    dir
}

/// `Engine::resume` against an explicit config (no `with_seeds`).
fn resume_with(
    h: &Harness,
    room: &str,
    cfg: &OuterConfig,
    mock: Arc<MockTransport>,
) -> Result<Engine, EngineError> {
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(cfg, mock, kill.clone(), None);
    Engine::resume(
        h.open_store(),
        cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(room),
    )
}

// Fix round 1 (ruling D14).
#[tokio::test]
async fn no_birth_possible_leaves_the_room_short() {
    // No parents, every retired persona cloned, no unseated seed in the
    // library: the room carries on below `population`; 3 are alive, so it
    // does not collapse (collapse is fewer than 2 living, design §5.2).
    const ROOM: &str = "room-birth-short";
    let h = Harness::new("birth_short");
    let mut cfg = room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n\
         [persona]\nstagnation_days = 2\nmutation_rate = 0.0\n\
         [social]\nseed_memories = \"rich\"\n",
    );
    let mock = Arc::new(h.mock("birth_fallback"));
    let mut engine = start(&h, ROOM, &cfg, mock.clone());
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    // The library is exactly the day-1 cast: nobody left to immigrate.
    let dir = seeds_subset(&h, &["innovator", "moderator", "video-desk"]);
    cfg.paths.seeds = Some(dir.display().to_string());
    let mut engine = resume_with(&h, ROOM, &cfg, mock).unwrap();
    retire_moderator(&mut engine); // v2.1 Task 7
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h, ROOM);
    let got: Vec<BirthKind> = births(&ev).iter().map(|(_, b)| b.birth_kind).collect();
    // v2 final fix wave: one stagnation retirement a day. v2.1 Task 7:
    // with the Moderator retired first, both retirements are cloned.
    assert_eq!(got, [BirthKind::Clone, BirthKind::Clone]);
    assert!(kinds(&ev, "room.collapsed").is_empty());
    assert_eq!(living(&h, ROOM).len(), 3);
    // The shortfall is recorded once.
    let short: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::RuleRejected(r) if r.rule == "population" => Some((e.clone(), r.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(short.len(), 1);
    assert_eq!(short[0].0.actor.id, "evolution");
    assert_eq!(short[0].1.patch["value"], 4);
    assert!(
        short[0]
            .1
            .reason
            .starts_with("population not reached: 3 living of 4"),
        "{}",
        short[0].1.reason
    );
    // v0 Task 11: the day report keeps the shortfall apart from rejected
    // patches and failed votes.
    let report = std::fs::read_to_string(h.dir.path().join(format!(
        "exports/{ROOM}/reports/day-{}.md",
        short[0].0.day.unwrap()
    )))
    .unwrap();
    let section = |head: &str| {
        let start = report.find(head).unwrap() + head.len();
        let rest = &report[start..];
        rest[..rest.find("\n#").unwrap_or(rest.len())].to_owned()
    };
    assert!(
        section("### Population shortfall\n").contains("- population not reached: 3 living of 4"),
        "{report}"
    );
    assert!(
        !section("### Rejected patches and failed votes\n").contains("population not reached"),
        "{report}"
    );
    h.assert_replay_equal();
}

// Fix round 1 (ruling D14).
#[tokio::test]
async fn resume_without_seeds_dir_is_refused() {
    const ROOM: &str = "room-no-seeds";
    let h = Harness::new("no_seeds");
    let cfg = main_cfg();
    let mock = Arc::new(h.mock("selection_birth"));
    drop(start(&h, ROOM, &cfg, mock.clone()));
    let before = h.store.last_seq().unwrap();
    assert!(cfg.paths.seeds.is_none());
    let err = resume_with(&h, ROOM, &cfg, mock.clone()).err().unwrap();
    assert!(matches!(err, EngineError::NoSeedsDir), "{err}");
    assert!(err.to_string().contains("paths.seeds"));
    // An unreadable dir is refused too.
    let mut bad = cfg.clone();
    bad.paths.seeds = Some(h.dir.path().join("nope").display().to_string());
    assert!(matches!(
        resume_with(&h, ROOM, &bad, mock).err().unwrap(),
        EngineError::Seed(_)
    ));
    assert_eq!(h.store.last_seq().unwrap(), before, "nothing was written");
}

// Fix round 1 (ruling D15).
#[tokio::test]
async fn birth_batch_failure_writes_nothing() {
    const ROOM: &str = "room-birth-atomic";
    let h = Harness::new("birth_atomic");
    let cfg = main_cfg();
    let mock = Arc::new(h.mock("selection_birth"));
    let mut engine = start(&h, ROOM, &cfg, mock.clone());
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    // Forced failure: `persona_0001`, the id the child will get, is taken
    // in this room, so the birth's `persona.born` is refused — after its
    // blend was accepted. v1 Task 1: persona ids are keyed by room, so the
    // squatter must be born here (another room may hold the same id); it
    // has no version, so it is never a living persona and never speaks.
    let squatter = EventKind::PersonaBorn(room_core::kinds::PersonaBorn {
        persona_id: PersonaId::new("persona_0001"),
        name: "Squatter".into(),
        birth_kind: BirthKind::Seed,
        parents: vec![],
        generation: 0,
        inherited_memory_ids: vec![],
        tools_allowed: vec![],
        model: None, // v2 Task 1
        model_origin: None,
        seeds: vec![], // v2 Task 2
        mix_fallback: None,
        origin: None,   // v2 Task 5
        genotype: None, // v2.2 Task 2
        expressed: None,
        inherited: None, // v2.2 Task 3
        mutation: None,
    });
    let squatter = engine
        .store
        .lock()
        .new_event(Actor::system("test"), squatter)
        .session(SessionId::new(ROOM));
    engine.append(squatter).unwrap();
    // Day 2: the first blend answers HTTP 400 (fixture; a 500 would be retried); resume.
    assert!(engine.run(Some(1)).await.is_err());
    drop(engine);
    let mut engine = resume(&h, ROOM, &cfg, mock.clone());
    // The blend is accepted, then the batch is refused as a whole.
    let err = engine.run(Some(1)).await.err().unwrap();
    assert!(matches!(err, EngineError::Store(_)), "{err}");
    drop(engine);
    let ev = events(&h, ROOM);
    let last = ev.last().unwrap();
    assert_eq!(
        last.body.name(),
        "tool.result",
        "the blend's result is the last event"
    );
    assert!(births(&ev).is_empty());
    assert!(
        !ev.iter().any(|e| matches!(&e.body,
            EventKind::PersonaVersioned(v) if v.persona_id.as_str().starts_with("persona_"))
            || matches!(&e.body,
            EventKind::MemoryWritten(m) if m.persona_id.as_str().starts_with("persona_"))),
        "no part of the birth was written"
    );
    let n = h.store.last_seq().unwrap();
    let dump = h.store.dump().unwrap();
    h.assert_replay_equal();
    // The next attempt births normally, under a fresh id, replacing the
    // same retirement.
    let mut engine = resume(&h, ROOM, &cfg, mock);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    assert!(h.store.last_seq().unwrap() > n);
    assert_ne!(h.store.dump().unwrap(), dump);
    let ev = events(&h, ROOM);
    let born = births(&ev);
    assert_eq!(born.len(), 1);
    assert_eq!(born[0].1.birth_kind, BirthKind::Child);
    assert_ne!(born[0].1.persona_id.as_str(), "persona_0001");
    let ret = retired(&ev);
    assert_eq!(born[0].0.caused_by.as_ref(), Some(&ret[0].0.id));
    assert_eq!(versions(&ev, born[0].1.persona_id.as_str()).len(), 2);
    h.assert_replay_equal();
}

// Fix round 1: one stagnation window.
#[tokio::test]
async fn stagnation_window_is_one_number() {
    const ROOM: &str = "room-window";
    let h = Harness::new("window_mirror");
    let cfg = room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n\
         [persona]\nstagnation_days = 5\nmutation_rate = 0.0\n",
    );
    let mock = Arc::new(h.mock("window_mirror"));
    let mut engine = start(&h, ROOM, &cfg, mock);
    // Day 1: innovator proposes stagnation_days = 4, two vote yes; day 2's
    // first turn closes it.
    assert_eq!(engine.run(Some(2)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let room = RoomId::new(ROOM);
    let (_, scalar) = h
        .store
        .current_rule(&room, "stagnation_days")
        .unwrap()
        .unwrap();
    let (_, object) = h.store.current_rule(&room, "stagnation").unwrap().unwrap();
    assert_eq!(scalar, 4);
    assert_eq!(object["days"], 4, "the stagnation rule follows");
    let ev = events(&h, ROOM);
    let mirror: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::RuleApplied(r) if r.provenance.by.via == "mirror" => Some(r.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(mirror.len(), 1);
    assert_eq!(mirror[0].rule, "stagnation");
    h.assert_replay_equal();
}
