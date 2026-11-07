//! Dominance evolves with survival (v2.2 Task 4; design v2.2 G5, G9, G10).
//!
//! An atom's strength in a room is derived from the room's events only:
//! `base_strength`, +0.05 per carrier kept by a supervisor verdict
//! (`evolving`) or listed as a parent in `persona.born`, −0.05 per carrier
//! retired, clamped to 0.05..0.95 at every step, in event order. Each
//! scenario starts a room with the library, appends the judgement events
//! a tick would (or runs a real birth) and reads the store's strengths.
//!
//! Ways it can fail, each covered below:
//! - A survival, a parenthood or a retirement moves nothing, moves the
//!   wrong atoms (a non-carrier's, or only the expressed ones), or moves
//!   by the wrong step; a `stagnant` verdict lifts its persona.
//! - Two parents carrying one atom count once, or an atom held in both
//!   alleles of one genotype counts twice.
//! - The clamp is missing, applied only at the end (so saturated steps are
//!   banked and later undone), or a step moves an atom the other way.
//! - Strengths differ between the live store and a replay of its events,
//!   or depend on anything but the event log.
//! - A newborn is still expressed by `base_strength` after strengths have
//!   drifted, or by strengths that include its own birth.
//! - (G15: no strength reaches a prompt; the strength is never formatted
//!   into text. Task 5's global prompt test covers it.)

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, By, ByKind, Event, Provenance};
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::json::Finite;
use room_core::kinds::{
    BirthKind, EventKind, PersonaBorn, PersonaRetired, RuleApplied, SupervisorJudged,
    SupervisorVerdict, VitalityComputed,
};
use room_core::traits::{Genotype, TraitKind, TraitLibrary};
use room_e2e::{Harness, NoSearch};
use room_engine::birth;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::personas::load_seeds;
use room_store::{StrengthAsOf, rebuild};
use serde_json::{Value, json};

const ROOM: &str = "room-strength";
/// The room seed of every scenario (as in inheritance.rs). With seed 9 the
/// child of [`stronger_after_drift_is_expressed`] has kinds whose base
/// strengths favour the allele of the parent that did not survive.
const SEED: u64 = 9;
const STEP: f64 = 0.05;

fn library() -> TraitLibrary {
    TraitLibrary::load(&room_e2e::traits_dir()).unwrap()
}

fn cfg() -> OuterConfig {
    room_e2e::with_traits(room_e2e::mock_config(
        "[world]\npopulation = 4\n[persona]\nmutation_rate = 0.0\n",
    ))
}

