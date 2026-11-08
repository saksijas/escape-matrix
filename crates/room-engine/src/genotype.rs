//! Genes of character at birth (v2.2 Task 2; design v2.2 G3, G9–G14).
//!
//! With a trait library configured (`paths.traits`), a persona carries a
//! genotype: two alleles (trait atom ids) of each of the eight kinds, one
//! of them expressed. Nothing here reaches a prompt (G15): a persona still
//! sees only its philosophy.
//!
//! - **Founders** (G11, [`seed_genes`]): a seed's first allele of each kind
//!   is its own seed atom (`seed.<seed id>.<kind>`); the second is a random
//!   library atom of that kind. Both come from one seeded stream,
//!   `["genes", <seed id>]`: per kind in [`TraitKind::ALL`] order, one
//!   allele draw (only for a missing seed atom) then one recessive draw.
//!   The founder expresses its own seed atom of every kind and the drawn
//!   copy stays hidden (N3, 2026-11-07); when the draw equals the seed atom
//!   the pair is homozygous and that atom is simply expressed. No tie coin
//!   is drawn: the coins came last in this private stream, so dropping them
//!   moves no other draw. A single-seed newcomer gets founder genes too.
//! - **Expression** (G10, [`express`]): for real inheritance only
//!   ([`inherit`]: children, chosen births, mixed newcomers), the allele
//!   with the higher [`strength`] is expressed; a tie goes to the coin.
//!   [`random_genes`] (no seed ancestor at all) also uses it.
//! - **Clones** (G13): the original's genotype and expressed set, exactly
//!   ([`genes_of`]: derived as the upgrade would when the original, retired
//!   before v2.2, never had one recorded).
//! - **Upgrade once** (G14, [`upgrade`]): every living persona without a
//!   genotype gets one `persona.genotype_recorded` by `system/genes`.
//!   (v2.2 Task 3: every birth now carries one, so the upgrade only meets
//!   personas born before the room had a library.) A seed-born persona gets
//!   [`seed_genes`] (its seed atoms expressed); any other copies its
//!   nearest seed ancestor's genotype and expressed set, which are that
//!   ancestor's seed atoms unless it recorded others.
//! - **Inheritance** (G3, G12, [`inherit`]; v2.2 Task 3): a child, chosen
//!   child or mixed newcomer takes, per kind, one random allele of each
//!   parent's two; with `mutation_rate`, one random kind's allele is then
//!   replaced by another library atom of that kind. One seeded stream,
//!   `["genes-birth", <day>, <n>]` (`n` = births already that day): per
//!   kind in [`TraitKind::ALL`] order, one pick from each parent; then the
//!   mutation coin; on a mutation, its kind, its slot and its atom; then
//!   the tie coins of [`express`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use room_core::event::Actor;
use room_core::id::PersonaId;
use room_core::kinds::{AlleleMutation, BirthKind, EventKind, PersonaGenotypeRecorded};
use room_core::traits::{Expressed, Genotype, TraitKind, TraitLibrary};
use room_store::PersonaGenes;

use crate::engine::{Engine, EngineError};
use crate::rng::Rng;

/// The actor of `persona.genotype_recorded` (as of `persona.gene_recorded`).
pub const ACTOR: &str = "genes";
/// The RNG stream of one persona's (or seed's) genotype draws.
pub const STREAM: &str = "genes";
/// `basis` of a seed-born persona's recorded genotype.
pub const BASIS_SEED: &str = "seed";
/// `basis` prefix of a genotype copied from the nearest seed ancestor.
pub const BASIS_ANCESTOR: &str = "ancestor:";
/// `basis` of a genotype drawn at random (no seed ancestor at all).
pub const BASIS_RANDOM: &str = "random";

// v2.2 Task 3
/// The RNG stream of a birth's inheritance (with the day and birth index).
pub const BIRTH_STREAM: &str = "genes-birth";

/// A genotype and its expressed set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Genes {
    pub genotype: Genotype,
    pub expressed: Expressed,
}

