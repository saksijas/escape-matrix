//! Philosophy seeds and the day-1 cast draw (design §5.1; retarget Task 4).
//!
//! `seeds/personas/<id>.json` holds one [`Seed`] each. Seeds are read when
//! a room starts ([`crate::engine::Engine::start`]); a seed file edited
//! later never changes a persona that exists, because personas change only
//! through events.

use std::path::{Path, PathBuf};

use room_core::seed::Seed;

use crate::rng::{Rng, draw_seed};

/// The chair's persona id (rule `chair.moderator_id` defaults to it).
pub const MODERATOR_ID: &str = "moderator";
/// The fixed Innovator seat (knob `social.innovator_fixed`).
pub const INNOVATOR_ID: &str = "innovator";
// v0 Task 10
/// The tools a child is born with: every non-moderator seed's list.
pub const STANDARD_TOOLS: &[&str] = &[
    "web_search",
    "propose_rule",
    "vote",
    "contact_user",
    "reflect",
    "note_commons", // v1 Task 4 (D26): every new birth
];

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
    #[error("duplicate persona id {0}")]
    Duplicate(String),
}

/// The repo-relative path recorded as a seed version's evidence.
pub fn seed_evidence(seed: &Seed) -> String {
    format!("seeds/personas/{}.json", seed.id)
}

/// Every `<id>.json` in `dir`, strictly parsed (unknown fields rejected,
/// file name = id, no duplicates), sorted fixed seeds first, then by id.
pub fn load_seeds(dir: &Path) -> Result<Vec<Seed>, SeedError> {
    let io = |path: &Path| {
        let path = path.to_owned();
        move |source| SeedError::Io { path, source }
    };
    let mut seeds: Vec<Seed> = vec![];
    for entry in std::fs::read_dir(dir).map_err(io(dir))? {
        let path = entry.map_err(io(dir))?.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).map_err(io(&path))?;
        let seed: Seed = serde_json::from_str(&text).map_err(|source| SeedError::Parse {
            path: path.clone(),
            source,
        })?;
        if path.file_stem().and_then(|s| s.to_str()) != Some(seed.id.as_str()) {
            return Err(SeedError::NameMismatch {
                path,
                id: seed.id.as_str().to_owned(),
            });
        }
        if seeds.iter().any(|s| s.id == seed.id) {
            return Err(SeedError::Duplicate(seed.id.as_str().to_owned()));
        }
        seeds.push(seed);
    }
    seeds.sort_by(|a, b| (!a.fixed, &a.id).cmp(&(!b.fixed, &b.id)));
    Ok(seeds)
}

/// The day-1 cast: every fixed seed (in id order), then a deterministic
/// draw from the rest, seeded by `draw_seed(rng_seed, &["cast"])`, until
/// `population` seats are filled. Never longer than the library; if
/// `population` is below the fixed count, the fixed seeds are cut in id
/// order ([`crate::engine::Engine::start`] refuses that case first).
pub fn draw_cast(seeds: &[Seed], population: usize, rng_seed: u64) -> Vec<Seed> {
    let mut fixed: Vec<&Seed> = seeds.iter().filter(|s| s.fixed).collect();
    let mut rest: Vec<&Seed> = seeds.iter().filter(|s| !s.fixed).collect();
    fixed.sort_by(|a, b| a.id.cmp(&b.id));
    rest.sort_by(|a, b| a.id.cmp(&b.id));
    Rng::for_draw(rng_seed, &["cast"]).shuffle(&mut rest);
    fixed
        .into_iter()
        .chain(rest)
        .take(population)
        .cloned()
        .collect()
}

// v1 Task 3 (design v1 §5.1)
/// The rng seed of a process's `room_index`-th room (1-based): its own
/// seed, so each room draws its own cast (`hash(rng_seed, room_index)`),
/// recorded as that room's `room.started.rng_seed`. Deterministic: the
/// same base seed and index always give the same room seed.
pub fn room_rng_seed(rng_seed: u64, room_index: u32) -> u64 {
    draw_seed(rng_seed, &["room", &room_index.to_string()])
}

// v2 Task 1 (design v2 §5.1, D44)
/// A persona's gene at first birth: a weighted draw from `pool` seeded by
/// `draw_seed(rng_seed, ["gene", persona_id])`. `rng_seed` is the room's
/// own seed ([`room_rng_seed`]`(base, room_index)`), so the draw is
/// `hash(rng_seed, room_index, persona_id)`: deterministic, its own per
/// room, and independent of seating order.
pub fn draw_gene(
    pool: &room_core::config::Pool,
    rng_seed: u64,
    persona: &room_core::id::PersonaId,
) -> room_core::config::ModelRef {
    pool.draw(draw_seed(rng_seed, &["gene", persona.as_str()]))
}
