//! Run-harness checkpoint *selection and birth* (plan Task 10; design §5.4,
//! §5.11).
//!
//! Ways it can fail, each covered below:
//! - A persona that never rewrites and only repeats its seed memories is
//!   not flagged after `stagnation_days`, is flagged a day early, or is
//!   flagged without being retired the same tick (or retired twice).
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
//! - `mutation_rate = 1` leaves a persona unmutated, or a mutation version
//!   lacks `by = {mutation, <op>, random}`.
//! - A vote counts the ballot of a persona that retired before it closed.
//! - A retired Moderator keeps the chair.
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
use room_engine::engine::{Engine, RoomSetup};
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
    // flagged.
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h, MAIN);
    assert_eq!(kinds(&ev, "vitality.computed").len(), 4);
    assert!(kinds(&ev, "stagnation.flagged").is_empty());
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

    // Day 2: translator is flagged and retired in the tick; the child's
    // blend call fails with HTTP 500 and the process stops mid-tick.
    assert!(engine.run(Some(1)).await.is_err());
    drop(engine);
    let ev = events(&h, MAIN);
    let flagged = kinds(&ev, "stagnation.flagged");
    assert_eq!(flagged.len(), 1);
    let EventKind::StagnationFlagged(f) = &flagged[0].body else {
        unreachable!()
    };
    assert_eq!(
        (f.persona_id.as_str(), f.days, flagged[0].day),
        ("translator", 2, Some(2))
    );
    let ret = retired(&ev);
    assert_eq!(ret.len(), 1);
    assert_eq!(ret[0].1.persona_id.as_str(), "translator");
    assert_eq!(ret[0].1.reason, "stagnation");
    assert_eq!(ret[0].0.caused_by.as_ref(), Some(&flagged[0].id));
    assert!(births(&ev).is_empty());
    let vit_before = kinds(&ev, "vitality.computed").len();
    assert_eq!(vit_before, 8);

    // Resume: the tick continues; nothing is computed, flagged or retired
    // twice, and exactly one birth replaces the retirement.
    let mut engine = resume(&h, MAIN, &cfg, mock.clone());
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    let ev = events(&h, MAIN);
    assert_eq!(kinds(&ev, "vitality.computed").len(), vit_before);
    assert_eq!(kinds(&ev, "stagnation.flagged").len(), 1);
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
    assert_eq!(child.tools_allowed, STANDARD_TOOLS);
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
    cfg.paths.seeds = Some(room_e2e::seeds_dir().display().to_string());
    let mut engine = resume(&h, ROOM, &cfg, mock);
    // Day 2: the room votes population to 4, then both non-moderators
    // retire. Three births: no parents → clone, clone, then (every retired
    // persona cloned) an immigrant.
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let ev = events(&h, ROOM);
    let ret: Vec<String> = retired(&ev)
        .into_iter()
        .map(|(_, r)| r.persona_id.to_string())
        .collect();
    assert_eq!(ret, ["innovator", "video-desk"]);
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
    assert_eq!(cloned, ["innovator", "video-desk"]);
    for (_, b) in &born[..2] {
        let orig = h
            .store
            .current_version(&b.parents[0])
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
    let seed = load_seeds(&room_e2e::seeds_dir())
        .unwrap()
        .into_iter()
        .find(|s| s.id == imm.persona_id)
        .expect("the immigrant is a library seed");
    assert!(!["innovator", "moderator", "video-desk"].contains(&seed.id.as_str()));
    assert_eq!(imm.tools_allowed, seed.tools_allowed);
    assert_eq!(
        imm_ev.caused_by, None,
        "the third birth replaces no retirement"
    );
    // The first two births each replace one retirement.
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
async fn retired_moderator_hands_off_the_chair() {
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
    // video-desk had the highest relational_shift on day 2.
    let applied: Vec<_> = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::RuleApplied(r) if r.rule == "chair" && r.from_version.is_some() => {
                Some((e.clone(), r.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(applied.len(), 1);
    let (applied_ev, rule) = &applied[0];
    assert_eq!(rule.value["moderator_id"], "video-desk");
    assert_eq!(rule.provenance.by.kind, ByKind::System);
    assert_eq!(rule.provenance.by.id, "chair");
    assert_eq!(rule.provenance.by.via, "handoff");
    assert_eq!(applied_ev.caused_by.as_ref(), Some(&ret[0].0.id));
    // On day 3 video-desk speaks last.
    let last_day3 = ev
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::TurnSpoken(t) if e.day == Some(3) => Some(t.persona_id.to_string()),
            _ => None,
        })
        .next_back()
        .unwrap();
    assert_eq!(last_day3, "video-desk");
    // The replacement is a child of the two other non-moderators.
    let born = births(&ev);
    assert_eq!(born.len(), 1);
    let mut parents: Vec<&str> = born[0].1.parents.iter().map(PersonaId::as_str).collect();
    parents.sort_unstable();
    assert_eq!(parents, ["innovator", "translator"]);
    assert!(kinds(&ev, "reflection.failed").is_empty());
    drop(engine);
    h.assert_replay_equal();
}

#[tokio::test]
async fn no_birth_possible_collapses_the_room() {
    // Review Focus 5: no parents, every retired persona cloned, and no seed
    // to draw (a resumed engine with no `paths.seeds`) → room.collapsed.
    const ROOM: &str = "room-birth-collapse";
    let h = Harness::new("birth_collapse");
    let cfg = room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n\
         [persona]\nstagnation_days = 2\nmutation_rate = 0.0\n\
         [social]\nseed_memories = \"rich\"\n",
    );
    let mock = Arc::new(h.mock("birth_fallback"));
    let mut engine = start(&h, ROOM, &cfg, mock.clone());
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    assert!(cfg.paths.seeds.is_none());
    let mut engine = resume(&h, ROOM, &cfg, mock);
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Collapsed);
    drop(engine);
    let ev = events(&h, ROOM);
    let got: Vec<BirthKind> = births(&ev).iter().map(|(_, b)| b.birth_kind).collect();
    assert_eq!(got, [BirthKind::Clone, BirthKind::Clone]);
    let collapsed = kinds(&ev, "room.collapsed");
    assert_eq!(collapsed.len(), 1);
    let EventKind::RoomCollapsed(c) = &collapsed[0].body else {
        unreachable!()
    };
    assert_eq!(c.living, 3);
    assert!(c.reason.contains("no unseated seed"), "{}", c.reason);
    // The day still ended; the collapse is an outcome, not an error.
    assert_eq!(kinds(&ev, "day.ended").len(), 2);
    h.assert_replay_equal();
}
