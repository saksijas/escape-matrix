//! The trait library (v2.2 Task 1; design G6–G8, G15, G17).
//!
//! Ways it can fail, each covered below:
//! - Two atoms share an id, so a genotype names an ambiguous trait.
//! - A source group (seed, historical, archetype) lacks one of the eight
//!   kinds, so a draw of that kind from that group finds nothing.
//! - A strength is outside 0..1 (or not finite), so expression and the G9
//!   projection start from nonsense.
//! - A text is blank, a whole paragraph, or longer than two sentences.
//! - A text names its source, a kind word or an atom id, which would reach
//!   a prompt later (G15).
//! - A living person is used anywhere: id, source name or text.
//! - A seed persona lacks one of its eight atoms, or its atom carries
//!   another seed's name, so G11 founding cannot find it.
//! - A file does not parse, or carries an unknown field.
//! - (v2.2 Task 3, from the Task 1 review) An id's kind segment names
//!   another kind than the atom's `kind`, so `seed_atom` finds the wrong
//!   atom; `derived` is set on a historical or archetype atom; one seed's
//!   atoms carry two different source names.

use std::path::{Path, PathBuf};

use room_core::seed::Seed;
use room_core::traits::{Atom, Problem, Source, SourceKind, TraitError, TraitKind, TraitLibrary};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn real() -> TraitLibrary {
    match TraitLibrary::load(&root().join("seeds/traits")) {
        Ok(lib) => lib,
        Err(TraitError::Invalid(problems)) => {
            let lines: Vec<String> = problems.iter().map(|p| p.to_string()).collect();
            panic!("library invalid:\n{}", lines.join("\n"));
        }
        Err(e) => panic!("library does not load: {e}"),
    }
}

