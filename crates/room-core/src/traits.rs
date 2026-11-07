//! The trait library (v2.2 Task 1; design G6–G8, G15, G17).
//!
//! `seeds/traits/*.json` holds small first-person atoms of character, each
//! labelled with its source (a seed persona, a historical figure or an
//! archetype). Births will draw alleles from it (G3, G10–G12). Like a seed
//! file it is read once, outside the event log; a genotype records atom ids.
//!
//! The text of an atom reaches prompts later, so validation keeps ids,
//! kinds and source names out of it (G15), and keeps living people out of
//! the whole library (G8).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The eight kinds of trait (G6, G17).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TraitKind {
    Belief,
    Temperament,
    Values,
    Argues,
    Refuses,
    Failure,
    Watches,
    Wants,
}

impl TraitKind {
    pub const ALL: [TraitKind; 8] = [
        TraitKind::Belief,
        TraitKind::Temperament,
        TraitKind::Values,
        TraitKind::Argues,
        TraitKind::Refuses,
        TraitKind::Failure,
        TraitKind::Watches,
        TraitKind::Wants,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TraitKind::Belief => "belief",
            TraitKind::Temperament => "temperament",
            TraitKind::Values => "values",
            TraitKind::Argues => "argues",
            TraitKind::Refuses => "refuses",
            TraitKind::Failure => "failure",
            TraitKind::Watches => "watches",
            TraitKind::Wants => "wants",
        }
    }
}

// v2.2 Task 2 (design v2.2 G3, G10)
/// A persona's genotype: two alleles (atom ids) of every trait kind, in
/// kind order.
pub type Genotype = BTreeMap<TraitKind, [String; 2]>;
/// The expressed allele (atom id) of each kind.
pub type Expressed = BTreeMap<TraitKind, String>;

/// Where an atom comes from; also its source group for coverage checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Seed,
    Historical,
    Archetype,
}

impl SourceKind {
    pub const ALL: [SourceKind; 3] = [
        SourceKind::Seed,
        SourceKind::Historical,
        SourceKind::Archetype,
    ];

