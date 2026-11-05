//! Persona seeds and first-boot seeding (spec §5, §7; plan Task 4).
//!
//! retarget Task 1: the 31 seed files still use the morning spec's core
//! shape, so [`PersonaCore`] lives here as the seed-file format until
//! Task 4 rewrites the seeds as philosophies (`room_core::kinds::Seed`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use room_core::event::{Actor, By, ByKind, Provenance};
use room_core::id::PersonaId;
use room_core::json::Finite;
use room_core::kinds::{BirthKind, EventKind, Mutation, PersonaBorn, PersonaVersioned};
use room_store::{Store, StoreError};

/// Legacy seed-file format (spec §7 persona core). Task 4 replaces it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonaCore {
    pub id: PersonaId,
    pub bucket: String,
    pub name: String,
    pub role: String,
    pub voice: String,
    pub goals: Vec<String>,
    pub biases: Vec<String>,
    pub traits: BTreeMap<String, Finite>,
    pub trait_bounds: BTreeMap<String, [Finite; 2]>,
    pub hard_rules: Vec<String>,
    pub tools_allowed: Vec<String>,
    pub core_version: u32,
    pub pinned: bool,
    /// Spec §5 "Remembers".
    pub remembers: Vec<String>,
    /// Spec §5 "Sample" line.
    pub sample: Option<String>,
    /// Spec §5.2 "When Moderator seats" (bench personas).
    pub seat_when: Option<String>,
}

impl PersonaCore {
    /// The v1 philosophy: role, voice, goals and biases as plain text.
    pub fn philosophy(&self) -> String {
        let mut parts = vec![self.role.clone(), self.voice.clone()];
        if !self.goals.is_empty() {
            parts.push(format!("Goals: {}.", self.goals.join("; ")));
        }
        if !self.biases.is_empty() {
            parts.push(format!("Biases: {}.", self.biases.join("; ")));
        }
        parts.join("\n")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SeedError {
    #[error("cannot read {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path} does not parse: {source}")]
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("{path}: file name must equal the persona id {id:?}")]
    NameMismatch { path: PathBuf, id: String },
    #[error("{id}: seed core_version must be 1")]
    Version { id: String },
    #[error("duplicate persona id {0}")]
    Duplicate(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

fn bucket_rank(bucket: &str) -> u8 {
    match bucket {
        "default" => 0,
        "bench" => 1,
        "teammate" => 2,
        _ => 3,
    }
}

/// Every `<id>.json` in `dir`, strictly parsed, sorted by bucket
/// (default, bench, teammate) then id.
pub fn load_seeds(dir: &Path) -> Result<Vec<PersonaCore>, SeedError> {
    let io = |path: &Path| {
        let path = path.to_owned();
        move |source| SeedError::Io { path, source }
    };
    let mut seeds: Vec<PersonaCore> = vec![];
    for entry in std::fs::read_dir(dir).map_err(io(dir))? {
        let path = entry.map_err(io(dir))?.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).map_err(io(&path))?;
        let core: PersonaCore = serde_json::from_str(&text).map_err(|source| SeedError::Parse {
            path: path.clone(),
            source,
        })?;
        if path.file_stem().and_then(|s| s.to_str()) != Some(core.id.as_str()) {
            return Err(SeedError::NameMismatch {
                path,
                id: core.id.as_str().to_owned(),
            });
        }
        if core.core_version != 1 {
            return Err(SeedError::Version {
                id: core.id.as_str().to_owned(),
            });
        }
        if seeds.iter().any(|s| s.id == core.id) {
            return Err(SeedError::Duplicate(core.id.as_str().to_owned()));
        }
        seeds.push(core);
    }
    seeds.sort_by(|a, b| (bucket_rank(&a.bucket), &a.id).cmp(&(bucket_rank(&b.bucket), &b.id)));
    Ok(seeds)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeedReport {
    pub seeded: usize,
    pub already_present: usize,
}

fn seed_provenance(id: &str) -> Provenance {
    Provenance {
        by: By {
            kind: ByKind::System,
            id: "seed".into(),
            via: "seed".into(),
        },
        reason: "first boot: philosophy from the committed seed file".into(),
        evidence: vec![format!("seeds/personas/{id}.json")],
    }
}

/// First boot: `persona.born` (birth kind `seed`, generation 0), then
/// `persona.versioned` v1 caused by it, for every seed not yet in the
/// store. Idempotent; a persona born without a version (crash between the
/// two appends) gets its version on the next boot. Changed seed files never overwrite a
/// persona that exists: personas change only through events.
pub fn seed_personas(store: &mut Store, seeds: &[PersonaCore]) -> Result<SeedReport, SeedError> {
    let mut report = SeedReport {
        seeded: 0,
        already_present: 0,
    };
    for core in seeds {
        let id = core.id.as_str();
        let exists = |table: &str| -> Result<bool, StoreError> {
            Ok(store.conn().query_row(
                &format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE persona_id = ?1)"),
                [id],
                |r| r.get(0),
            )?)
        };
        let (born, versioned) = (exists("personas")?, exists("persona_versions")?);
        if born && versioned {
            report.already_present += 1;
            continue;
        }
        let born_id = if born {
            store
                .conn()
                .query_row(
                    "SELECT e.id FROM personas p JOIN events e ON e.seq = p.event_seq \
                 WHERE p.persona_id = ?1",
                    [id],
                    |r| r.get::<_, String>(0),
                )
                .map_err(StoreError::from)?
        } else {
            let new = store.new_event(
                Actor::system("seed"),
                EventKind::PersonaBorn(PersonaBorn {
                    persona_id: core.id.clone(),
                    name: core.name.clone(),
                    birth_kind: BirthKind::Seed,
                    parents: vec![],
                    generation: 0,
                    inherited_memory_ids: vec![],
                }),
            );
            store.append(new)?.id.as_str().to_owned()
        };
        let new = store
            .new_event(
                Actor::system("seed"),
                EventKind::PersonaVersioned(PersonaVersioned {
                    persona_id: core.id.clone(),
                    version: 1,
                    philosophy: core.philosophy(),
                    provenance: seed_provenance(id),
                    mutation: Mutation::None,
                    prev_version: None,
                    diff: String::new(),
                }),
            )
            .caused_by(room_core::id::EventId::new(born_id));
        store.append(new)?;
        report.seeded += 1;
    }
    Ok(report)
}