fn seeds() -> Vec<Seed> {
    let mut out = vec![];
    let mut paths: Vec<PathBuf> = std::fs::read_dir(root().join("seeds/personas"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    for p in paths {
        out.push(serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap());
    }
    out
}

#[test]
fn library_loads_and_validates() {
    let lib = real();
    assert!(
        lib.atoms().len() >= 32 * 8 + 80,
        "{} atoms",
        lib.atoms().len()
    );
    let hist_arch = lib
        .atoms()
        .iter()
        .filter(|a| a.source.kind != SourceKind::Seed)
        .count();
    assert!((80..=130).contains(&hist_arch), "{hist_arch} fresh atoms");
    // Lookup by id round-trips.
    let first = &lib.atoms()[0];
    assert_eq!(lib.get(&first.id), Some(first));
}

#[test]
fn every_seed_maps_to_eight_atoms() {
    let lib = real();
    let seeds = seeds();
    assert_eq!(seeds.len(), 32);
    for seed in &seeds {
        for kind in TraitKind::ALL {
            let atom = lib
                .seed_atom(seed.id.as_str(), kind)
                .unwrap_or_else(|| panic!("{} has no {} atom", seed.id.as_str(), kind.as_str()));
            assert_eq!(atom.kind, kind);
            assert_eq!(atom.source.kind, SourceKind::Seed);
            assert_eq!(atom.source.name, seed.name, "{}", atom.id);
            assert_eq!(atom.base_strength, 0.5, "{}", atom.id);
        }
    }
    let seed_atoms = lib
        .atoms()
        .iter()
        .filter(|a| a.source.kind == SourceKind::Seed)
        .count();
    assert_eq!(seed_atoms, 32 * 8, "no seed atom without a seed");
}

#[test]
fn no_living_people() {
    let lib = real();
    for atom in lib.atoms() {
        for name in room_core::traits::FORBIDDEN_NAMES {
            for field in [&atom.id, &atom.text, &atom.source.name] {
                assert!(
                    !room_core::traits::contains_word(field, name),
                    "{} names {name}",
                    atom.id
                );
            }
        }
    }
    // The fresh sources are the ones this guards; spot-check a few lists.
    let names: Vec<&str> = lib.atoms().iter().map(|a| a.source.name.as_str()).collect();
    assert!(names.contains(&"Machiavelli"));
    assert!(names.contains(&"Socrates"));
}

#[test]
fn no_source_name_in_text() {
    let lib = real();
    let mut names: Vec<&str> = lib.atoms().iter().map(|a| a.source.name.as_str()).collect();
    names.sort();
    names.dedup();
    for atom in lib.atoms() {
        for name in &names {
            assert!(
                !room_core::traits::contains_word(&atom.text, name),
                "{} names {name}",
                atom.id
            );
        }
        for kind in TraitKind::ALL {
            assert!(
                !room_core::traits::contains_word(&atom.text, kind.as_str()),
                "{} says {}",
                atom.id,
                kind.as_str()
            );
        }
    }
}

#[test]
fn every_group_covers_every_kind() {
    let lib = real();
    for group in [
        SourceKind::Seed,
        SourceKind::Historical,
        SourceKind::Archetype,
    ] {
        for kind in TraitKind::ALL {
            let n = lib
                .atoms()
                .iter()
                .filter(|a| a.source.kind == group && a.kind == kind)
                .count();
            assert!(n > 0, "{group:?} has no {}", kind.as_str());
        }
    }
    // Fresh atoms spread their strength (0.3..0.8, not all one value).
    let fresh: Vec<f64> = lib
        .atoms()
        .iter()
        .filter(|a| a.source.kind != SourceKind::Seed)
        .map(|a| a.base_strength)
        .collect();
    let lo = fresh.iter().cloned().fold(f64::INFINITY, f64::min);
    let hi = fresh.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    assert!(
        lo >= 0.3 && hi <= 0.8 && hi - lo >= 0.4,
        "spread {lo}..{hi}"
    );
}

// ---- validation failures --------------------------------------------------

/// A minimal valid library: one source per group, all eight kinds.
fn minimal() -> Vec<Atom> {
    let mut out = vec![];
    for (group, prefix, name) in [
        (SourceKind::Seed, "seed.tester", "Tester"),
        (SourceKind::Historical, "hist.oldone", "Old One"),
        (SourceKind::Archetype, "arch.smith", "Smith"),
    ] {
        for kind in TraitKind::ALL {
            out.push(Atom {
                id: format!("{prefix}.{}", kind.as_str()),
                kind,
                text: format!("I hold to a plain line number {}.", kind as u8),
                source: Source {
                    kind: group,
                    name: name.to_string(),
                },
                base_strength: 0.5,
                derived: false,
            });
        }
    }
    out
}

fn problems(atoms: Vec<Atom>) -> Vec<Problem> {
    match TraitLibrary::from_atoms(atoms) {
        Ok(_) => vec![],
        Err(TraitError::Invalid(p)) => p,
        Err(e) => panic!("unexpected error {e}"),
    }
}

#[test]
fn minimal_library_is_valid() {
    assert_eq!(problems(minimal()), vec![]);
}

#[test]
fn duplicate_id_is_rejected() {
    let mut atoms = minimal();
    let dup = atoms[0].clone();
    atoms.push(dup);
    let p = problems(atoms);
    assert!(
        p.iter()
            .any(|p| matches!(p, Problem::DuplicateId(id) if id == "seed.tester.belief")),
        "{p:?}"
    );
}

#[test]
fn missing_kind_is_rejected() {
    let atoms: Vec<Atom> = minimal()
        .into_iter()
        .filter(|a| !(a.source.kind == SourceKind::Historical && a.kind == TraitKind::Wants))
        .collect();
    let p = problems(atoms);
    assert!(
        p.contains(&Problem::MissingKind {
            group: SourceKind::Historical,
            kind: TraitKind::Wants
        }),
        "{p:?}"
    );
}

#[test]
fn strength_out_of_range_is_rejected() {
    for bad in [-0.1, 1.2, f64::NAN] {
        let mut atoms = minimal();
        atoms[3].base_strength = bad;
        let p = problems(atoms);
        assert!(
            p.iter().any(|p| matches!(p, Problem::StrengthOutOfRange { id, .. } if id == "seed.tester.argues")),
            "{bad}: {p:?}"
        );
    }
}

#[test]
fn forbidden_name_is_rejected_anywhere() {
    let mut atoms = minimal();
    atoms[0].text = "I admire Elon Musk and his rockets.".into();
    let p = problems(atoms);
    assert!(
        p.iter()
            .any(|p| matches!(p, Problem::ForbiddenName { id, .. } if id == "seed.tester.belief")),
        "{p:?}"
    );

    let mut atoms = minimal();
    for a in atoms
        .iter_mut()
        .filter(|a| a.source.kind == SourceKind::Historical)
    {
        a.source.name = "Vladimir Putin".into();
    }
    assert!(
        problems(atoms)
            .iter()
            .any(|p| matches!(p, Problem::ForbiddenName { .. }))
    );
}

#[test]
fn source_name_in_text_is_rejected() {
    let mut atoms = minimal();
    // Another source's name, any case.
    atoms[1].text = "I learned this from the old one, long ago.".into();
    let p = problems(atoms);
    assert!(
        p.iter().any(|p| matches!(p, Problem::SourceNameInText { id, name } if id == "seed.tester.temperament" && name == "Old One")),
        "{p:?}"
    );
    // A word that merely contains a name is fine ("Smithy" is not "Smith").
    let mut atoms = minimal();
    atoms[1].text = "I work at the smithy.".into();
    assert_eq!(problems(atoms), vec![]);
}

#[test]
fn kind_word_and_id_in_text_are_rejected() {
    let mut atoms = minimal();
    atoms[0].text = "My failure is pride.".into();
    atoms[2].text = "See arch.smith.wants for more.".into();
    let p = problems(atoms);
    assert!(
        p.iter()
            .any(|p| matches!(p, Problem::KindWordInText { word, .. } if word == "failure")),
        "{p:?}"
    );
    assert!(
        p.iter()
            .any(|p| matches!(p, Problem::IdInText { other, .. } if other == "arch.smith.wants")),
        "{p:?}"
    );
}

// v2.2 Task 3 (Task 1 review)
#[test]
fn id_kind_segment_must_match_kind() {
    let mut atoms = minimal();
    // `seed.tester.belief` claims to be a temperament.
    atoms[0].kind = TraitKind::Temperament;
    atoms[9].id = "hist.oldone".into(); // no kind segment at all
    let p = problems(atoms);
    assert!(
        p.contains(&Problem::IdKindMismatch {
            id: "seed.tester.belief".into(),
            kind: TraitKind::Temperament
        }),
        "{p:?}"
    );
    assert!(
        p.contains(&Problem::IdKindMismatch {
            id: "hist.oldone".into(),
            kind: TraitKind::Temperament
        }),
        "{p:?}"
    );
    // A numbered historical atom keeps its kind in the third segment.
    let mut atoms = minimal();
    let mut extra = atoms[8].clone();
    extra.id = "hist.oldone.belief.2".into();
    atoms.push(extra);
    assert_eq!(problems(atoms), vec![]);
}

// v2.2 Task 3 (Task 1 review)
#[test]
fn derived_only_on_seed_atoms() {
    let mut atoms = minimal();
    atoms[0].derived = true; // a seed atom: fine
    atoms[8].derived = true; // hist.oldone.belief
    atoms[16].derived = true; // arch.smith.belief
    let p = problems(atoms);
    assert_eq!(
        p,
        vec![
            Problem::DerivedNotSeed {
                id: "hist.oldone.belief".into()
            },
            Problem::DerivedNotSeed {
                id: "arch.smith.belief".into()
            },
        ]
    );
}

// v2.2 Task 3 (Task 1 review)
#[test]
fn seed_source_name_is_consistent() {
    let mut atoms = minimal();
    atoms[3].source.name = "Someone Else".into();
    let p = problems(atoms);
    assert_eq!(
        p,
        vec![Problem::SeedNameMismatch {
            id: "seed.tester.argues".into(),
            name: "Someone Else".into(),
            expected: "Tester".into(),
        }]
    );
    // Historical sources may name themselves freely per atom group.
    let mut atoms = minimal();
    atoms[10].source.name = "Old One Again".into();
    assert_eq!(problems(atoms), vec![]);
}

#[test]
fn text_shape_is_enforced() {
    let mut atoms = minimal();
    atoms[0].text = "   ".into();
    atoms[1].text = "One. Two. Three.".into();
    atoms[2].text = format!("I {}.", "go on ".repeat(60));
    let p = problems(atoms);
    assert!(
        p.contains(&Problem::BlankText("seed.tester.belief".into())),
        "{p:?}"
    );
    assert!(
        p.iter().any(|p| matches!(p, Problem::TooManySentences { id, sentences: 3 } if id == "seed.tester.temperament")),
        "{p:?}"
    );
    assert!(
        p.iter()
            .any(|p| matches!(p, Problem::TextTooLong { id, .. } if id == "seed.tester.values")),
        "{p:?}"
    );
}

#[test]
fn load_reads_every_json_file_and_rejects_bad_ones() {
    let dir = tempfile::tempdir().unwrap();
    let atoms = minimal();
    let (a, b) = atoms.split_at(10);
    write(dir.path(), "one.json", a);
    write(dir.path(), "two.json", b);
    std::fs::write(dir.path().join("notes.txt"), "ignored").unwrap();
    let lib = TraitLibrary::load(dir.path()).unwrap();
    assert_eq!(lib.atoms().len(), 24);

    std::fs::write(
        dir.path().join("three.json"),
        r#"[{"id":"x","kind":"belief","text":"t","source":{"kind":"seed","name":"n"},"base_strength":0.5,"extra":1}]"#,
    )
    .unwrap();
    assert!(matches!(
        TraitLibrary::load(dir.path()),
        Err(TraitError::Parse { .. })
    ));

    assert!(matches!(
        TraitLibrary::load(&dir.path().join("missing")),
        Err(TraitError::Io { .. })
    ));
}

fn write(dir: &Path, name: &str, atoms: &[Atom]) {
    std::fs::write(dir.join(name), serde_json::to_string_pretty(atoms).unwrap()).unwrap();
}
