//! Inherited traits, expression and composition (v2.2 Task 3; design v2.2
//! G3, G4, G10, G12, G15, G17, G19).
//!
//! Each scenario starts a room with the trait library, forces the `birth`
//! rule to one kind, gives two personas vitality and calls `birth::one`:
//! a child of two founders, then a grandchild of that child and a third
//! founder (or a mixed newcomer of two seeds).
//!
//! Ways it can fail, each covered below:
//! - A child's allele of some kind is not one of that parent's two, both
//!   alleles come from one parent, a kind is missing, or `inherited` does
//!   not say which parent gave which.
//! - A hidden (recessive) allele can never come back: a grandchild never
//!   expresses what its parent carried silently.
//! - The weaker allele is expressed.
//! - A mutation leaves the genotype as inherited, swaps more than one
//!   allele, swaps in an atom of another kind (or the same atom), or is not
//!   recorded; with `mutation_rate` 0 something mutates anyway.
//! - The birth philosophy is not the `compose` call's text, the call does
//!   not see every expressed text, or it sees a hidden allele, an atom id,
//!   a kind word as a label, or a source name (G15, G19).
//! - A mixed newcomer's alleles do not come from its two seeds.
//! - (final review I2) The compose system prompt hints at a kind ("what it
//!   longs for"), or does not ask to keep every line; an expressed atom the
//!   library no longer holds is silently left out of the prompt instead of
//!   failing the birth.
//! - Live projections differ from their replay.
//! - (Task 2 review) A birth leaves a persona without a genotype, so a
//!   resume in a room with the library records one by upgrade.

use std::collections::BTreeMap;
use std::sync::Arc;

use room_core::config::OuterConfig;
use room_core::event::{Actor, By, ByKind, Event, Provenance};
use room_core::id::{PersonaId, RoomId, SessionId};
use room_core::json::Finite;
use room_core::kinds::{BirthKind, EventKind, PersonaBorn, RuleApplied, VitalityComputed};
use room_core::traits::{Genotype, TraitKind, TraitLibrary};
use room_e2e::{Harness, NoSearch};
use room_engine::birth;
use room_engine::engine::{Engine, RoomSetup};
use room_engine::genotype::seed_genes;
use room_engine::personas::load_seeds;
use room_store::{PersonaGenes, StrengthAsOf};
use serde_json::{Value, json};

const ROOM: &str = "room-inheritance";
/// The room seed of every scenario, found by trying seeds 1..60 (a
/// throwaway loop, not kept): with seed 9 the grandchild of
/// [`two_generations`] expresses alleles its parent carried hidden, and
/// some kinds of the two births hold alleles of different strength (seed 7
/// had none, so it could not show the stronger winning). Still true after
/// final review I1 (founders express their seed atoms); the tests assert
/// both.
const SEED: u64 = 9;

fn library() -> TraitLibrary {
    TraitLibrary::load(&room_e2e::traits_dir()).unwrap()
}

fn cfg() -> OuterConfig {
    room_e2e::with_traits(room_e2e::mock_config(
        "[world]\npopulation = 4\n[persona]\nmutation_rate = 0.0\n",
    ))
}