    /// The id prefix every atom of this group carries.
    pub fn id_prefix(self) -> &'static str {
        match self {
            SourceKind::Seed => "seed.",
            SourceKind::Historical => "hist.",
            SourceKind::Archetype => "arch.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub kind: SourceKind,
    /// A seed's display name, a historical figure, or an archetype.
    pub name: String,
}

/// One trait atom (G7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Atom {
    /// Stable and readable: `seed.<persona id>.<kind>`, `hist.<who>.<kind>[.n]`,
    /// `arch.<who>.<kind>[.n]`.
    pub id: String,
    pub kind: TraitKind,
    /// First person, one or two sentences.
    pub text: String,
    pub source: Source,
    /// How dominant the atom starts in every room (0..1, G9).
    pub base_strength: f64,
    /// A seed atom written for a kind its seed has no paragraph for.
    #[serde(default, skip_serializing_if = "is_false")]
    pub derived: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Longest atom text, in characters.
pub const MAX_TEXT_CHARS: usize = 300;
/// Most sentences in an atom text.
pub const MAX_SENTENCES: usize = 2;

/// Living people that must never appear anywhere in the library (G8):
/// current world leaders and tech chiefs. Matched as whole words, any case.
/// Surnames are listed only where they are not ordinary English words.
pub const FORBIDDEN_NAMES: &[&str] = &[
    "Donald Trump",
    "Joe Biden",
    "Kamala Harris",
    "Vladimir Putin",
    "Putin",
    "Xi Jinping",
    "Jinping",
    "Volodymyr Zelensky",
    "Zelensky",
    "Zelenskyy",
    "Narendra Modi",
    "Emmanuel Macron",
    "Macron",
    "Recep Tayyip Erdogan",
    "Erdogan",
    "Benjamin Netanyahu",
    "Netanyahu",
    "Keir Starmer",
    "Starmer",
    "Giorgia Meloni",
    "Meloni",
    "Olaf Scholz",
    "Friedrich Merz",
    "Ursula von der Leyen",
    "Kim Jong Un",
    "Elon Musk",
    "Mark Zuckerberg",
    "Zuckerberg",
    "Jeff Bezos",
    "Bezos",
    "Sam Altman",
    "Sundar Pichai",
    "Pichai",
    "Satya Nadella",
    "Nadella",
    "Tim Cook",
    "Jensen Huang",
    "Bill Gates",
    "Dario Amodei",
    "Amodei",
    "Demis Hassabis",
    "Hassabis",
];

/// Whether `needle` occurs in `hay` as a whole word or phrase, ignoring
/// case: the characters either side are not letters or digits.
pub fn contains_word(hay: &str, needle: &str) -> bool {
    let hay = hay.to_lowercase();
    let needle = needle.to_lowercase();
    if needle.is_empty() {
        return false;
    }
    let mut from = 0;
    while let Some(pos) = hay[from..].find(&needle) {
        let start = from + pos;
        let end = start + needle.len();
        let before = hay[..start].chars().next_back();
        let after = hay[end..].chars().next();
        let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
        if edge(before) && edge(after) {
            return true;
        }
        from = start + hay[start..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Sentences in `text`: runs of `.`, `!` or `?` followed by whitespace or
/// the end.
fn sentences(text: &str) -> usize {
    let chars: Vec<char> = text.trim().chars().collect();
    let mut n = 0;
    for (i, c) in chars.iter().enumerate() {
        let terminal = matches!(c, '.' | '!' | '?');
        let next = chars.get(i + 1);
        if terminal && next.is_none_or(|n| n.is_whitespace()) {
            n += 1;
        }
    }
    if n == 0 && !chars.is_empty() { 1 } else { n }
}

/// One thing wrong with a library.
#[derive(Debug, Clone, PartialEq)]
pub enum Problem {
    DuplicateId(String),
    BadId {
        id: String,
    },
    MissingKind {
        group: SourceKind,
        kind: TraitKind,
    },
    StrengthOutOfRange {
        id: String,
        strength: f64,
    },
    BlankText(String),
    TooManySentences {
        id: String,
        sentences: usize,
    },
    TextTooLong {
        id: String,
        chars: usize,
    },
    SourceNameInText {
        id: String,
        name: String,
    },
    KindWordInText {
        id: String,
        word: String,
    },
    IdInText {
        id: String,
        other: String,
    },
    ForbiddenName {
        id: String,
        name: String,
    },
    // v2.2 Task 3 (Task 1 review)
    /// The id's third segment (`<group>.<who>.<kind>[.n]`) is not `kind`.
    IdKindMismatch {
        id: String,
        kind: TraitKind,
    },
    /// `derived` on an atom that is not a seed atom.
    DerivedNotSeed {
        id: String,
    },
    /// One seed's atoms carry two source names; `expected` is the first.
    SeedNameMismatch {
        id: String,
        name: String,
        expected: String,
    },
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Problem::DuplicateId(id) => write!(f, "{id}: duplicate id"),
            Problem::BadId { id } => write!(
                f,
                "{id}: id must be lowercase [a-z0-9.-] and start with its group's prefix"
            ),
            Problem::MissingKind { group, kind } => {
                write!(f, "{group:?} group has no {} atom", kind.as_str())
            }
            Problem::StrengthOutOfRange { id, strength } => {
                write!(f, "{id}: base_strength {strength} is outside 0..1")
            }
            Problem::BlankText(id) => write!(f, "{id}: blank text"),
            Problem::TooManySentences { id, sentences } => {
                write!(f, "{id}: {sentences} sentences (max {MAX_SENTENCES})")
            }
            Problem::TextTooLong { id, chars } => {
                write!(f, "{id}: {chars} chars (max {MAX_TEXT_CHARS})")
            }
            Problem::SourceNameInText { id, name } => {
                write!(f, "{id}: text names source {name:?}")
            }
            Problem::KindWordInText { id, word } => {
                write!(f, "{id}: text uses kind word {word:?}")
            }
            Problem::IdInText { id, other } => write!(f, "{id}: text contains id {other}"),
            Problem::ForbiddenName { id, name } => {
                write!(f, "{id}: names a living person ({name})")
            }
            Problem::IdKindMismatch { id, kind } => {
                write!(f, "{id}: the id's kind segment is not {}", kind.as_str())
            }
            Problem::DerivedNotSeed { id } => {
                write!(f, "{id}: only a seed atom may be derived")
            }
            Problem::SeedNameMismatch { id, name, expected } => write!(
                f,
                "{id}: source name {name:?}, but this seed's atoms say {expected:?}"
            ),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TraitError {
    #[error("cannot read trait library {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("trait file {path} does not parse: {source}")]
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("trait library is invalid ({} problems)", .0.len())]
    Invalid(Vec<Problem>),
}

/// The validated library, atoms sorted by id.
#[derive(Debug, Clone, PartialEq)]
pub struct TraitLibrary {
    atoms: Vec<Atom>,
}

impl TraitLibrary {
    /// Reads every `*.json` file in `dir` (each a JSON array of atoms) and
    /// validates the whole.
    pub fn load(dir: &Path) -> Result<Self, TraitError> {
        let io = |source| TraitError::Io {
            path: dir.to_path_buf(),
            source,
        };
        let mut files = vec![];
        for entry in std::fs::read_dir(dir).map_err(io)? {
            let path = entry.map_err(io)?.path();
            if path.is_file() && path.extension().is_some_and(|x| x == "json") {
                files.push(path);
            }
        }
        files.sort();
        let mut atoms = vec![];
        for path in files {
            let text = std::fs::read_to_string(&path).map_err(|source| TraitError::Io {
                path: path.clone(),
                source,
            })?;
            let mut more: Vec<Atom> =
                serde_json::from_str(&text).map_err(|source| TraitError::Parse { path, source })?;
            atoms.append(&mut more);
        }
        Self::from_atoms(atoms)
    }

    /// Validates `atoms` as a whole library. Every problem is reported.
    pub fn from_atoms(mut atoms: Vec<Atom>) -> Result<Self, TraitError> {
        let problems = validate(&atoms);
        if !problems.is_empty() {
            return Err(TraitError::Invalid(problems));
        }
        atoms.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(TraitLibrary { atoms })
    }

    pub fn atoms(&self) -> &[Atom] {
        &self.atoms
    }

    pub fn get(&self, id: &str) -> Option<&Atom> {
        self.atoms
            .binary_search_by(|a| a.id.as_str().cmp(id))
            .ok()
            .map(|i| &self.atoms[i])
    }

    /// Every atom of `kind`, in id order.
    pub fn of_kind(&self, kind: TraitKind) -> impl Iterator<Item = &Atom> {
        self.atoms.iter().filter(move |a| a.kind == kind)
    }

    /// A seed persona's own atom of `kind` (G11): `seed.<seed id>.<kind>`.
    pub fn seed_atom(&self, seed_id: &str, kind: TraitKind) -> Option<&Atom> {
        self.get(&format!("seed.{seed_id}.{}", kind.as_str()))
    }
}

fn validate(atoms: &[Atom]) -> Vec<Problem> {
    let mut problems = vec![];

    let mut seen = BTreeSet::new();
    for a in atoms {
        if !seen.insert(a.id.as_str()) {
            problems.push(Problem::DuplicateId(a.id.clone()));
        }
        let id_ok = !a.id.is_empty()
            && a.id.starts_with(a.source.kind.id_prefix())
            && a.id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-');
        if !id_ok {
            problems.push(Problem::BadId { id: a.id.clone() });
        }
        // v2.2 Task 3 (Task 1 review): `<group>.<who>.<kind>[.n]`, so
        // `seed_atom` and every reader of an id agree with `kind`.
        if a.id.split('.').nth(2) != Some(a.kind.as_str()) {
            problems.push(Problem::IdKindMismatch {
                id: a.id.clone(),
                kind: a.kind,
            });
        }
        if a.derived && a.source.kind != SourceKind::Seed {
            problems.push(Problem::DerivedNotSeed { id: a.id.clone() });
        }
    }

    // v2.2 Task 3 (Task 1 review): one source name per seed id.
    let mut seed_names: BTreeMap<&str, &str> = BTreeMap::new();
    for a in atoms.iter().filter(|a| a.source.kind == SourceKind::Seed) {
        let Some(seed) = a.id.split('.').nth(1) else {
            continue;
        };
        let expected = *seed_names.entry(seed).or_insert(a.source.name.as_str());
        if expected != a.source.name {
            problems.push(Problem::SeedNameMismatch {
                id: a.id.clone(),
                name: a.source.name.clone(),
                expected: expected.to_owned(),
            });
        }
    }

    let covered: BTreeSet<(SourceKind, TraitKind)> =
        atoms.iter().map(|a| (a.source.kind, a.kind)).collect();
    for group in SourceKind::ALL {
        for kind in TraitKind::ALL {
            if !covered.contains(&(group, kind)) {
                problems.push(Problem::MissingKind { group, kind });
            }
        }
    }

    let names: BTreeSet<&str> = atoms.iter().map(|a| a.source.name.as_str()).collect();
    for a in atoms {
        let s = a.base_strength;
        if !(s.is_finite() && (0.0..=1.0).contains(&s)) {
            problems.push(Problem::StrengthOutOfRange {
                id: a.id.clone(),
                strength: s,
            });
        }

        let text = a.text.trim();
        if text.is_empty() {
            problems.push(Problem::BlankText(a.id.clone()));
        } else {
            let n = sentences(text);
            if n > MAX_SENTENCES {
                problems.push(Problem::TooManySentences {
                    id: a.id.clone(),
                    sentences: n,
                });
            }
            let chars = text.chars().count();
            if chars > MAX_TEXT_CHARS {
                problems.push(Problem::TextTooLong {
                    id: a.id.clone(),
                    chars,
                });
            }
        }

        for name in &names {
            if contains_word(&a.text, name) {
                problems.push(Problem::SourceNameInText {
                    id: a.id.clone(),
                    name: (*name).to_string(),
                });
            }
        }
        for kind in TraitKind::ALL {
            if contains_word(&a.text, kind.as_str()) {
                problems.push(Problem::KindWordInText {
                    id: a.id.clone(),
                    word: kind.as_str().to_string(),
                });
            }
        }
        let lower = a.text.to_lowercase();
        for other in atoms {
            if !other.id.is_empty() && lower.contains(&other.id) {
                problems.push(Problem::IdInText {
                    id: a.id.clone(),
                    other: other.id.clone(),
                });
            }
        }
        for name in FORBIDDEN_NAMES {
            if [&a.id, &a.text, &a.source.name]
                .iter()
                .any(|field| contains_word(field, name))
            {
                problems.push(Problem::ForbiddenName {
                    id: a.id.clone(),
                    name: (*name).to_string(),
                });
            }
        }
    }
    problems
}