/// How dominant each atom is in this room now (G9): the one place
/// strengths are read (v2.2 Task 4). The room's strengths derived from its
/// events ([`room_store::Store::trait_strengths`]: `base_strength` moved
/// by survivals, parenthoods and retirements of carriers). Read once per
/// birth, so every allele of it is weighed against the same log prefix.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Strengths(BTreeMap<String, f64>);

impl Strengths {
    /// Atom `id`'s strength; 0 for an id the library no longer holds.
    pub fn of(&self, id: &str) -> f64 {
        self.0.get(id).copied().unwrap_or(0.0)
    }
}

/// The room's current [`Strengths`] (empty without a library).
pub fn strengths(engine: &Engine) -> Result<Strengths, EngineError> {
    let Some(lib) = engine.traits.as_ref() else {
        return Ok(Strengths::default());
    };
    Ok(Strengths(
        engine.store.lock().trait_strengths(&engine.room_id, lib)?,
    ))
}

/// Atom `id`'s current strength in this room (see [`strengths`]).
pub fn strength(engine: &Engine, id: &str) -> Result<f64, EngineError> {
    Ok(strengths(engine)?.of(id))
}

/// A random atom of `kind`: one draw from `rng`.
fn draw(lib: &TraitLibrary, kind: TraitKind, rng: &mut Rng) -> String {
    let atoms: Vec<&str> = lib.of_kind(kind).map(|a| a.id.as_str()).collect();
    // Never empty: library validation (`TraitLibrary::from_atoms`, Task 1)
    // rejects a library in which any source group lacks a kind, so every
    // kind has atoms. `rng.below(0)` would otherwise panic here.
    let i = usize::try_from(rng.below(atoms.len() as u64)).expect("index fits usize");
    atoms[i].to_owned()
}

/// G10: per kind, the allele with the higher strength; a tie goes to one
/// coin from `rng`, drawn for every kind whether or not it is needed.
pub fn express(genotype: &Genotype, strength: &dyn Fn(&str) -> f64, rng: &mut Rng) -> Expressed {
    genotype
        .iter()
        .map(|(kind, [a, b])| {
            let coin = rng.below(2);
            let (sa, sb) = (strength(a), strength(b));
            let pick = if sa > sb || (sa == sb && coin == 0) {
                a
            } else {
                b
            };
            (*kind, pick.clone())
        })
        .collect()
}

// v2.2 Task 3 (G3, G12)
/// What a birth inherits: its genes, the allele drawn from each parent
/// per kind (before the mutation), and the mutation, if any.
#[derive(Debug, Clone, PartialEq)]
pub struct Inheritance {
    pub genes: Genes,
    pub inherited: Genotype,
    pub mutation: Option<AlleleMutation>,
}

// v2.2 Task 3 (G3, G10, G12)
/// The genes of a birth from parents `a` and `b` (stream `["genes-birth",
/// day, n]`, see the module doc). `rate` is the room's `mutation_rate`; a
/// mutation always swaps in an atom other than the one it replaces.
#[allow(clippy::too_many_arguments)]
pub fn inherit(
    lib: &TraitLibrary,
    rng_seed: u64,
    day: u32,
    n: u32,
    a: &Genotype,
    b: &Genotype,
    rate: f64,
    strength: &dyn Fn(&str) -> f64,
) -> Inheritance {
    let (d, k) = (day.to_string(), n.to_string());
    let mut rng = Rng::for_draw(rng_seed, &[BIRTH_STREAM, &d, &k]);
    let pick = |parent: &Genotype, kind: TraitKind, rng: &mut Rng| -> String {
        let i = usize::try_from(rng.below(2)).expect("index fits usize");
        match parent.get(&kind) {
            Some(alleles) => alleles[i].clone(),
            // A parent's genotype always holds every kind (G6); a library
            // that gained a kind since is drawn fresh.
            None => draw(lib, kind, rng),
        }
    };
    let inherited: Genotype = TraitKind::ALL
        .iter()
        .map(|&kind| {
            let from_a = pick(a, kind, &mut rng);
            (kind, [from_a, pick(b, kind, &mut rng)])
        })
        .collect();
    let mut genotype = inherited.clone();
    let mut mutation = None;
    if rng.unit() < rate {
        let kind = TraitKind::ALL
            [usize::try_from(rng.below(TraitKind::ALL.len() as u64)).expect("index fits usize")];
        let slot = usize::try_from(rng.below(2)).expect("index fits usize");
        let from = genotype[&kind][slot].clone();
        let others: Vec<&str> = lib
            .of_kind(kind)
            .map(|x| x.id.as_str())
            .filter(|id| *id != from)
            .collect();
        if !others.is_empty() {
            let i = usize::try_from(rng.below(others.len() as u64)).expect("index fits usize");
            let to = others[i].to_owned();
            if let Some(alleles) = genotype.get_mut(&kind) {
                alleles[slot] = to.clone();
            }
            mutation = Some(AlleleMutation { kind, from, to });
        }
    }
    let expressed = express(&genotype, strength, &mut rng);
    Inheritance {
        genes: Genes {
            genotype,
            expressed,
        },
        inherited,
        mutation,
    }
}

