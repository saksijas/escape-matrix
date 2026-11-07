//! Genes of character at birth, and the upgrade (v2.2 Task 2; design v2.2
//! G3, G10, G11, G13, G14, G15).
//!
//! Ways it can fail, each covered below:
//! - A founder's first allele is not its own seed atom, its second is not a
//!   library atom of the same kind, a kind is missing, the expressed allele
//!   is not its own seed atom (final review I1: the drawn copy is always
//!   hidden, even when it is stronger), or the draw is not reproducible
//!   from the room seed.
//! - A founder's philosophy is not its seed text.
//! - A clone's genotype or expressed set differs from its original's.
//! - The upgrade records a genotype twice for one persona (resumed twice),
//!   skips a living persona, records one for a retired persona, gives a
//!   seed-born persona something other than what a founder would carry, or
//!   touches a philosophy.
//! - A child does not take its nearest seed ancestor's alleles, or its
//!   basis does not name that ancestor.
//! - A room without a library records a genotype, or its `room.started`
//!   snapshot gains `paths.traits`.
//! - An unreadable library is found after something was written.
//! - A trait atom id reaches a prompt (G15).
//! - Live projections differ from their replay.

use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{ActorKind, Event};
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::kinds::{BirthKind, EventKind, PersonaBorn, PersonaGenotypeRecorded};
use room_core::traits::{TraitKind, TraitLibrary};
use room_e2e::{Harness, NoSearch};
use room_engine::day::DayOutcome;
use room_engine::engine::{Engine, EngineError, RoomSetup};
use room_engine::genotype::{BASIS_ANCESTOR, BASIS_SEED};
use room_engine::personas::load_seeds;
use room_llm::MockTransport;
use room_store::PersonaGenes;

const SEED: u64 = 7;

fn library() -> TraitLibrary {
    TraitLibrary::load(&room_e2e::traits_dir()).unwrap()
}

fn start(
    h: &Harness,
    room: &str,
    cfg: &OuterConfig,
    mock: Arc<MockTransport>,
) -> Result<Engine, EngineError> {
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
            rng_seed: SEED,
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
}

fn resume(h: &Harness, room: &str, cfg: &OuterConfig, mock: Arc<MockTransport>) -> Engine {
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

fn borns(ev: &[Event]) -> Vec<PersonaBorn> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaBorn(b) => Some(b.clone()),
            _ => None,
        })
        .collect()
}

fn recorded(ev: &[Event]) -> Vec<(Event, PersonaGenotypeRecorded)> {
    ev.iter()
        .filter_map(|e| match &e.body {
            EventKind::PersonaGenotypeRecorded(r) => Some((e.clone(), r.clone())),
            _ => None,
        })
        .collect()
}

fn living(h: &Harness, room: &str) -> Vec<PersonaId> {
    h.store
        .living_personas(&RoomId::new(room))
        .unwrap()
        .into_iter()
        .map(|p| p.persona_id)
        .collect()
}

fn genes(h: &Harness, room: &str, id: &PersonaId) -> Option<PersonaGenes> {
    h.store.persona_genotype(&RoomId::new(room), id).unwrap()
}

fn philosophy(h: &Harness, room: &str, id: &PersonaId) -> (u32, String) {
    let v = h
        .store
        .current_version(&RoomId::new(room), id)
        .unwrap()
        .unwrap();
    (v.version, v.philosophy)
}

/// G15: no trait atom id appears in any recorded model request.
fn assert_no_atom_in_prompts(ev: &[Event], lib: &TraitLibrary) {
    for e in ev {
        if let EventKind::ModelRequest(_) = &e.body {
            let json = serde_json::to_string(e).unwrap();
            for a in lib.atoms() {
                assert!(!json.contains(&a.id), "{} reached a prompt", a.id);
            }
        }
    }
}

/// G11 (final review I1): a seed founder's genes. Returns how many kinds
/// hide a drawn copy stronger than the expressed seed atom.
fn assert_founder(
    lib: &TraitLibrary,
    seed: &str,
    genotype: &room_core::traits::Genotype,
    expressed: &room_core::traits::Expressed,
) -> usize {
    let mut stronger_hidden = 0;
    assert_eq!(genotype.len(), TraitKind::ALL.len(), "{seed}: every kind");
    assert_eq!(expressed.len(), TraitKind::ALL.len());
    for kind in TraitKind::ALL {
        let [a, b] = &genotype[&kind];
        assert_eq!(
            a,
            &format!("seed.{seed}.{}", kind.as_str()),
            "the first allele is the seed's own atom"
        );
        let rec = lib.get(b).expect("the second allele is a library atom");
        assert_eq!(rec.kind, kind, "{b} is of kind {}", kind.as_str());
        assert_eq!(
            &expressed[&kind],
            a,
            "{seed} {}: its own seed atom is expressed, the drawn copy hidden",
            kind.as_str()
        );
        if rec.base_strength > lib.get(a).unwrap().base_strength {
            stronger_hidden += 1;
        }
    }
    stronger_hidden
}

