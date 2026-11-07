//! Trait strength per room, derived from events (v2.2 Task 4; design v2.2
//! G5, G9).
//!
//! A computed query, not a projection table: strength is a fold over four
//! event kinds of one room, so there is no row to keep in step with the
//! projector, nothing to migrate and nothing replay could get out of order.
//! The log is the only input; a replay gives the same numbers by
//! construction.
//!
//! **The fold.** Every library atom starts at its `base_strength`. The
//! room's events are read in `seq` order:
//! - `persona.born` with a `genotype`, and `persona.genotype_recorded`, make
//!   that persona a **carrier** of each atom in its genotype (either
//!   allele, expressed or not; an atom in both alleles counts once). A
//!   persona's genes count only from the event that records them on, so an
//!   upgraded pre-v2.2 persona's earlier history moves nothing.
//! - `persona.born`: each persona in `parents` (in recorded order) is a
//!   carrier that had a child: +[`STEP`] to each atom it carries. Two
//!   parents carrying one atom lift it twice. This happens after the
//!   newborn's expression, which read the strengths before its own birth.
//! - `supervisor.judged` with verdict `evolving` (the nominee is kept):
//!   +[`STEP`] to each atom of the judged persona.
//! - `persona.retired`: −[`STEP`] to each atom of the retired persona.
//!
//! **The clamp**, at every step, in that order: a rise is
//! `max(s, min(s + STEP, MAX))` and a fall `min(s, max(s − STEP, MIN))`.
//! So a step saturates at the bound and is then lost (never banked: an
//! atom held at 0.95 by fifteen survivals is 0.90 after one retirement),
//! and a step never moves an atom the other way (a base outside the
//! bounds stays put until a step moves it inward). Within one event all
//! steps share a sign, so their order there cannot matter.
//!
//! Arithmetic is in integer units of 1/10 000 (`base_strength` rounded),
//! so equal strengths compare equal and tie-breaks are exact; the result
//! is `units / 10 000`.

use std::collections::{BTreeMap, BTreeSet};

use room_core::id::RoomId;
use room_core::traits::{Genotype, TraitLibrary};
use serde_json::Value;

use crate::{Store, StoreError};

/// One step of survival, parenthood or retirement (G9).
pub const STEP: f64 = 0.05;
/// The clamp's floor (G9).
pub const MIN: f64 = 0.05;
/// The clamp's ceiling (G9).
pub const MAX: f64 = 0.95;

const UNIT: f64 = 10_000.0;
const STEP_U: i64 = 500;
const MIN_U: i64 = 500;
const MAX_U: i64 = 9_500;

/// Which prefix of the room's log a strength is read at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrengthAsOf {
    /// Every event so far.
    Now,
    /// Every event with `seq` below this one (the strengths a birth at
    /// that `seq` was expressed by).
    BeforeSeq(u64),
    /// Every event of sim day `day` or earlier, and every event outside a
    /// day (births and retirements always carry one).
    ThroughDay(u32),
}

/// One atom whose strength moved on a day (for the daily report).
#[derive(Debug, Clone, PartialEq)]
pub struct StrengthChange {
    pub atom_id: String,
    /// At the end of the day before.
    pub from: f64,
    /// At the end of the day.
    pub to: f64,
    /// Steps up that day that moved it (a step lost at the ceiling is not
    /// counted).
    pub rises: u32,
    /// Steps down that day that moved it.
    pub falls: u32,
}

fn units(x: f64) -> i64 {
    // Library validation keeps base strengths in 0..1, so this fits.
    (x * UNIT).round() as i64
}

fn value(u: i64) -> f64 {
    u as f64 / UNIT
}

/// The running fold: per atom, its strength in units.
struct Fold {
    s: BTreeMap<String, i64>,
    carriers: BTreeMap<String, BTreeSet<String>>,
}

impl Fold {
    fn new(lib: &TraitLibrary) -> Self {
        Fold {
            s: lib
                .atoms()
                .iter()
                .map(|a| (a.id.clone(), units(a.base_strength)))
                .collect(),
            carriers: BTreeMap::new(),
        }
    }

    fn carry(&mut self, persona: &str, genotype: &Value) -> Result<(), StoreError> {
        let g: Genotype = serde_json::from_value(genotype.clone())?;
        let atoms = g.into_values().flatten().collect();
        self.carriers.insert(persona.to_owned(), atoms);
        Ok(())
    }

    /// Steps each atom `persona` carries up (`rise`) or down; calls `moved`
    /// with each atom it actually moved and its value before. Unknown atoms (a library that lost
    /// them) and personas without genes move nothing.
    fn step(&mut self, persona: &str, rise: bool, moved: &mut dyn FnMut(&str, bool, i64)) {
        let Some(atoms) = self.carriers.get(persona) else {
            return;
        };
        for atom in atoms {
            let Some(s) = self.s.get_mut(atom) else {
                continue;
            };
            let next = if rise {
                (*s).max((*s + STEP_U).min(MAX_U))
            } else {
                (*s).min((*s - STEP_U).max(MIN_U))
            };
            if next != *s {
                let prev = std::mem::replace(s, next);
                moved(atom, rise, prev);
            }
        }
    }
}

/// One strength-moving or carrier-making event: (seq, day, kind, payload).
type Row = (u64, Option<u32>, String, Value);