/// G11 (N3): seed `seed_id`'s own atoms, expressed, plus one random
/// hidden copy of each kind, from stream `["genes", seed_id]`. The first
/// allele is always the expressed one (a kind the seed lacks an atom of
/// expresses its first draw); strengths play no part.
pub fn seed_genes(lib: &TraitLibrary, rng_seed: u64, seed_id: &str) -> Genes {
    let mut rng = Rng::for_draw(rng_seed, &[STREAM, seed_id]);
    let genotype: Genotype = TraitKind::ALL
        .iter()
        .map(|&kind| {
            let own = match lib.seed_atom(seed_id, kind) {
                Some(a) => a.id.clone(),
                None => draw(lib, kind, &mut rng),
            };
            (kind, [own, draw(lib, kind, &mut rng)])
        })
        .collect();
    // N3: no tie coins; they were the stream's last draws.
    let expressed: Expressed = genotype
        .iter()
        .map(|(kind, [own, _hidden])| (*kind, own.clone()))
        .collect();
    Genes {
        genotype,
        expressed,
    }
}

/// Both alleles of every kind at random, from stream `["genes", id]`.
pub fn random_genes(
    lib: &TraitLibrary,
    rng_seed: u64,
    id: &str,
    strength: &dyn Fn(&str) -> f64,
) -> Genes {
    let mut rng = Rng::for_draw(rng_seed, &[STREAM, id]);
    let genotype: Genotype = TraitKind::ALL
        .iter()
        .map(|&kind| {
            let a = draw(lib, kind, &mut rng);
            (kind, [a, draw(lib, kind, &mut rng)])
        })
        .collect();
    let expressed = express(&genotype, strength, &mut rng);
    Genes {
        genotype,
        expressed,
    }
}

/// A founder's genes ([`seed_genes`] of its own seed), when the room has a
/// library.
pub fn founder(engine: &Engine, seed_id: &str) -> Result<Option<Genes>, EngineError> {
    let Some(lib) = engine.traits.clone() else {
        return Ok(None);
    };
    Ok(Some(seed_genes(&lib, engine.rng_seed, seed_id)))
}

impl From<PersonaGenes> for Genes {
    fn from(g: PersonaGenes) -> Self {
        Genes {
            genotype: g.genotype,
            expressed: g.expressed,
        }
    }
}

// v2.2 Task 5b (design v2.2 G17, G19)
/// The text of `persona`'s expressed want, for its own prompts: `None`
/// without a library or a recorded genotype, or when `philosophy` already
/// holds that text. Shown as a plain last line of the self block, never
/// labelled (G15); a recessive want is never shown.
pub fn want_line(
    engine: &Engine,
    persona: &PersonaId,
    philosophy: &str,
) -> Result<Option<String>, EngineError> {
    want_line_in(engine, &engine.room_id, persona, philosophy)
}