fn start(h: &Harness, rng_seed: u64) -> Engine {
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
            rng_seed,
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

fn born(h: &Harness, id: &PersonaId) -> PersonaBorn {
    events(h)
        .iter()
        .find_map(|e| match &e.body {
            EventKind::PersonaBorn(b) if &b.persona_id == id => Some(b.clone()),
            _ => None,
        })
        .unwrap()
}

fn genes(h: &Harness, id: &PersonaId) -> PersonaGenes {
    h.store
        .persona_genotype(&RoomId::new(ROOM), id)
        .unwrap()
        .unwrap()
}

/// A child of founders 0 and 1, then a grandchild of that child and
/// founder 2, at `mutation_rate` `rate`. Returns (child, grandchild).
async fn two_generations(h: &Harness, rng_seed: u64, rate: f64) -> (PersonaId, PersonaId) {
    let mut engine = start(h, rng_seed);
    force_rule(
        &mut engine,
        "birth",
        json!({"child": 1.0, "clone": 0.0, "immigrant": 0.0}),
    );
    force_rule(&mut engine, "mutation_rate", json!(rate));
    let founders = living(&engine);
    vitality(&mut engine, &founders[0], 0.5);
    vitality(&mut engine, &founders[1], 0.4);
    let (child, kind) = birth::one(&mut engine, None).await.unwrap().unwrap();
    assert_eq!(kind, BirthKind::Child);
    vitality(&mut engine, &child, 0.9);
    vitality(&mut engine, &founders[2], 0.8);
    let (grand, kind) = birth::one(&mut engine, None).await.unwrap().unwrap();
    assert_eq!(kind, BirthKind::Child);
    (child, grand)
}

// v2.2 Task 4: strengths drift (a child's parents grow stronger), so a
// birth is checked against the room's strengths just before its
// `persona.born`, the ones it was expressed by.
/// Every atom's strength when `b` was born (any room of the harness).
fn strengths_at_birth(h: &Harness, lib: &TraitLibrary, b: &PersonaBorn) -> BTreeMap<String, f64> {
    let e = h
        .store
        .events(None)
        .unwrap()
        .into_iter()
        .find(|e| matches!(&e.body, EventKind::PersonaBorn(x) if x.persona_id == b.persona_id))
        .unwrap();
    let room = RoomId::new(e.session_id.unwrap().as_str());
    h.store
        .trait_strengths_as_of(&room, lib, StrengthAsOf::BeforeSeq(e.seq))
        .unwrap()
}

/// G12: every kind, one allele from each parent's two, in parent order.
fn assert_inherits(h: &Harness, b: &PersonaBorn, parents: &[Genotype; 2]) {
    let inherited = b.inherited.clone().expect("`inherited` is recorded");
    assert_eq!(inherited.len(), TraitKind::ALL.len());
    for kind in TraitKind::ALL {
        for (i, parent) in parents.iter().enumerate() {
            let got = &inherited[&kind][i];
            assert!(
                parent[&kind].contains(got),
                "{}: {got} is not one of parent {i}'s {:?}",
                kind.as_str(),
                parent[&kind]
            );
        }
    }
    let g = genes(h, &b.persona_id);
    assert_eq!(Some(&g.genotype), b.genotype.as_ref(), "projected as born");
    assert_eq!(Some(&g.expressed), b.expressed.as_ref());
    assert_eq!(g.basis, None, "given at birth, not by the upgrade");
}

/// G10: the expressed allele is one of the two and never the weaker.
/// Returns how many kinds had two alleles of different strength.
fn assert_stronger_expressed(h: &Harness, lib: &TraitLibrary, b: &PersonaBorn) -> usize {
    let at = strengths_at_birth(h, lib, b);
    let strength = |_: &TraitLibrary, id: &str| at[id];
    let (g, x) = (b.genotype.as_ref().unwrap(), b.expressed.as_ref().unwrap());
    assert_eq!(x.len(), TraitKind::ALL.len());
    let mut decided = 0;
    for kind in TraitKind::ALL {
        let [a, c] = &g[&kind];
        let e = &x[&kind];
        assert!(e == a || e == c, "{e} is not one of {a}, {c}");
        let other = if e == a { c } else { a };
        assert!(
            strength(lib, e) >= strength(lib, other),
            "{}: {e} expressed over the stronger {other}",
            kind.as_str()
        );
        if strength(lib, a) != strength(lib, c) {
            decided += 1;
        }
    }
    decided
}

#[tokio::test]
async fn child_gets_one_allele_from_each_parent() {
    let h = Harness::new("inherit_child");
    let (child, grand) = two_generations(&h, SEED, 0.0).await;
    for id in [&child, &grand] {
        let b = born(&h, id);
        assert_eq!(b.parents.len(), 2);
        let parents = [
            genes(&h, &b.parents[0]).genotype,
            genes(&h, &b.parents[1]).genotype,
        ];
        assert_inherits(&h, &b, &parents);
        // At mutation_rate 0 the genotype is exactly what was inherited.
        assert_eq!(b.mutation, None);
        assert_eq!(b.genotype, b.inherited);
    }
    // No persona needs the upgrade: every birth carries its genotype.
    assert!(
        !events(&h)
            .iter()
            .any(|e| e.body.name() == "persona.genotype_recorded")
    );
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

/// Where a grandchild expresses what the parent it came from carried
/// hidden: (kind, atom, parent, grandparent). v2.2 Task 5: the rule moved
/// into the engine (`genotype::resurfaced`), where the report uses it.
fn resurfaced(h: &Harness, grand: &PersonaId) -> Vec<(TraitKind, String, PersonaId, PersonaId)> {
    room_engine::genotype::resurfaced(&events(h), grand)
        .into_iter()
        .map(|r| (r.kind, r.atom, r.parent, r.grandparent))
        .collect()
}

#[tokio::test]
async fn recessive_resurfaces_in_grandchild() {
    let h = Harness::new("inherit_resurface");
    let (child, grand) = two_generations(&h, SEED, 0.0).await;
    let found = resurfaced(&h, &grand);
    assert!(
        !found.is_empty(),
        "seed {SEED}: no hidden allele came back in the grandchild"
    );
    for (kind, atom, parent, gp) in &found {
        assert_eq!(parent, &child);
        // It was in the grandparent's genotype and hidden in the parent.
        assert!(genes(&h, gp).genotype[kind].contains(atom));
        assert_ne!(&genes(&h, parent).expressed[kind], atom);
        assert_eq!(&genes(&h, &grand).expressed[kind], atom);
    }
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn stronger_allele_is_expressed() {
    let h = Harness::new("inherit_stronger");
    let (child, grand) = two_generations(&h, SEED, 0.0).await;
    let lib = library();
    let decided: usize = [&child, &grand]
        .into_iter()
        .map(|id| assert_stronger_expressed(&h, &lib, &born(&h, id)))
        .sum();
    assert!(decided > 0, "some kind had a stronger and a weaker allele");
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

#[tokio::test]
async fn mutation_swaps_an_allele() {
    let h = Harness::new("inherit_mutation");
    let (child, grand) = two_generations(&h, SEED, 1.0).await;
    let lib = library();
    for id in [&child, &grand] {
        let b = born(&h, id);
        let m = b.mutation.clone().expect("rate 1 mutates every birth");
        let (inherited, genotype) = (b.inherited.clone().unwrap(), b.genotype.clone().unwrap());
        // Exactly one allele differs: the mutated kind's `from` became `to`.
        let mut diffs = vec![];
        for kind in TraitKind::ALL {
            for i in 0..2 {
                if inherited[&kind][i] != genotype[&kind][i] {
                    diffs.push((
                        kind,
                        inherited[&kind][i].clone(),
                        genotype[&kind][i].clone(),
                    ));
                }
            }
        }
        assert_eq!(diffs, vec![(m.kind, m.from.clone(), m.to.clone())]);
        assert_ne!(m.from, m.to);
        assert_eq!(lib.get(&m.to).unwrap().kind, m.kind, "same kind");
        // Expression reads the mutated genotype.
        assert_stronger_expressed(&h, &lib, &b);
        assert_eq!(genes(&h, id).genotype, genotype);
    }
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

/// The text of every message of each recorded `compose` request.
fn compose_requests(h: &Harness) -> Vec<String> {
    compose_calls(h).into_iter().map(|(_, user)| user).collect()
}

/// (system message, every message joined) of each recorded `compose`
/// request.
fn compose_calls(h: &Harness) -> Vec<(String, String)> {
    events(h)
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ModelRequest(r) => {
                let tools = serde_json::to_string(&r.body["tools"]).unwrap();
                tools.contains(r#""name":"compose""#).then(|| {
                    let messages = r.body["messages"].as_array().unwrap();
                    let text = |system: bool| {
                        messages
                            .iter()
                            .filter(|m| !system || m["role"] == "system")
                            .map(|m| m["content"].as_str().unwrap_or_default().to_owned())
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    (text(true), text(false))
                })
            }
            _ => None,
        })
        .collect()
}

/// G15, G19: the compose call sees every expressed text and nothing else
/// of the genotype: no hidden allele, id, kind label or source name
/// (`allowed`: the parents' own names, which it is told as today).
fn assert_compose_sees_only_expressed(
    lib: &TraitLibrary,
    prompt: &str,
    b: &PersonaBorn,
    allowed: &[String],
) {
    let (g, x) = (b.genotype.as_ref().unwrap(), b.expressed.as_ref().unwrap());
    for kind in TraitKind::ALL {
        let e = &x[&kind];
        assert!(
            prompt.contains(&lib.get(e).unwrap().text),
            "the expressed {e} is woven in"
        );
        for allele in &g[&kind] {
            if allele != e {
                assert!(
                    !prompt.contains(&lib.get(allele).unwrap().text),
                    "the hidden {allele} stays silent"
                );
            }
        }
        let label = format!("{}:", kind.as_str());
        assert!(!prompt.to_lowercase().contains(&label), "labelled {label}");
    }
    for a in lib.atoms() {
        assert!(!prompt.contains(&a.id), "{} reached the prompt", a.id);
        if !allowed.contains(&a.source.name) {
            assert!(
                !room_core::traits::contains_word(prompt, &a.source.name),
                "source {:?} reached the prompt",
                a.source.name
            );
        }
    }
}

#[tokio::test]
async fn philosophy_composed_from_expressed() {
    let h = Harness::new("inherit_compose");
    let (child, grand) = two_generations(&h, SEED, 0.0).await;
    let lib = library();
    let prompts = compose_requests(&h);
    assert_eq!(prompts.len(), 2, "one forced compose call per birth");
    let room = RoomId::new(ROOM);
    for (id, prompt) in [&child, &grand].into_iter().zip(&prompts) {
        let b = born(&h, id);
        let names: Vec<String> = b
            .parents
            .iter()
            .map(|p| h.store.persona_row(&room, p).unwrap().unwrap().name)
            .collect();
        for n in &names {
            assert!(prompt.contains(n.as_str()), "the parents' names, as today");
        }
        assert_compose_sees_only_expressed(&lib, prompt, &b, &names);
        // v1 is the composed text, not a parent's philosophy.
        let v1 = events(&h)
            .iter()
            .find_map(|e| match &e.body {
                EventKind::PersonaVersioned(v) if &v.persona_id == id && v.version == 1 => {
                    Some(v.clone())
                }
                _ => None,
            })
            .unwrap();
        assert!(v1.philosophy.starts_with("I was made of lines"));
        assert_eq!(b.name, "Wren");
    }
    h.assert_artifact(&room);
    h.assert_replay_equal();
}

#[tokio::test]
async fn newcomer_inherits_from_its_seeds() {
    let h = Harness::new("inherit_newcomer");
    let mut engine = start(&h, SEED);
    force_rule(
        &mut engine,
        "birth",
        json!({"child": 0.0, "clone": 0.0, "immigrant": 1.0}),
    );
    let (id, kind) = birth::one(&mut engine, None).await.unwrap().unwrap();
    assert_eq!(kind, BirthKind::Immigrant);
    drop(engine);
    let lib = library();
    let b = born(&h, &id);
    assert_eq!(b.seeds.len(), 2, "a mixed newcomer");
    assert_eq!(b.mix_fallback, None);
    // The seeds' genes never depend on strength (final review I1).
    let parents = [
        seed_genes(&lib, SEED, b.seeds[0].as_str()).genotype,
        seed_genes(&lib, SEED, b.seeds[1].as_str()).genotype,
    ];
    assert_inherits(&h, &b, &parents);
    assert_stronger_expressed(&h, &lib, &b);
    // Its compose call names neither seed: they are not its parents.
    let prompts = compose_requests(&h);
    assert_eq!(prompts.len(), 1);
    assert_compose_sees_only_expressed(&lib, &prompts[0], &b, &[]);
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

// Task 2 review: every birth records its own genes, so a resume has
// nothing to upgrade.
#[tokio::test]
async fn resume_after_births_records_no_genotype() {
    let h = Harness::new("inherit_resume");
    let (child, grand) = two_generations(&h, SEED, 0.0).await;
    let cfg = room_e2e::with_seeds(cfg());
    let kill = h.kill_switch();
    let router = room_e2e::mock_router(&cfg, Arc::new(h.mock("inheritance")), kill.clone(), None);
    drop(
        Engine::resume(
            h.open_store(),
            &cfg,
            router,
            Arc::new(NoSearch),
            kill,
            RoomId::new(ROOM),
        )
        .unwrap(),
    );
    let ev = events(&h);
    assert!(ev.iter().any(|e| e.body.name() == "room.resumed"));
    assert!(
        !ev.iter()
            .any(|e| e.body.name() == "persona.genotype_recorded"),
        "upgrade wrote a genotype after the births"
    );
    for id in [&child, &grand] {
        assert_eq!(genes(&h, id).basis, None, "given at birth");
    }
    h.assert_replay_equal();
}

// v2.2 Task 3: a chosen child (the `chosen_birth` scenario of
// chosen_birth.rs, with the library) inherits like any child.
#[tokio::test]
async fn chosen_child_inherits() {
    let h = Harness::new("inherit_chosen");
    let cfg = room_e2e::with_traits(room_e2e::mock_config(
        "[world]\npopulation = 4\nrounds_per_day = 1\n\
         [persona]\nmutation_rate = 0.0\nbond_min = -1.0\nparent_cooldown_days = 0\nbond_days = 1\n",
    ));
    let kill = h.kill_switch();
    let router =
        room_e2e::mock_router(&cfg, Arc::new(h.mock("inherit_chosen")), kill.clone(), None);
    let mut engine = Engine::start(
        h.open_store(),
        &cfg,
        router,
        Arc::new(NoSearch),
        kill,
        RoomSetup {
            room_id: RoomId::new(ROOM),
            rng_seed: 7, // the cast of `chosen_birth`
            seeds: load_seeds(&room_e2e::seeds_dir()).unwrap(),
            nudge: None,
        },
    )
    .unwrap();
    assert_eq!(
        engine.run(Some(1)).await.unwrap(),
        room_engine::day::DayOutcome::Completed
    );
    drop(engine);
    let child = events(&h)
        .iter()
        .find_map(|e| match &e.body {
            EventKind::PersonaBorn(b) if b.origin.is_some() => Some(b.clone()),
            _ => None,
        })
        .expect("a chosen child");
    let parents = [
        genes(&h, &child.parents[0]).genotype,
        genes(&h, &child.parents[1]).genotype,
    ];
    assert_inherits(&h, &child, &parents);
    assert_stronger_expressed(&h, &library(), &child);
    let prompts = compose_requests(&h);
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("chose to have a child together"));
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}

// Final review I2: the compose call names no kind and asks for every line.
#[tokio::test]
async fn compose_prompt_keeps_every_line_and_hints_no_kind() {
    let h = Harness::new("inherit_compose_prompt");
    two_generations(&h, SEED, 0.0).await;
    let calls = compose_calls(&h);
    assert_eq!(calls.len(), 2);
    for (system, user) in &calls {
        assert!(!system.to_lowercase().contains("long"), "a hint at wants");
        assert!(system.contains("Keep every line's meaning and leave none out."));
        // Eight lines, one per kind.
        let lines = user
            .split("The lines it is made of:\n")
            .nth(1)
            .unwrap()
            .split("\n\nCompose now.")
            .next()
            .unwrap();
        assert_eq!(lines.lines().count(), TraitKind::ALL.len());
    }
}

// Final review I2: a child whose expressed atom the library no longer
// holds is not composed from seven lines; the child fails as a failed
// blend does (`reflection.failed`), with no compose call, and the birth
// falls through to the next kind.
#[tokio::test]
async fn missing_expressed_atom_fails_the_child() {
    let h = Harness::new("inherit_missing_atom");
    let mut engine = start(&h, SEED);
    force_rule(
        &mut engine,
        "birth",
        json!({"child": 1.0, "clone": 0.0, "immigrant": 0.0}),
    );
    let founders = living(&engine);
    vitality(&mut engine, &founders[0], 0.5);
    vitality(&mut engine, &founders[1], 0.4);
    // Every founder's `wants` alleles leave the library, so the child
    // expresses a `wants` atom it does not hold.
    let lib = library();
    let mut gone = std::collections::BTreeSet::new();
    for f in &founders {
        gone.extend(genes(&h, f).genotype[&TraitKind::Wants].iter().cloned());
    }
    let kept: Vec<_> = lib
        .atoms()
        .iter()
        .filter(|a| !gone.contains(&a.id))
        .cloned()
        .collect();
    engine.traits = Some(Arc::new(TraitLibrary::from_atoms(kept).unwrap()));
    let (_, kind) = birth::one(&mut engine, None).await.unwrap().unwrap();
    assert_ne!(kind, BirthKind::Child, "the child failed");
    drop(engine);
    // The next kind may compose (a mixed newcomer); the child never did.
    assert!(
        !compose_calls(&h)
            .iter()
            .any(|(_, user)| user.contains("Its parents:")),
        "no child prompt short of a line"
    );
    let failed: Vec<String> = events(&h)
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::ReflectionFailed(r) => Some(r.reason.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(failed.len(), 1);
    assert!(
        failed[0].starts_with("blend: expressed wants atom ")
            && failed[0].ends_with(" is not in the trait library"),
        "{}",
        failed[0]
    );
    h.assert_artifact(&RoomId::new(ROOM));
    h.assert_replay_equal();
}