/// A fold observer: `(day, atom, rise, before)` of each step that moved.
type Moved<'a> = dyn FnMut(Option<u32>, &str, bool, i64) + 'a;

impl Store {
    fn strength_rows(&self, room: &RoomId) -> Result<Vec<Row>, StoreError> {
        let mut stmt = self.conn().prepare(
            "SELECT seq, json_extract(json, '$.day'), kind, json_extract(json, '$.payload') \
             FROM events WHERE session_id = ?1 AND kind IN \
             ('persona.born', 'persona.genotype_recorded', 'supervisor.judged', \
              'persona.retired') ORDER BY seq",
        )?;
        let rows = stmt.query_map([room.as_str()], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<u32>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut out = vec![];
        for row in rows {
            let (seq, day, kind, payload) = row?;
            let seq = u64::try_from(seq).unwrap_or_default();
            out.push((seq, day, kind, serde_json::from_str(&payload)?));
        }
        Ok(out)
    }

    /// Folds `rows` into `fold`; `moved(day, atom, rise, before)` sees
    /// each step that moved an atom.
    fn fold(
        fold: &mut Fold,
        rows: &[Row],
        moved: &mut Moved<'_>,
    ) -> Result<(), StoreError> {
        let id = |p: &Value| p["persona_id"].as_str().unwrap_or_default().to_owned();
        for (_, day, kind, p) in rows {
            let mut on = |atom: &str, rise: bool, before: i64| moved(*day, atom, rise, before);
            match kind.as_str() {
                "persona.born" => {
                    if let Some(parents) = p["parents"].as_array() {
                        for parent in parents.iter().filter_map(Value::as_str) {
                            fold.step(parent, true, &mut on);
                        }
                    }
                    if !p["genotype"].is_null() {
                        fold.carry(&id(p), &p["genotype"])?;
                    }
                }
                "persona.genotype_recorded" => fold.carry(&id(p), &p["genotype"])?,
                "supervisor.judged" if p["verdict"] == "evolving" => {
                    fold.step(&id(p), true, &mut on);
                }
                "persona.retired" => fold.step(&id(p), false, &mut on),
                _ => {}
            }
        }
        Ok(())
    }

    // v2.2 Task 4 (G9)
    /// Every library atom's strength in `room` at `at` (see the module doc).
    pub fn trait_strengths_as_of(
        &self,
        room: &RoomId,
        lib: &TraitLibrary,
        at: StrengthAsOf,
    ) -> Result<BTreeMap<String, f64>, StoreError> {
        let rows: Vec<Row> = self
            .strength_rows(room)?
            .into_iter()
            .filter(|(seq, day, _, _)| match at {
                StrengthAsOf::Now => true,
                StrengthAsOf::BeforeSeq(s) => *seq < s,
                StrengthAsOf::ThroughDay(d) => day.is_none_or(|x| x <= d),
            })
            .collect();
        let mut fold = Fold::new(lib);
        Self::fold(&mut fold, &rows, &mut |_, _, _, _| {})?;
        Ok(fold.s.into_iter().map(|(k, u)| (k, value(u))).collect())
    }

    // v2.2 Task 4 (G9)
    /// Every library atom's current strength in `room`.
    pub fn trait_strengths(
        &self,
        room: &RoomId,
        lib: &TraitLibrary,
    ) -> Result<BTreeMap<String, f64>, StoreError> {
        self.trait_strengths_as_of(room, lib, StrengthAsOf::Now)
    }

    // v2.2 Task 4 (G9)
    /// Atom `id`'s current strength in `room`; `None` if the library has
    /// no such atom.
    pub fn trait_strength(
        &self,
        room: &RoomId,
        lib: &TraitLibrary,
        id: &str,
    ) -> Result<Option<f64>, StoreError> {
        Ok(self.trait_strengths(room, lib)?.remove(id))
    }

    // v2.2 Task 4 (G16, for the daily report)
    /// The atoms whose strength moved on sim day `day`, in id order: end of
    /// the day before against end of the day, with the steps that moved
    /// them. An atom that rose and fell back is listed with `from == to`.
    pub fn trait_strength_changes(
        &self,
        room: &RoomId,
        lib: &TraitLibrary,
        day: u32,
    ) -> Result<Vec<StrengthChange>, StoreError> {
        let rows: Vec<Row> = self
            .strength_rows(room)?
            .into_iter()
            .filter(|r| r.1.is_none_or(|x| x <= day))
            .collect();
        let mut fold = Fold::new(lib);
        let mut from: BTreeMap<String, i64> = BTreeMap::new();
        let mut steps: BTreeMap<String, (u32, u32)> = BTreeMap::new();
        Self::fold(&mut fold, &rows, &mut |d, atom, rise, before| {
            if d != Some(day) {
                return;
            }
            from.entry(atom.to_owned()).or_insert(before);
            let e = steps.entry(atom.to_owned()).or_default();
            if rise {
                e.0 += 1;
            } else {
                e.1 += 1;
            }
        })?;
        Ok(from
            .into_iter()
            .map(|(atom, f)| {
                let (rises, falls) = steps[&atom];
                StrengthChange {
                    to: value(fold.s[&atom]),
                    from: value(f),
                    atom_id: atom,
                    rises,
                    falls,
                }
            })
            .collect())
    }
}