// v3 Task 8
/// [`want_line`] of a persona whose self lives in `room` (a guest's home).
pub fn want_line_in(
    engine: &Engine,
    room: &room_core::id::RoomId,
    persona: &PersonaId,
    philosophy: &str,
) -> Result<Option<String>, EngineError> {
    let Some(lib) = engine.traits.as_ref() else {
        return Ok(None);
    };
    let Some(genes) = engine.store.lock().persona_genotype(room, persona)? else {
        return Ok(None);
    };
    let text = genes
        .expressed
        .get(&TraitKind::Wants)
        .and_then(|id| lib.get(id))
        .map(|a| a.text.trim().to_owned())
        .filter(|t| !t.is_empty() && !philosophy.contains(t.as_str()));
    Ok(text)
}

/// `persona`'s recorded genes, or (none recorded) what [`upgrade`] would
/// record for it now, with its basis. `None` without a library.
pub fn genes_of(
    engine: &Engine,
    persona: &PersonaId,
) -> Result<Option<(Genes, Option<String>)>, EngineError> {
    let Some(lib) = engine.traits.clone() else {
        return Ok(None);
    };
    let room = engine.room_id.clone();
    if let Some(g) = engine.store.lock().persona_genotype(&room, persona)? {
        let basis = g.basis.clone();
        return Ok(Some((g.into(), basis)));
    }
    let row = engine.store.lock().persona_row(&room, persona)?;
    let Some(row) = row else {
        return Err(EngineError::UnknownPersona(persona.clone()));
    };
    if row.birth_kind == BirthKind::Seed {
        let g = seed_genes(&lib, engine.rng_seed, persona.as_str());
        return Ok(Some((g, Some(BASIS_SEED.to_owned()))));
    }
    Ok(Some(match nearest_seed_ancestor(engine, persona)? {
        Some(anc) => {
            let recorded = engine.store.lock().persona_genotype(&room, &anc)?;
            let g = match recorded {
                Some(g) => g.into(),
                None => seed_genes(&lib, engine.rng_seed, anc.as_str()),
            };
            (g, Some(format!("{BASIS_ANCESTOR}{anc}")))
        }
        None => (
            {
                let s = strengths(engine)?;
                random_genes(&lib, engine.rng_seed, persona.as_str(), &|id| s.of(id))
            },
            Some(BASIS_RANDOM.to_owned()),
        ),
    }))
}

/// G14: the nearest seed ancestor of `persona`, breadth first. Each
/// persona's `persona.born.parents` (in recorded order) then its
/// `persona.born.seeds` are its ancestors. A seed-born persona of the room
/// is a seed ancestor, and so is every id named in a `seeds` list (a library
/// seed, whether or not it was ever born here).
fn nearest_seed_ancestor(
    engine: &Engine,
    persona: &PersonaId,
) -> Result<Option<PersonaId>, EngineError> {
    let room = engine.room_id.clone();
    let mut seen: BTreeSet<(PersonaId, bool)> = BTreeSet::new();
    let mut queue: VecDeque<(PersonaId, bool)> = VecDeque::new();
    let push_ancestors =
        |id: &PersonaId, queue: &mut VecDeque<(PersonaId, bool)>| -> Result<(), EngineError> {
            let store = engine.store.lock();
            if let Some(row) = store.persona_row(&room, id)? {
                queue.extend(row.parents.into_iter().map(|p| (p, false)));
            }
            queue.extend(store.born_seeds(&room, id)?.into_iter().map(|s| (s, true)));
            Ok(())
        };
    push_ancestors(persona, &mut queue)?;
    while let Some((id, from_seeds)) = queue.pop_front() {
        if !seen.insert((id.clone(), from_seeds)) {
            continue;
        }
        if from_seeds {
            return Ok(Some(id));
        }
        let row = engine.store.lock().persona_row(&room, &id)?;
        match row {
            Some(r) if r.birth_kind == BirthKind::Seed => return Ok(Some(id)),
            Some(_) => push_ancestors(&id, &mut queue)?,
            None => {}
        }
    }
    Ok(None)
}

