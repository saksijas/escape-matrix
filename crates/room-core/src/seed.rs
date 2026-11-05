//! The seed-file format (design §5.1; retarget Task 4).
//!
//! `seeds/personas/<id>.json` is one [`Seed`]. A seed is read once, when a
//! room starts and draws its cast; after that the persona changes only
//! through events. It is not an event payload, so it lives outside
//! [`crate::kinds`].

use serde::{Deserialize, Serialize};

use crate::id::PersonaId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seed {
    pub id: PersonaId,
    pub name: String,
    /// 150–300 words, first person: what I believe, what I value, how I
    /// argue, what I refuse.
    pub philosophy: String,
    /// Three short first-person episodic lines.
    pub seed_memories: Vec<String>,
    pub tools_allowed: Vec<String>,
    /// Seated in every day-1 draw (Moderator, Innovator).
    pub fixed: bool,
}