#[tokio::test]
async fn founder_carries_seed_atoms_and_a_recessive() {
    const ROOM: &str = "room-genotype-founders";
    let h = Harness::new("genotype_founders");
    let cfg = room_e2e::with_traits(room_e2e::mock_config("[world]\npopulation = 4\n"));
    let mock = Arc::new(h.mock("harness_smoke"));
    drop(start(&h, ROOM, &cfg, mock).unwrap());
    let lib = library();
    let seeds = load_seeds(&room_e2e::seeds_dir()).unwrap();
    let ev = events(&h, ROOM);
    let born = borns(&ev);
    assert_eq!(born.len(), 4);
    let (mut recessives, mut stronger_hidden) = (0, 0);
    for b in &born {
        assert_eq!(b.birth_kind, BirthKind::Seed);
        let (g, x) = (b.genotype.clone().unwrap(), b.expressed.clone().unwrap());
        stronger_hidden += assert_founder(&lib, b.persona_id.as_str(), &g, &x);
        recessives += g.values().filter(|[a, b]| a != b).count();
        // The projection holds exactly what the birth recorded.
        let row = genes(&h, ROOM, &b.persona_id).unwrap();
        assert_eq!((row.genotype, row.expressed, row.basis), (g, x, None));
        // The founder's philosophy stays its seed text.
        let seed = seeds.iter().find(|s| s.id == b.persona_id).unwrap();
        assert_eq!(
            philosophy(&h, ROOM, &b.persona_id),
            (1, seed.philosophy.clone())
        );
    }
    assert!(recessives > 0, "founders carry hidden alleles");
    // Final review I1: strength never overrides a founder's seed atom.
    assert!(stronger_hidden > 0, "some hidden copy is the stronger one");
    assert!(recorded(&ev).is_empty(), "founders need no upgrade");
    // The room records where its library is, as written.
    let EventKind::RoomStarted(s) = &ev[0].body else {
        unreachable!()
    };
    assert_eq!(s.config["paths"]["traits"], "seeds/traits");

    // The same seed draws the same genes in another room.
    let h2 = Harness::new("genotype_founders_again");
    drop(start(&h2, ROOM, &cfg, Arc::new(h2.mock("harness_smoke"))).unwrap());
    assert_eq!(borns(&events(&h2, ROOM)), born);
    // And a different seed draws differently.
    let h3 = Harness::new("genotype_founders_other");
    let kill = h3.kill_switch();
    let router =
        room_e2e::mock_router(&cfg, Arc::new(h3.mock("harness_smoke")), kill.clone(), None);
    drop(
        Engine::start(
            h3.open_store(),
            &cfg,
            router,
            Arc::new(NoSearch),
            kill,
            RoomSetup {
                room_id: RoomId::new(ROOM),
                rng_seed: SEED + 1,
                seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
                nudge: None,
            },
        )
        .unwrap(),
    );
    let fixed = PersonaId::new("moderator");
    let a = genes(&h, ROOM, &fixed).unwrap().genotype;
    let b = genes(&h3, ROOM, &fixed).unwrap().genotype;
    assert_ne!(a, b, "the recessive draw follows the room seed");

    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn clone_copies_genotype() {
    // The `birth_fallback` scenario (selection_birth.rs), with a library:
    // day 2 retires the Moderator and Innovator, both cloned, then a mixed
    // newcomer arrives. v2.2 Task 3: its fixture `genotype_clone` answers
    // the newcomer's call with `compose` (it is composed from its genes).
    const ROOM: &str = "room-genotype-clone";
    let h = Harness::new("genotype_clone");
    let cfg = room_e2e::with_traits(room_e2e::mock_config(
        "[world]\npopulation = 3\nrounds_per_day = 1\n\
         [persona]\nstagnation_days = 2\nmutation_rate = 0.0\n\
         [social]\nseed_memories = \"rich\"\n",
    ));
    let mock = Arc::new(h.mock("genotype_clone"));
    let mut engine = start(&h, ROOM, &cfg, mock.clone()).unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let mut engine = resume(&h, ROOM, &cfg, mock.clone());
    let body = EventKind::PersonaRetired(room_core::kinds::PersonaRetired {
        persona_id: PersonaId::new("moderator"),
        reason: "stagnation".into(),
        day: 1,
    });
    engine
        .append(
            engine
                .event(room_core::event::Actor::system("evolution"), body)
                .day(1),
        )
        .unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);

    let ev = events(&h, ROOM);
    let born = borns(&ev);
    let clones: Vec<&PersonaBorn> = born
        .iter()
        .filter(|b| b.birth_kind == BirthKind::Clone)
        .collect();
    assert_eq!(clones.len(), 2);
    for c in clones {
        let orig = genes(&h, ROOM, &c.parents[0]).unwrap();
        assert_eq!(
            c.genotype.as_ref(),
            Some(&orig.genotype),
            "the original's genotype"
        );
        assert_eq!(
            c.expressed.as_ref(),
            Some(&orig.expressed),
            "and its expressed set"
        );
        let row = genes(&h, ROOM, &c.persona_id).unwrap();
        assert_eq!(
            (row.genotype, row.expressed),
            (orig.genotype, orig.expressed)
        );
    }
    // v2.2 Task 3: the mixed newcomer is born with genes inherited from
    // its two seeds, so the next resume records nothing.
    let imm = born
        .iter()
        .find(|b| b.birth_kind == BirthKind::Immigrant)
        .unwrap();
    assert_eq!(imm.seeds.len(), 2, "a mixed newcomer");
    let lib = library();
    // The seeds' genotypes never depend on strength (final review I1:
    // nor does a seed's expression).
    let inherited = imm.inherited.clone().unwrap();
    for kind in TraitKind::ALL {
        for (i, seed) in imm.seeds.iter().enumerate() {
            let g = room_engine::genotype::seed_genes(&lib, SEED, seed.as_str());
            assert!(g.genotype[&kind].contains(&inherited[&kind][i]));
        }
    }
    let row = genes(&h, ROOM, &imm.persona_id).unwrap();
    assert_eq!(Some(row.genotype), imm.genotype.clone());
    drop(resume(&h, ROOM, &cfg, mock));
    let ev = events(&h, ROOM);
    assert!(recorded(&ev).is_empty(), "every birth carried its genes");
    assert_no_atom_in_prompts(&ev, &lib);

    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn upgrade_records_genotype_once() {
    const ROOM: &str = "room-genotype-upgrade";
    let h = Harness::new("genotype_upgrade");
    let old = room_e2e::mock_config("[world]\npopulation = 4\n");
    let mock = Arc::new(h.mock("harness_smoke"));
    drop(start(&h, ROOM, &old, mock.clone()).unwrap());
    let before: Vec<(u32, String)> = living(&h, ROOM)
        .iter()
        .map(|id| philosophy(&h, ROOM, id))
        .collect();
    assert!(recorded(&events(&h, ROOM)).is_empty());

    // Resumed twice with a library: one genotype per living persona.
    let cfg = room_e2e::with_traits(old.clone());
    drop(resume(&h, ROOM, &cfg, mock.clone()));
    drop(resume(&h, ROOM, &cfg, mock.clone()));
    let ev = events(&h, ROOM);
    let rec = recorded(&ev);
    let ids: Vec<PersonaId> = rec.iter().map(|(_, r)| r.persona_id.clone()).collect();
    assert_eq!(ids, living(&h, ROOM), "exactly one each, in seating order");
    // Both after the first resume, none after the second.
    let resumed: Vec<u64> = ev
        .iter()
        .filter(|e| e.body.name() == "room.resumed")
        .map(|e| e.seq)
        .collect();
    assert_eq!(resumed.len(), 2);
    assert!(
        rec.iter()
            .all(|(e, _)| e.seq > resumed[0] && e.seq < resumed[1])
    );

    // A seed-born persona carries what a founder of the same room would.
    let h2 = Harness::new("genotype_upgrade_founders");
    drop(start(&h2, ROOM, &cfg, Arc::new(h2.mock("harness_smoke"))).unwrap());
    for (e, r) in &rec {
        assert_eq!(
            (e.actor.kind, e.actor.id.as_str()),
            (ActorKind::System, "genes")
        );
        assert_eq!(r.basis, BASIS_SEED);
        // Final review I1: it keeps its own seed atoms expressed.
        assert_founder(&library(), r.persona_id.as_str(), &r.genotype, &r.expressed);
        let founder = genes(&h2, ROOM, &r.persona_id).unwrap();
        assert_eq!(
            (&r.genotype, &r.expressed),
            (&founder.genotype, &founder.expressed)
        );
        let row = genes(&h, ROOM, &r.persona_id).unwrap();
        assert_eq!(row.basis.as_deref(), Some(BASIS_SEED));
    }
    // The philosophy text is untouched.
    let after: Vec<(u32, String)> = living(&h, ROOM)
        .iter()
        .map(|id| philosophy(&h, ROOM, id))
        .collect();
    assert_eq!(after, before);

    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn upgrade_child_takes_nearest_seed_ancestor() {
    // The `selection_birth` scenario (selection_birth.rs) without a
    // library: translator retires on day 2 and a child of innovator and
    // video-desk replaces it. Then the room resumes with a library.
    const ROOM: &str = "room-selection-birth";
    let h = Harness::new("genotype_child_upgrade");
    let old = room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 1\n\
         [persona]\nstagnation_days = 2\nmutation_rate = 0.0\nmemory_retention_days = 1\n\
         [social]\nseed_memories = \"rich\"\n",
    );
    let mock = Arc::new(h.mock("selection_birth"));
    let mut engine = start(&h, ROOM, &old, mock.clone()).unwrap();
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    assert!(engine.run(Some(1)).await.is_err());
    drop(engine);
    let mut engine = resume(&h, ROOM, &old, mock.clone());
    assert_eq!(engine.run(Some(1)).await.unwrap(), DayOutcome::Completed);
    drop(engine);
    let child = borns(&events(&h, ROOM))
        .into_iter()
        .find(|b| b.birth_kind == BirthKind::Child)
        .expect("a child was born");
    let child_text = philosophy(&h, ROOM, &child.persona_id);

    let cfg = room_e2e::with_traits(old);
    drop(resume(&h, ROOM, &cfg, mock));
    let ev = events(&h, ROOM);
    let rec = recorded(&ev);
    assert_eq!(
        rec.iter()
            .map(|(_, r)| r.persona_id.clone())
            .collect::<Vec<_>>(),
        living(&h, ROOM),
        "every living persona once; the retired translator none"
    );
    assert!(genes(&h, ROOM, &PersonaId::new("translator")).is_none());
    let (_, c) = rec
        .iter()
        .find(|(_, r)| r.persona_id == child.persona_id)
        .unwrap();
    let ancestor = &child.parents[0];
    assert_eq!(c.basis, format!("{BASIS_ANCESTOR}{ancestor}"));
    let anc = genes(&h, ROOM, ancestor).unwrap();
    assert_eq!(anc.basis.as_deref(), Some(BASIS_SEED));
    assert_eq!((&c.genotype, &c.expressed), (&anc.genotype, &anc.expressed));
    // Final review I1: so it expresses the ancestor's seed atoms.
    assert_founder(&library(), ancestor.as_str(), &c.genotype, &c.expressed);
    assert_eq!(philosophy(&h, ROOM, &child.persona_id), child_text);
    assert_no_atom_in_prompts(&ev, &library());

    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn no_library_no_genotype() {
    const ROOM: &str = "room-genotype-none";
    let h = Harness::new("genotype_none");
    let cfg = room_e2e::mock_config("[world]\npopulation = 3\n");
    let mock = Arc::new(h.mock("harness_smoke"));
    drop(start(&h, ROOM, &cfg, mock.clone()).unwrap());
    drop(resume(&h, ROOM, &cfg, mock));
    let ev = events(&h, ROOM);
    for b in borns(&ev) {
        assert_eq!((b.genotype, b.expressed), (None, None));
        assert!(genes(&h, ROOM, &b.persona_id).is_none());
    }
    assert!(recorded(&ev).is_empty());
    let EventKind::RoomStarted(s) = &ev[0].body else {
        unreachable!()
    };
    assert!(
        s.config["paths"].get("traits").is_none(),
        "absent stays absent"
    );
    for e in &ev {
        let line = serde_json::to_string(e).unwrap();
        assert!(
            !line.contains(r#""genotype":"#) && !line.contains(r#""expressed":"#),
            "{line}"
        );
    }
    h.assert_replay_equal();
}

#[tokio::test]
async fn unreadable_library_is_refused_before_any_write() {
    const ROOM: &str = "room-genotype-bad";
    let h = Harness::new("genotype_bad");
    let mut cfg = room_e2e::mock_config("[world]\npopulation = 3\n");
    cfg.paths.traits = Some(h.dir.path().join("nope").display().to_string());
    let err = start(&h, ROOM, &cfg, Arc::new(h.mock("harness_smoke")))
        .err()
        .unwrap();
    assert!(matches!(err, EngineError::Traits(_)), "{err}");
    assert!(h.store.events(None).unwrap().is_empty());

    let good = room_e2e::mock_config("[world]\npopulation = 3\n");
    drop(start(&h, ROOM, &good, Arc::new(h.mock("harness_smoke"))).unwrap());
    let n = h.store.events(None).unwrap().len();
    let cfg = room_e2e::with_seeds(cfg);
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("harness_smoke")), kill.clone(), None);
    let err = Engine::resume(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomId::new(ROOM),
    )
    .err()
    .unwrap();
    assert!(matches!(err, EngineError::Traits(_)), "{err}");
    assert_eq!(h.store.events(None).unwrap().len(), n);
}