/// G14: each living persona without a genotype gets one
/// `persona.genotype_recorded` (`system/genes`), in seating order. Without
/// a library it writes nothing. Once recorded, a persona has a genotype, so
/// it is never recorded again; its philosophy is untouched.
pub fn upgrade(engine: &mut Engine) -> Result<(), EngineError> {
    if engine.traits.is_none() {
        return Ok(());
    }
    let room = engine.room_id.clone();
    let living = engine.store.lock().living_personas(&room)?;
    for p in living {
        let id = p.persona_id;
        if engine.store.lock().persona_genotype(&room, &id)?.is_some() {
            continue;
        }
        let Some((genes, basis)) = genes_of(engine, &id)? else {
            continue;
        };
        let body = EventKind::PersonaGenotypeRecorded(PersonaGenotypeRecorded {
            persona_id: id,
            genotype: genes.genotype,
            expressed: genes.expressed,
            basis: basis.unwrap_or_else(|| BASIS_RANDOM.to_owned()),
        });
        engine.append(engine.event_now(Actor::system(ACTOR), body))?;
    }
    Ok(())
}

// v2.2 Task 5 (G16; moved from the inheritance e2e test)
/// A recessive that came back: a persona born expressing `atom` of `kind`
/// that it took from `parent`, who carried it hidden, and who had it from
/// `grandparent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resurfaced {
    pub kind: TraitKind,
    pub atom: String,
    pub parent: PersonaId,
    pub grandparent: PersonaId,
}

// v2.2 Task 5 (G16)
/// Where `child` (born in `events`) expresses an atom that the parent it
/// came from carried hidden, with the grandparent that gave it to that
/// parent. Per kind `k`, with X = `child.expressed[k]`: for each `i` with
/// `child.inherited[k][i] == X`, the parent P is `child.parents[i]` (or
/// `child.seeds[i]` for a mixed newcomer, which has no parents); when P was
/// born in `events` with an `inherited` (a founder's genes were its own
/// founding draw: no grandparent) and `P.expressed[k] != X`, each `j` with
/// `P.inherited[k][j] == X` names the grandparent `P.parents[j]` (or
/// `P.seeds[j]`). A pure read of the log; kinds in [`TraitKind::ALL`]
/// order, then parent order, then grandparent order.
pub fn resurfaced(events: &[room_core::event::Event], child: &PersonaId) -> Vec<Resurfaced> {
    use room_core::kinds::PersonaBorn;
    let born = |id: &PersonaId| -> Option<&PersonaBorn> {
        events.iter().rev().find_map(|e| match &e.body {
            EventKind::PersonaBorn(b) if &b.persona_id == id => Some(b),
            _ => None,
        })
    };
    let lineage = |b: &PersonaBorn| -> Vec<PersonaId> {
        if b.parents.is_empty() {
            b.seeds.clone()
        } else {
            b.parents.clone()
        }
    };
    let Some(c) = born(child) else {
        return vec![];
    };
    let (Some(inherited), Some(expressed)) = (&c.inherited, &c.expressed) else {
        return vec![];
    };
    let parents = lineage(c);
    let mut out = vec![];
    for kind in TraitKind::ALL {
        let (Some(x), Some(from)) = (expressed.get(&kind), inherited.get(&kind)) else {
            continue;
        };
        for (i, parent) in parents.iter().enumerate().take(2) {
            if &from[i] != x {
                continue;
            }
            let Some(p) = born(parent) else {
                continue; // a seed never born here: its founding draw
            };
            let (Some(p_inherited), Some(p_expressed)) = (&p.inherited, &p.expressed) else {
                continue; // a founder: no grandparent behind it
            };
            if p_expressed.get(&kind) == Some(x) {
                continue; // expressed in the parent: not hidden
            }
            let Some(p_from) = p_inherited.get(&kind) else {
                continue;
            };
            for (j, gp) in lineage(p).iter().enumerate().take(2) {
                if &p_from[j] == x {
                    out.push(Resurfaced {
                        kind,
                        atom: x.clone(),
                        parent: parent.clone(),
                        grandparent: gp.clone(),
                    });
                }
            }
        }
    }
    out
}