fn start(h: &Harness) -> Engine {
    let cfg = cfg();
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("inheritance")), kill.clone(), None);
    Engine::start(
        h.open_store(),
        &cfg,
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

fn vitality(engine: &mut Engine, id: &PersonaId, delta: f64) {
    let body = EventKind::VitalityComputed(VitalityComputed {
        persona_id: id.clone(),
        rewrite_delta: Finite::new(delta).unwrap(),
        memory_novelty: Finite::new(0.5).unwrap(),
        relational_shift: Finite::new(0.0).unwrap(),
    });
    engine
        .append(engine.event_now(Actor::system("test"), body))
        .unwrap();
}

/// A supervisor verdict on `id`, as `supervisor::judged` records it, on
/// sim day `day` (one verdict per persona per day).
fn verdict(engine: &mut Engine, id: &PersonaId, v: SupervisorVerdict, day: u32) {
    let body = EventKind::SupervisorJudged(SupervisorJudged {
        persona_id: id.clone(),
        verdict: v,
        reason: "test".into(),
    });
    engine
        .append(engine.event(Actor::system("supervisor"), body).day(day))
        .unwrap();
}

/// A retirement, as the evolution tick records it.
fn retire(engine: &mut Engine, id: &PersonaId) {
    let day = engine.day;
    let body = EventKind::PersonaRetired(PersonaRetired {
        persona_id: id.clone(),
        reason: "stagnation".into(),
        day,
    });
    engine
        .append(engine.event(Actor::system("evolution"), body).day(day))
        .unwrap();
}

fn living(engine: &Engine) -> Vec<PersonaId> {
    engine
        .store
        .lock()
        .living_personas(&engine.room_id)
        .unwrap()
        .into_iter()
        .map(|p| p.persona_id)
        .collect()
}

fn events(h: &Harness) -> Vec<Event> {
    h.store.session_events(&SessionId::new(ROOM)).unwrap()
}

fn born_event(h: &Harness, id: &PersonaId) -> (u64, PersonaBorn) {
    events(h)
        .iter()
        .find_map(|e| match &e.body {
            EventKind::PersonaBorn(b) if &b.persona_id == id => Some((e.seq, b.clone())),
            _ => None,
        })
        .unwrap()
}

fn genotype(h: &Harness, id: &PersonaId) -> Genotype {
    h.store
        .persona_genotype(&RoomId::new(ROOM), id)
        .unwrap()
        .unwrap()
        .genotype
}

/// The atoms `g` carries, each once (expressed or not).
fn carried(g: &Genotype) -> BTreeSet<String> {
    g.values().flatten().cloned().collect()
}

fn strengths(h: &Harness, lib: &TraitLibrary) -> BTreeMap<String, f64> {
    h.store.trait_strengths(&RoomId::new(ROOM), lib).unwrap()
}

fn base(lib: &TraitLibrary) -> BTreeMap<String, f64> {
    lib.atoms()
        .iter()
        .map(|a| (a.id.clone(), a.base_strength))
        .collect()
}

/// `prev` with each carrier's atoms moved by `delta` (no clamp: the
/// scenarios that use this stay well inside 0.05..0.95).
fn moved(
    prev: &BTreeMap<String, f64>,
    carriers: &[&Genotype],
    delta: f64,
) -> BTreeMap<String, f64> {
    let mut next = prev.clone();
    for g in carriers {
        for atom in carried(g) {
            *next.get_mut(&atom).unwrap() += delta;
        }
    }
    next
}

#[track_caller]
fn assert_close(actual: &BTreeMap<String, f64>, expected: &BTreeMap<String, f64>) {
    assert_eq!(
        actual.keys().collect::<Vec<_>>(),
        expected.keys().collect::<Vec<_>>(),
        "every library atom has a strength"
    );
    for (id, a) in actual {
        let e = expected[id];
        assert!((a - e).abs() < 1e-9, "{id}: strength {a}, expected {e}");
    }
}

/// Births a child of the two personas with the highest vitality.
async fn child_of(engine: &mut Engine, a: &PersonaId, b: &PersonaId) -> PersonaId {
    force_rule(
        engine,
        "birth",
        json!({"child": 1.0, "clone": 0.0, "immigrant": 0.0}),
    );
    vitality(engine, a, 0.9);
    vitality(engine, b, 0.8);
    let (child, kind) = birth::one(engine, None).await.unwrap().unwrap();
    assert_eq!(kind, BirthKind::Child);
    child
}

#[tokio::test]
async fn strength_rises_with_survival_and_parenthood() {
    let h = Harness::new("strength_rise");
    let lib = library();
    let mut engine = start(&h);
    assert_close(&strengths(&h, &lib), &base(&lib));
    let founders = living(&engine);

    // Parenthood: each parent is a carrier that had a child.
    let child = child_of(&mut engine, &founders[0], &founders[1]).await;
    let (_, b) = born_event(&h, &child);
    assert_eq!(b.parents.len(), 2);
    let (pa, pb) = (genotype(&h, &b.parents[0]), genotype(&h, &b.parents[1]));
    let after_birth = moved(&base(&lib), &[&pa, &pb], STEP);
    assert_close(&strengths(&h, &lib), &after_birth);

    // Survival: `evolving` keeps a nominee; `stagnant` lifts nothing.
    let day = engine.day;
    verdict(&mut engine, &founders[2], SupervisorVerdict::Evolving, day);
    let kept = genotype(&h, &founders[2]);
    let after_verdict = moved(&after_birth, &[&kept], STEP);
    assert_close(&strengths(&h, &lib), &after_verdict);
    verdict(&mut engine, &founders[3], SupervisorVerdict::Stagnant, day);
    assert_close(&strengths(&h, &lib), &after_verdict);

    // Only the event log moved it, and one atom per persona query agrees.
    for (id, s) in &after_verdict {
        let one = h
            .store
            .trait_strength(&RoomId::new(ROOM), &lib, id)
            .unwrap()
            .unwrap();
        assert!((one - s).abs() < 1e-9);
    }
    // The day's change record holds exactly the moved atoms.
    let changes = h
        .store
        .trait_strength_changes(&RoomId::new(ROOM), &lib, day)
        .unwrap();
    let moved_ids: BTreeSet<&String> = after_verdict
        .iter()
        .filter(|(id, s)| (**s - lib.get(id).unwrap().base_strength).abs() > 1e-9)
        .map(|(id, _)| id)
        .collect();
    assert_eq!(
        changes.iter().map(|c| &c.atom_id).collect::<BTreeSet<_>>(),
        moved_ids
    );
    for c in &changes {
        assert!((c.to - after_verdict[&c.atom_id]).abs() < 1e-9);
        assert!((c.from - lib.get(&c.atom_id).unwrap().base_strength).abs() < 1e-9);
        assert!(c.rises > 0 && c.falls == 0);
    }
    drop(engine);
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn strength_falls_with_retirement() {
    let h = Harness::new("strength_fall");
    let lib = library();
    let mut engine = start(&h);
    let founders = living(&engine);
    let (g0, g1) = (genotype(&h, &founders[0]), genotype(&h, &founders[1]));
    retire(&mut engine, &founders[0]);
    let after_one = moved(&base(&lib), &[&g0], -STEP);
    assert_close(&strengths(&h, &lib), &after_one);
    // Each retired carrier counts: an atom both carried falls twice.
    retire(&mut engine, &founders[1]);
    assert_close(&strengths(&h, &lib), &moved(&after_one, &[&g1], -STEP));
    let changes = h
        .store
        .trait_strength_changes(&RoomId::new(ROOM), &lib, engine.day)
        .unwrap();
    assert!(!changes.is_empty());
    assert!(changes.iter().all(|c| c.to < c.from && c.rises == 0));
    drop(engine);
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

/// A persona that carries `atoms` (one per kind) in both alleles, born
/// outside any birth path (as a pre-v2.2 log replayed with genes would
/// hold it).
fn twin_allele_persona(
    engine: &mut Engine,
    n: u32,
    atoms: &BTreeMap<TraitKind, String>,
) -> PersonaId {
    let id = PersonaId::new(format!("p-twin-{n:02}"));
    let genotype: Genotype = atoms
        .iter()
        .map(|(k, a)| (*k, [a.clone(), a.clone()]))
        .collect();
    let body = EventKind::PersonaBorn(PersonaBorn {
        persona_id: id.clone(),
        name: format!("Twin {n}"),
        birth_kind: BirthKind::Immigrant,
        parents: vec![],
        generation: 0,
        inherited_memory_ids: vec![],
        tools_allowed: vec![],
        model: None,
        model_origin: None,
        seeds: vec![],
        mix_fallback: None,
        origin: None,
        genotype: Some(genotype),
        expressed: Some(atoms.clone()),
        inherited: None,
        mutation: None,
    });
    engine
        .append(engine.event_now(Actor::system("test"), body))
        .unwrap();
    id
}

#[tokio::test]
async fn strength_clamped() {
    let h = Harness::new("strength_clamp");
    let lib = library();
    let mut engine = start(&h);
    let founders = living(&engine);
    let room = RoomId::new(ROOM);

    // High: fifteen survivals lift every carried atom to 0.95 and no
    // further (the lowest base, 0.35, needs twelve).
    let g0 = genotype(&h, &founders[0]);
    for day in 1..=15 {
        verdict(&mut engine, &founders[0], SupervisorVerdict::Evolving, day);
    }
    let s = strengths(&h, &lib);
    for atom in carried(&g0) {
        assert_eq!(s[&atom], 0.95, "{atom} clamped at 0.95");
    }
    // The clamp applies at each step, in event order: steps lost at the
    // ceiling are not banked, so one retirement brings it to 0.90.
    retire(&mut engine, &founders[0]);
    let s = strengths(&h, &lib);
    for atom in carried(&g0) {
        assert_eq!(
            s[&atom], 0.9,
            "{atom}: 0.95 - 0.05, not base + 15 steps - 1"
        );
    }

    // Low: atoms no founder carries (so the founders' fall cannot mix in),
    // one per kind, held in both alleles of each twin persona.
    let founder_atoms: BTreeSet<String> = living(&engine)
        .iter()
        .flat_map(|p| carried(&genotype(&h, p)))
        .chain(carried(&g0))
        .collect();
    let atoms: BTreeMap<TraitKind, String> = TraitKind::ALL
        .iter()
        .map(|&k| {
            let a = lib
                .of_kind(k)
                .find(|a| !founder_atoms.contains(&a.id))
                .unwrap();
            (k, a.id.clone())
        })
        .collect();
    let mut twins = vec![];
    for n in 0..20 {
        twins.push(twin_allele_persona(&mut engine, n, &atoms));
    }
    let before = strengths(&h, &lib);
    for a in atoms.values() {
        assert_eq!(
            before[a],
            lib.get(a).unwrap().base_strength,
            "a birth without parents moves nothing"
        );
    }
    // An atom in both alleles counts once: one retirement, one step.
    retire(&mut engine, &twins[0]);
    let s = strengths(&h, &lib);
    for a in atoms.values() {
        assert!(
            (s[a] - (before[a] - STEP)).abs() < 1e-9,
            "{a} fell one step"
        );
    }
    for t in &twins[1..] {
        retire(&mut engine, t);
    }
    let s = strengths(&h, &lib);
    for a in atoms.values() {
        assert_eq!(s[a], 0.05, "{a} clamped at 0.05");
    }
    // Nothing anywhere leaves the bounds.
    for (id, v) in h.store.trait_strengths(&room, &lib).unwrap() {
        assert!((0.05..=0.95).contains(&v) || v == lib.get(&id).unwrap().base_strength);
    }
    drop(engine);
    h.assert_artifact(&room);
    h.assert_replay_equal();
}

#[tokio::test]
async fn strength_replays_equal() {
    let h = Harness::new("strength_replay");
    let lib = library();
    let mut engine = start(&h);
    let founders = living(&engine);
    let room = RoomId::new(ROOM);
    let day = engine.day;
    verdict(&mut engine, &founders[2], SupervisorVerdict::Evolving, day);
    let child = child_of(&mut engine, &founders[0], &founders[1]).await;
    retire(&mut engine, &founders[3]);
    verdict(&mut engine, &child, SupervisorVerdict::Evolving, day);
    drop(engine);

    let live = strengths(&h, &lib);
    assert_ne!(live, base(&lib), "strengths drifted");
    // Rebuilt from the log alone (as `events.jsonl` would be replayed).
    let replayed = rebuild(&h.store.events(None).unwrap(), None).unwrap();
    assert_eq!(replayed.trait_strengths(&room, &lib).unwrap(), live);
    assert_eq!(
        replayed.trait_strength_changes(&room, &lib, day).unwrap(),
        h.store.trait_strength_changes(&room, &lib, day).unwrap()
    );
    for e in events(&h) {
        let at = StrengthAsOf::BeforeSeq(e.seq);
        assert_eq!(
            replayed.trait_strengths_as_of(&room, &lib, at).unwrap(),
            h.store.trait_strengths_as_of(&room, &lib, at).unwrap()
        );
    }
    h.assert_artifact(&room);
    h.assert_replay_equal();
}

#[tokio::test]
async fn stronger_after_drift_is_expressed() {
    let h = Harness::new("strength_drift");
    let lib = library();
    let mut engine = start(&h);
    let founders = living(&engine);
    let room = RoomId::new(ROOM);
    // Founder 0 survives twelve judgements: everything it carries is now
    // at 0.95, above every base strength.
    for day in 1..=12 {
        verdict(&mut engine, &founders[0], SupervisorVerdict::Evolving, day);
    }
    let child = child_of(&mut engine, &founders[0], &founders[1]).await;
    drop(engine);
    let (seq, b) = born_event(&h, &child);
    let at_birth = h
        .store
        .trait_strengths_as_of(&room, &lib, StrengthAsOf::BeforeSeq(seq))
        .unwrap();
    // The birth's own parenthood is not part of the strength it was
    // expressed by.
    assert_ne!(at_birth, strengths(&h, &lib));
    let (g, x) = (b.genotype.unwrap(), b.expressed.unwrap());
    let inherited = b.inherited.unwrap();
    let survivor = b.parents.iter().position(|p| p == &founders[0]).unwrap();
    let mut flipped = 0;
    for kind in TraitKind::ALL {
        let [a, c] = &g[&kind];
        let e = &x[&kind];
        let other = if e == a { c } else { a };
        assert!(
            at_birth[e] >= at_birth[other],
            "{}: {e} expressed over the stronger {other}",
            kind.as_str()
        );
        let from_survivor = &inherited[&kind][survivor];
        let base_of = |id: &str| lib.get(id).unwrap().base_strength;
        if e == from_survivor && other != from_survivor && base_of(other) > base_of(e) {
            flipped += 1;
        }
    }
    assert!(
        flipped > 0,
        "no kind where the base strength would have chosen the other allele"
    );
    h.assert_artifact(&room);
    h.assert_replay_equal();
}
