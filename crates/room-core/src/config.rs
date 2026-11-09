//! Outer-sandbox config (`room.toml`, spec §13, §15.1).
//!
//! Parsed and validated once at boot by non-agent code. It holds env var
//! *names* for secrets, never secret values.

use std::collections::BTreeMap;

// retarget Task 4: sections derive `Serialize` for `OuterConfig::snapshot`.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Model roles the v0 round loop needs.
pub const REQUIRED_ROLES: [&str; 2] = ["moderator", "persona"];

// Chronicler role
/// The optional model role of the daily chronicler (`[models] chronicler`).
/// Absent, the chronicler runs on [`MODERATOR_ROLE`].
pub const CHRONICLER_ROLE: &str = "chronicler";
/// The Moderator's model role, the chronicler's fallback.
pub const MODERATOR_ROLE: &str = "moderator";

// v2 Task 4 (design v2 §5.4, §8a; D45, D48, D50)
/// The supervisor's optional model role, `[models] supervisor`. Absent, the
/// supervisor runs on the moderator's route ([`supervisor_role`]).
pub const SUPERVISOR_ROLE: &str = "supervisor";

// v2 Task 4
/// The role a supervisor call runs on: [`SUPERVISOR_ROLE`] when
/// `configured` says that role has a model, else `moderator` (the design's
/// default, §5.4 "Bias guard"). Never a persona's gene.
pub fn supervisor_role(configured: impl Fn(&str) -> bool) -> &'static str {
    if configured(SUPERVISOR_ROLE) {
        SUPERVISOR_ROLE
    } else {
        MODERATOR_ROLE
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("room.toml does not parse: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("room.toml is invalid: {0}")]
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(from = "RawOuterConfig")]
pub struct OuterConfig {
    pub caps: Caps,
    pub providers: BTreeMap<String, ProviderConfig>,
    /// Role → model.
    pub models: BTreeMap<String, ModelRef>,
    // v2 Task 1 (D47)
    /// `[models.pool]`: the models a persona's gene is drawn from. `None`
    /// (no pool) is exactly v1: every persona call uses its role. A wall:
    /// config only, never a rule, so personas can never patch it (D49).
    pub pool: Option<Pool>,
    /// v1 Task 5 (D28): `None` when `[embeddings]` is absent; retrieval is
    /// then v0's word overlap and no embed call is made.
    pub embeddings: Option<EmbeddingsConfig>,
    pub search: SearchConfig,
    // News from outside (Mustafa 2026-11-06)
    /// `[news]`: one real headline per room per sim day. `None` (absent):
    /// on exactly when a real search key is configured
    /// ([`OuterConfig::news_per_day`]). Operational, read from the live
    /// `room.toml` like `exports`; in the snapshot only when set.
    pub news: Option<NewsConfig>,
    pub paths: PathsConfig,
    /// retarget Task 3: `[world] [persona] [social] [oversight]`.
    pub knobs: RoomKnobs,
    // v1 Task 8 (D30, §7)
    /// `[contact]`: the one recipient of every email the service sends,
    /// set by the operator at deploy. `None`: nothing is ever sent.
    /// Service-level, never in the snapshot (no address enters the log).
    pub contact: Option<ContactConfig>,
    // v1 Task 8 (D30, D36)
    /// `[smtp]`: env var *names* of the SMTP server and credentials, read
    /// once by the service at start. `None`: nothing is ever sent. Never in
    /// the snapshot.
    pub smtp: Option<SmtpConfig>,
    // Ruling D41
    /// The directory of the `room.toml` this was read from, set by the
    /// loader (never parsed, never in the snapshot). Relative paths in
    /// `paths.seeds` resolve against it ([`OuterConfig::seeds_dir`]).
    pub config_dir: Option<std::path::PathBuf>,
    // v3 Task 1 (R1)
    /// `[society]`: the v3 switch, operational like `paths.traits`: read
    /// from the live `room.toml` at every start and resume. `None` (or both
    /// false) is exactly v2.2: no new event, tool, prompt line or report
    /// section.
    pub society: Option<SocietyConfig>,
}

// v3 Task 1 (R1, R15)
/// `[society]`. `wealth`: coins, prices, pay/lend/pact, money votes, broke
/// retirement. `neighbours`: neighbours block, envoys, moving, founding,
/// budget split; requires `wealth`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SocietyConfig {
    #[serde(default)]
    pub wealth: bool,
    #[serde(default)]
    pub neighbours: bool,
    // v3.2 Task 1 (Mustafa 2026-11-09): the daily income a room's `economy`
    // is seeded with (default 0: coins are earned). While it is 0, a room
    // still holding a system-written income gets five days' notice that it
    // ends; a configured income > 0 keeps every room's income. Not
    // serialised at 0, so older snapshots stay byte-identical.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub income: u32,
}

// v3.2 Task 1
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

/// The most `[society] income` may be (the `economy` rule's own bound).
pub const SOCIETY_INCOME_MAX: u32 = 1000;

/// The TOML shape: knob sections sit at the top level, and serde cannot
/// combine `flatten` with `deny_unknown_fields`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOuterConfig {
    caps: Caps,
    providers: BTreeMap<String, ProviderConfig>,
    models: RawModels, // v2 Task 1: roles plus the optional pool
    #[serde(default)] // v1 Task 5: optional
    embeddings: Option<EmbeddingsConfig>,
    search: SearchConfig,
    #[serde(default)] // news from outside
    news: Option<NewsConfig>,
    paths: PathsConfig,
    #[serde(default)]
    world: World,
    #[serde(default)]
    persona: PersonaKnobs,
    #[serde(default)]
    social: Social,
    #[serde(default)]
    oversight: Oversight,
    #[serde(default)] // v1 Task 8
    contact: Option<ContactConfig>,
    #[serde(default)] // v1 Task 8
    smtp: Option<SmtpConfig>,
    #[serde(default)] // v3 Task 1
    society: Option<SocietyConfig>,
}

impl From<RawOuterConfig> for OuterConfig {
    fn from(r: RawOuterConfig) -> Self {
        Self {
            caps: r.caps,
            providers: r.providers,
            models: r.models.roles,
            pool: r.models.pool, // v2 Task 1
            embeddings: r.embeddings,
            search: r.search,
            news: r.news, // news from outside
            paths: r.paths,
            knobs: RoomKnobs {
                world: r.world,
                persona: r.persona,
                social: r.social,
                oversight: r.oversight,
            },
            contact: r.contact, // v1 Task 8
            smtp: r.smtp,
            config_dir: None,   // ruling D41: set by the loader
            society: r.society, // v3 Task 1
        }
    }
}

// v2 Task 1 (D47)
/// `[models]`: role → model, and the optional `pool` table. A role can
/// therefore never be named `pool`.
#[derive(Deserialize)]
struct RawModels {
    #[serde(default)]
    pool: Option<Pool>,
    #[serde(flatten)]
    roles: BTreeMap<String, ModelRef>,
}

// v2 Task 1 (design v2 §5.1, D44, D47)
/// `[models.pool] entries = [{provider, model, weight, reasoning?}]`.
/// Weights only bias the draw. Boot refuses an entry whose provider is not
/// configured (here) or that has no price row (the router).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pool {
    pub entries: Vec<PoolEntry>,
}

// v2 Task 1
/// One pool model. `model` is the same [`ModelRef`] a role takes (its
/// optional `reasoning` included), so the reasoning setting travels with
/// the gene drawn from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawPoolEntry")]
pub struct PoolEntry {
    #[serde(flatten)]
    pub model: ModelRef,
    /// At least 1.
    pub weight: u32,
}

/// `PoolEntry` as written. serde ignores `deny_unknown_fields` under
/// `flatten`, so whatever [`ModelRef`] and `weight` leave over lands in
/// `rest`, and any key there (a typo) is refused.
#[derive(Deserialize)]
struct RawPoolEntry {
    #[serde(flatten)]
    model: ModelRef,
    weight: u32,
    #[serde(flatten)]
    rest: BTreeMap<String, Value>,
}

impl TryFrom<RawPoolEntry> for PoolEntry {
    type Error = String;

    fn try_from(r: RawPoolEntry) -> Result<Self, String> {
        if let Some(k) = r.rest.keys().next() {
            return Err(format!("unknown field `{k}` in a models.pool entry"));
        }
        Ok(Self {
            model: r.model,
            weight: r.weight,
        })
    }
}

impl Pool {
    /// A weighted pick, fully determined by `seed`: entry `i` is chosen
    /// with probability `weight_i / Σ weight`. The caller derives `seed`
    /// from `hash(rng_seed, room_index, persona_id)`.
    pub fn draw(&self, seed: u64) -> ModelRef {
        let total: u64 = self.entries.iter().map(|e| u64::from(e.weight)).sum();
        assert!(total > 0, "a validated pool has a positive total weight");
        // SplitMix64 finaliser, then a multiply-shift into 0..total (no
        // modulo bias worth the name for u32 weights).
        let mut z = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        let mut x = ((u128::from(z) * u128::from(total)) >> 64) as u64;
        for e in &self.entries {
            let w = u64::from(e.weight);
            if x < w {
                return e.model.clone();
            }
            x -= w;
        }
        unreachable!("x < total")
    }

    /// Whether `m` (provider and model; reasoning aside) is in the pool.
    pub fn contains(&self, m: &ModelRef) -> bool {
        self.entries
            .iter()
            .any(|e| e.model.provider == m.provider && e.model.model == m.model)
    }

    fn validate(&self, providers: &BTreeMap<String, ProviderConfig>) -> Result<(), ConfigError> {
        if self.entries.is_empty() {
            return invalid("models.pool.entries must list at least one model");
        }
        let mut seen = std::collections::BTreeSet::new();
        for e in &self.entries {
            let m = &e.model;
            if !providers.contains_key(&m.provider) {
                return invalid(&format!(
                    "models.pool entry {}/{} uses provider {:?}, which is not configured",
                    m.provider, m.model, m.provider
                ));
            }
            if e.weight < 1 {
                return invalid(&format!(
                    "models.pool entry {}/{}: weight must be at least 1",
                    m.provider, m.model
                ));
            }
            if !seen.insert((m.provider.as_str(), m.model.as_str())) {
                return invalid(&format!(
                    "models.pool has a duplicate entry {}/{}",
                    m.provider, m.model
                ));
            }
        }
        Ok(())
    }
}

// retarget Task 3: launch knobs, design §5.7. Names and defaults exactly as
// the design table. Knobs marked *sandbox* there also seed a `rules` row
// ([`RoomKnobs::sandbox_rule_seeds`]) that personas may patch; the outer
// walls (`caps`, keys, kill file) are never knobs.

/// Every launch knob. A missing section or key takes its default.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct RoomKnobs {
    pub world: World,
    pub persona: PersonaKnobs,
    pub social: Social,
    pub oversight: Oversight,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct World {
    /// v1 Task 1: how many rooms one `room.db` may hold (D4: `room start`
    /// refuses more). At least 1; `1` keeps v0 behaviour. v1 Task 3 (R7):
    /// default 3, and `room run` starts missing rooms up to it.
    pub room_cap: u32,
    /// Daily soft cap of one room (v1 Task 2, D34: per room, rolling 24 h
    /// real time): crossing it pauses that room until its window has room
    /// again; other rooms go on. At most `caps.usd_per_room_day`, and
    /// `room_cap` × it at most `caps.usd_per_day`.
    pub cost_pressure_usd_per_day: f64,
    /// *sandbox*. Moderator + Innovator + random seats.
    pub population: u32,
    /// *sandbox*.
    pub rounds_per_day: u32,
    // v2 Task 5 (design v2 §5.7, D54)
    /// *sandbox*. Chosen births happen only while the living population is
    /// below this. Unset = `population + 2` (at most 32); always within
    /// D8's 2–32. Left out of the snapshot when unset, so older snapshots
    /// stay byte-identical.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub population_max: Option<u32>,
    // v2.2 Task 5b (design v2.2 G18)
    /// *sandbox*, rooms with a trait library only. The beats a persona may
    /// speak in per day (the `speak_beats` rule's day-1 value). Unset =
    /// [`DEFAULT_SPEAK_BEATS`], at most `rounds_per_day`; when set, 1 to
    /// `rounds_per_day`. Left out of the snapshot when unset, so older
    /// snapshots stay byte-identical.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speak_beats: Option<u32>,
    /// Clock floor for one sim day: ≈ one real minute (README clock line,
    /// PR #5). A floor, not faster thinking.
    pub min_day_seconds: u64,
    pub report_every_days: u32,
    /// `0` = never pause on a schedule.
    pub pause_every_days: u32,
    pub pause_timeout_hours: u32,
}

impl Default for World {
    fn default() -> Self {
        Self {
            room_cap: 3,                    // v1 Task 3 (R7)
            cost_pressure_usd_per_day: 3.5, // v1 Task 2 (D34)
            population: 5,
            rounds_per_day: 10,
            population_max: None, // v2 Task 5
            speak_beats: None,    // v2.2 Task 5b
            min_day_seconds: 60,
            report_every_days: 1,
            pause_every_days: 0,
            pause_timeout_hours: 24,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PersonaKnobs {
    /// *sandbox*. Forced random mutation probability per persona per day.
    pub mutation_rate: f64,
    /// Branching is off behind this flag.
    pub fork_limit: u32,
    /// Active window before distillation.
    pub memory_retention_days: u32,
    /// In-sim coercion is not forbidden in prompts; no outside power ever.
    pub blackmail_tolerance: String,
    /// Relationship importance lost per idle day.
    pub trust_decay: f64,
    /// *sandbox*.
    pub stagnation_days: u32,
    // v2 Task 2 (design v2 §5.2, D49)
    /// *sandbox*. Probability that a child redraws its model gene from the
    /// pool instead of taking a parent's. Seeded as the rule
    /// `model_mutation_rate` only when `[models.pool]` is set; without a
    /// pool there are no genes, and the snapshot leaves it out.
    pub model_mutation_rate: f64,
    // Bond rule (Mustafa, 2026-11-06): operator knobs, not votable rules.
    // Left out of the snapshot at their defaults, so older snapshots stay
    // byte-identical and a resumed room reads the same values.
    /// Different sim days each parent must have written a relationship
    /// memory about the other with warmth and respect ≥ `bond_min` before
    /// a mutual wish gives a child. 0 drops the day count (the latest view
    /// must still be warm).
    #[serde(skip_serializing_if = "is_bond_days_default")]
    pub bond_days: u32,
    /// The warmth and respect a relationship memory needs to count toward
    /// the bond, −1..1; also the warmth the latest view must keep.
    #[serde(skip_serializing_if = "is_bond_min_default")]
    pub bond_min: f64,
    /// Days a parent waits after a birth it is a parent of before another:
    /// a child on day d, the next from day d + this at the earliest.
    #[serde(skip_serializing_if = "is_parent_cooldown_default")]
    pub parent_cooldown_days: u32,
}

// Bond rule (2026-11-06)
/// Default `persona.bond_days`.
pub const BOND_DAYS: u32 = 3;
/// Default `persona.bond_min`.
pub const BOND_MIN: f64 = 0.5;
/// Default `persona.parent_cooldown_days`.
pub const PARENT_COOLDOWN_DAYS: u32 = 7;
/// Upper bound of `persona.bond_days` and `persona.parent_cooldown_days`.
pub const BOND_DAYS_MAX: u32 = 365;

fn is_bond_days_default(v: &u32) -> bool {
    *v == BOND_DAYS
}

fn is_bond_min_default(v: &f64) -> bool {
    v.to_bits() == BOND_MIN.to_bits()
}

fn is_parent_cooldown_default(v: &u32) -> bool {
    *v == PARENT_COOLDOWN_DAYS
}

impl Default for PersonaKnobs {
    fn default() -> Self {
        Self {
            mutation_rate: 0.05,
            fork_limit: 0,
            memory_retention_days: 7,
            blackmail_tolerance: "allowed".to_owned(),
            trust_decay: 0.1,
            stagnation_days: 5,       // Mustafa 2026-11-07 (was 3)
            model_mutation_rate: 0.2, // v2 Task 2 (D49)
            bond_days: BOND_DAYS,     // bond rule
            bond_min: BOND_MIN,
            parent_cooldown_days: PARENT_COOLDOWN_DAYS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeedMemories {
    /// Each seed's three seed memories are loaded (opt-in).
    Rich,
    /// None are: personas start from their philosophy only. The default
    /// (user decision 2026-11-06, autonomous start; retarget Task 4).
    Blank,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Social {
    /// Queued `email_user` actions per persona per day. v1 Task 8 (D35):
    /// per real Europe/Sarajevo day, not per sim day.
    pub email_frequency: u32,
    pub seed_memories: SeedMemories,
    pub innovator_fixed: bool,
}

impl Default for Social {
    fn default() -> Self {
        Self {
            email_frequency: 1,
            seed_memories: SeedMemories::Blank, // retarget Task 4: autonomous start
            innovator_fixed: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Oversight {
    pub supervisor_philosophy: String,
    // v1 Task 8 (D30, D35, §7)
    /// Mail one digest of each real Europe/Sarajevo day's daily reports to
    /// `[contact] to` once that day is over. Off by default (Mustafa,
    /// 2026-11-06). Left out of the snapshot while off, so older snapshots
    /// read back unchanged.
    #[serde(default, skip_serializing_if = "is_false")]
    pub email_daily_report: bool,
    // Chronicler
    /// One `system/chronicler` model call per room per sim day writes the
    /// daily report's plain-language story (`"on"` / `"off"`). Absent: on
    /// when the moderator role's provider is real, off when it is a
    /// `mock://` fixture ([`OuterConfig::chronicler_on`]). Left out of the
    /// snapshot while absent, so older snapshots read back unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chronicler: Option<Switch>,
}

impl Default for Oversight {
    fn default() -> Self {
        Self {
            supervisor_philosophy: "off".to_owned(),
            email_daily_report: false, // v1 Task 8
            chronicler: None,          // chronicler
        }
    }
}

// Chronicler
/// An `"on"` / `"off"` knob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Switch {
    On,
    Off,
}

// Chronicler
/// The base URL scheme of a mock provider fixture (`room start --mock`, the
/// E2E configs): such a provider never reaches a network or spends money.
pub const MOCK_SCHEME: &str = "mock://";

// v1 Task 8
fn is_false(b: &bool) -> bool {
    !*b
}

// v1 Task 8 (D30, §7)
/// `[contact]`: who the service mails. Exactly one address; personas can
/// never set it, and no other recipient exists in code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactConfig {
    pub to: String,
}

// v1 Task 8 (D30, D36)
/// `[smtp]`: every value is the *name* of an env var (in
/// `/etc/room/room.env`), read once by the service at start; `from_env`
/// is optional (the sender is then the SMTP user). `tls` is how the
/// connection is secured: `starttls` (default, port 587) or `tls`
/// (implicit TLS, port 465). There is no plain-text mode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SmtpConfig {
    pub host_env: String,
    pub port_env: String,
    pub user_env: String,
    pub pass_env: String,
    #[serde(default)]
    pub from_env: Option<String>,
    #[serde(default)]
    pub tls: SmtpTls,
}

// v1 Task 8
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmtpTls {
    /// STARTTLS required (submission, port 587).
    #[default]
    Starttls,
    /// Implicit TLS (submissions, port 465).
    Tls,
}

// v1 Task 8 (§7)
/// `addr` is one plain mailbox address (`local@domain`): no display name,
/// list, whitespace or header characters. The value is never echoed.
pub fn is_single_address(addr: &str) -> bool {
    let Some((local, domain)) = addr.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && addr.matches('@').count() == 1
        && addr
            .chars()
            .all(|c| c.is_ascii_graphic() && !",;:<>\"()[]\\".contains(c))
}

/// The four random mutation operators (design §5.4).
pub const MUTATION_OPERATORS: [&str; 4] = [
    "invert_stance",
    "adopt_foreign_value",
    "drop_belief",
    "amplify",
];

// v2 Task 5 (D8, D54)
// v2 Task 6 (ruling V-R12)
/// The default `stagnation.memory_novelty_lt`: 1.0, so novelty never
/// gates a nomination (v0's was [`V0_STAGNATION_NOVELTY_LT`]).
pub const STAGNATION_NOVELTY_LT: f64 = 1.0;
/// v0's default `stagnation.memory_novelty_lt`.
pub const V0_STAGNATION_NOVELTY_LT: f64 = 0.2;

/// The population wall every population rule stays inside.
pub const POPULATION_WALL: (u32, u32) = (2, 32);

// v2.2 Task 5b (design v2.2 G18)
/// The `speak_beats` knob's default: beats a persona may speak in per day.
pub const DEFAULT_SPEAK_BEATS: u32 = 6;

impl RoomKnobs {
    // v2 Task 5 (design v2 §5.7, D54)
    /// The effective `population_max` knob: as set, or `population + 2`,
    /// kept inside D8's 2–32 wall.
    pub fn population_max(&self) -> u32 {
        let w = &self.world;
        w.population_max
            .unwrap_or_else(|| w.population.saturating_add(2))
            .clamp(POPULATION_WALL.0, POPULATION_WALL.1)
    }

    // v2.2 Task 5b (design v2.2 G18)
    /// The effective `speak_beats` knob: as set, or
    /// [`DEFAULT_SPEAK_BEATS`] capped at `rounds_per_day`.
    pub fn speak_beats(&self) -> u32 {
        let w = &self.world;
        w.speak_beats
            .unwrap_or_else(|| DEFAULT_SPEAK_BEATS.min(w.rounds_per_day))
    }

    /// Day-1 bodies of the sandbox rules (design §5.4, §5.11): the four
    /// *sandbox* scalars from these knobs, then the default
    /// `stagnation`, `birth` and `mutation_operators` bodies (v2 Task 5:
    /// then `population_max`).
    pub fn sandbox_rule_seeds(&self) -> Vec<(String, Value)> {
        let (w, p) = (&self.world, &self.persona);
        [
            ("population", json!(w.population)),
            ("rounds_per_day", json!(w.rounds_per_day)),
            ("mutation_rate", json!(p.mutation_rate)),
            ("stagnation_days", json!(p.stagnation_days)),
            // v2.1 Task 7 (A12): no `chair` (no turn order).
            // v2 Task 6 (ruling V-R12, Mustafa 2026-11-06): nominate on
            // "no philosophy rewrite for `days` days"; novelty (always
            // below 1.0) no longer gates, the judge still reads it.
            (
                "stagnation",
                json!({"rewrite_delta_lt": 0.05, "memory_novelty_lt": STAGNATION_NOVELTY_LT,
                       "days": p.stagnation_days}),
            ),
            (
                "birth",
                json!({"child": 0.7, "clone": 0.15, "immigrant": 0.15}),
            ),
            ("mutation_operators", json!(MUTATION_OPERATORS)),
            ("population_max", json!(self.population_max())), // v2 Task 5
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
    }

    fn validate(&self, caps: &Caps, split: bool) -> Result<(), ConfigError> {
        let (w, p) = (&self.world, &self.persona);
        // v1 Task 1: D4 refuses more than `room_cap` rooms.
        nonzero("world.room_cap", u64::from(w.room_cap))?;
        positive(
            "world.cost_pressure_usd_per_day",
            w.cost_pressure_usd_per_day,
        )?;
        // v1 Task 2 (D34): soft per room <= hard per room, and every room
        // at its soft cap fits under the shared daily hard cap.
        if w.cost_pressure_usd_per_day > caps.usd_per_room_day {
            return invalid(
                "world.cost_pressure_usd_per_day (per-room soft) must not exceed \
                 caps.usd_per_room_day (per-room hard)",
            );
        }
        // v3 Task 1 (R15): with neighbours the budget split guarantees it.
        if !split && f64::from(w.room_cap) * w.cost_pressure_usd_per_day > caps.usd_per_day {
            return invalid(
                "world.room_cap × world.cost_pressure_usd_per_day must not exceed \
                 caps.usd_per_day (every room at its soft cap must fit the shared day)",
            );
        }
        nonzero("world.population", u64::from(w.population))?;
        nonzero("world.rounds_per_day", u64::from(w.rounds_per_day))?;
        // v2.2 Task 5b (G18)
        if let Some(n) = w.speak_beats {
            if n == 0 || n > w.rounds_per_day {
                return invalid(
                    "world.speak_beats must be a whole number from 1 to world.rounds_per_day",
                );
            }
        }
        // v2 Task 5 (D54): D8's wall.
        if let Some(m) = w.population_max {
            if !(POPULATION_WALL.0..=POPULATION_WALL.1).contains(&m) {
                return invalid("world.population_max must be a whole number from 2 to 32");
            }
        }
        nonzero("world.report_every_days", u64::from(w.report_every_days))?;
        unit("persona.mutation_rate", p.mutation_rate)?;
        unit("persona.model_mutation_rate", p.model_mutation_rate)?; // v2 Task 2
        unit("persona.trust_decay", p.trust_decay)?;
        nonzero("persona.stagnation_days", u64::from(p.stagnation_days))?;
        nonzero(
            "persona.memory_retention_days",
            u64::from(p.memory_retention_days),
        )?;
        // Bond rule (2026-11-06).
        if p.bond_days > BOND_DAYS_MAX {
            return invalid("persona.bond_days must be a whole number from 0 to 365");
        }
        if !(p.bond_min.is_finite() && (-1.0..=1.0).contains(&p.bond_min)) {
            return invalid("persona.bond_min must be between -1 and 1");
        }
        if p.parent_cooldown_days > BOND_DAYS_MAX {
            return invalid("persona.parent_cooldown_days must be a whole number from 0 to 365");
        }
        Ok(())
    }
}

/// Hard caps, enforced outside the agent loop.
///
/// v1 Task 2 (D34): several rooms share one `room.db`. Shared by every
/// room: the rolling week (`weekly_usd_cap`) and the rolling 24 h hard cap
/// (`usd_per_day`). Per room: the rolling 24 h hard cap
/// (`usd_per_room_day`) and the daily soft cap
/// (`world.cost_pressure_usd_per_day`). All windows are real time. The v0
/// lifetime caps (`usd_per_session`, `max_tokens_per_session`) are gone:
/// `usd_per_room_day` replaces them.
///
/// Compatibility: `room.started.config` snapshots are read back on every
/// resume, so a field added here later must take `#[serde(default)]` (and
/// should skip serialising when unset), or older rooms stop resuming.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Caps {
    /// Rolling 7-day hard cap over every room; the top-level outer limit.
    pub weekly_usd_cap: f64,
    /// Rolling 24 h hard cap over every room.
    pub usd_per_day: f64,
    /// v1 Task 2 (D34): rolling 24 h hard cap of one room.
    #[serde(default = "default_usd_per_room_day")]
    pub usd_per_room_day: f64,
    pub max_tokens_per_call: u32,
    pub search_calls_per_hour: u32,
    // Brave budget (Mustafa 2026-11-07)
    /// Search calls (news and `web_search`, every room) in a rolling 30
    /// days, counted from the log like the hourly cap. `None` (absent):
    /// [`DEFAULT_SEARCH_CALLS_PER_MONTH`]; left out of the snapshot then,
    /// so older snapshots stay byte-identical. Read it with
    /// [`Caps::search_calls_per_month`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_calls_per_month: Option<u32>,
}

// Brave budget
/// The monthly search cap when `caps.search_calls_per_month` is absent:
/// 600 calls, about $4.50 at Brave's $0.0075 a call, under a $5 month.
pub const DEFAULT_SEARCH_CALLS_PER_MONTH: u32 = 600;

impl Caps {
    // Brave budget
    /// `caps.search_calls_per_month`, or its default.
    pub fn search_calls_per_month(&self) -> u32 {
        self.search_calls_per_month
            .unwrap_or(DEFAULT_SEARCH_CALLS_PER_MONTH)
    }
}

/// v1 Task 2 (D34): the per-room daily hard cap a snapshot from before it
/// existed reads with.
pub const DEFAULT_USD_PER_ROOM_DAY: f64 = 5.0;

fn default_usd_per_room_day() -> f64 {
    DEFAULT_USD_PER_ROOM_DAY
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    #[serde(rename = "openai_compatible")]
    OpenAiCompatible,
    Anthropic,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    pub kind: ProviderKind,
    pub base_url: String,
    /// Name of the env var holding the key, e.g. `ANTHROPIC_API_KEY`.
    pub api_key_env: String,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq, // v2 Task 1: Eq
    Serialize,
    Deserialize,
)]
#[serde(deny_unknown_fields)]
pub struct ModelRef {
    pub provider: String,
    pub model: String,
    // Token budget: per-model reasoning control.
    /// How much hidden reasoning a reasoning model may do. Reasoning spends
    /// output tokens, so `off` or `low` leave the call's `max_tokens` for
    /// the answer. Absent: nothing is sent (the provider's default), and
    /// never serialised (old `room.started` snapshots stay byte-identical).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<Reasoning>,
}

// Token budget
/// A model's reasoning level (`[models] <role> = { …, reasoning = "low" }`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reasoning {
    Off,
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbeddingsConfig {
    pub kind: ProviderKind,
    pub base_url: String,
    pub api_key_env: String,
    pub model: String,
    pub dimensions: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchKind {
    Brave,
    Serper,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchConfig {
    pub kind: SearchKind,
    pub base_url: String,
    pub api_key_env: String,
}

// News from outside (Mustafa 2026-11-06)
/// `[news] enabled = true|false, per_day = 1`: on a sim day that has news,
/// each room receives `per_day` real headlines (1 by default, at most
/// [`NEWS_PER_DAY_MAX`]), chosen by the system, never by the operator.
///
/// Brave budget (Mustafa 2026-11-07): a day has news when it is a multiple
/// of `every_days` (schedule) or when the room was circling the day before
/// (loop: at least half of the personas who spoke that day have a
/// repetition of at least `loop_threshold`), and not when the room had a
/// headline on any of the `min_gap_days` days before it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewsConfig {
    pub enabled: bool,
    #[serde(default = "default_news_per_day")]
    pub per_day: u32,
    // Brave budget
    #[serde(default = "default_news_every_days")]
    pub every_days: u32,
    #[serde(default = "default_news_loop_threshold")]
    pub loop_threshold: f64,
    #[serde(default = "default_news_min_gap_days")]
    pub min_gap_days: u32,
}

// Brave budget
/// When news may arrive (see [`NewsConfig`]); the defaults when `[news]`
/// is absent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NewsCadence {
    pub every_days: u32,
    pub loop_threshold: f64,
    pub min_gap_days: u32,
}

/// `[news] every_days` default: a scheduled headline on days 10, 20, ….
pub const DEFAULT_NEWS_EVERY_DAYS: u32 = 10;
/// `[news] loop_threshold` default: a persona circles on a day when at
/// least half of its sentences that day repeat, word for word after
/// normalisation, a sentence it already said earlier that day (the
/// supervisor's repetition measure).
pub const DEFAULT_NEWS_LOOP_THRESHOLD: f64 = 0.5;
/// `[news] min_gap_days` default.
pub const DEFAULT_NEWS_MIN_GAP_DAYS: u32 = 3;
/// The longest `every_days` and `min_gap_days`.
pub const NEWS_DAYS_MAX: u32 = 365;

fn default_news_every_days() -> u32 {
    DEFAULT_NEWS_EVERY_DAYS
}

fn default_news_loop_threshold() -> f64 {
    DEFAULT_NEWS_LOOP_THRESHOLD
}

fn default_news_min_gap_days() -> u32 {
    DEFAULT_NEWS_MIN_GAP_DAYS
}

/// The most headlines a room may receive a day.
pub const NEWS_PER_DAY_MAX: u32 = 3;

fn default_news_per_day() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathsConfig {
    pub db: String,
    pub exports: String,
    pub kill_file: String,
    // v0 Task 10
    /// The seed library dir (`seeds/personas`). A resumed engine reads it
    /// to find immigrants; left out of the snapshot when unset. Ruling
    /// D41: recorded as written; a relative path resolves against the
    /// config file's directory ([`OuterConfig::seeds_dir`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seeds: Option<String>,
    // v2.2 Task 2 (design v2.2 G7, G11, G14)
    /// The trait library dir (`seeds/traits`, as in room.toml.example).
    /// With it, every birth the engine knows how to make records a
    /// genotype; without it (and in every older snapshot, which stays
    /// byte-identical) no genotype is recorded. Resolved like `seeds`
    /// ([`OuterConfig::traits_dir`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traits: Option<String>,
}

impl OuterConfig {
    /// retarget Task 4: the effective config for `room.started.config`,
    /// in `room.toml`'s shape (knob sections at the top level). Built from
    /// the parsed structs, which hold env var *names* only, so no key value
    /// can reach the snapshot; never from env or the raw TOML.
    pub fn snapshot(&self) -> Value {
        let k = &self.knobs;
        // v2 Task 1: the pool sits in `models`, as in room.toml, and only
        // when configured, so a v1 snapshot stays byte-identical.
        let mut models = json!(self.models);
        if let (Some(pool), Some(m)) = (&self.pool, models.as_object_mut()) {
            m.insert("pool".to_owned(), json!(pool));
        }
        // v2 Task 2 (D49): `model_mutation_rate` only matters with a pool,
        // so a v1 snapshot stays byte-identical without one.
        let mut persona = json!(k.persona);
        if let (None, Some(p)) = (&self.pool, persona.as_object_mut()) {
            p.remove("model_mutation_rate");
        }
        let mut snap = json!({
            "caps": self.caps,
            "providers": self.providers,
            "models": models,
            "embeddings": self.embeddings,
            "search": self.search,
            "paths": self.paths,
            "world": k.world,
            "persona": persona,
            "social": k.social,
            "oversight": k.oversight,
        });
        // News from outside: only when set, so older snapshots stay
        // byte-identical.
        if let (Some(news), Some(m)) = (&self.news, snap.as_object_mut()) {
            m.insert("news".to_owned(), json!(news));
        }
        // v3 Task 1: only when a flag is on, so older snapshots stay
        // byte-identical (`[society]` with both flags false is off).
        if let (Some(society), Some(m)) = (&self.society, snap.as_object_mut()) {
            if society.wealth || society.neighbours {
                m.insert("society".to_owned(), json!(society));
            }
        }
        snap
    }

    // v3 Task 1
    /// Whether coins, prices and money acts are on (`[society] wealth`).
    pub fn wealth_on(&self) -> bool {
        self.society.is_some_and(|s| s.wealth)
    }

    // v3 Task 1
    /// Whether neighbours, envoys, moving, founding and the budget split
    /// are on (`[society] neighbours`; validation requires wealth).
    pub fn neighbours_on(&self) -> bool {
        self.society.is_some_and(|s| s.neighbours)
    }

    // Ruling D41
    /// `paths.seeds` resolved: an absolute path as written; a relative one
    /// against [`OuterConfig::config_dir`] when known, else as written
    /// (relative to the working directory). The snapshot records
    /// `paths.seeds` exactly as written, never this.
    pub fn seeds_dir(&self) -> Option<std::path::PathBuf> {
        let seeds = std::path::Path::new(self.paths.seeds.as_deref()?);
        Some(match &self.config_dir {
            Some(dir) if seeds.is_relative() => dir.join(seeds),
            _ => seeds.to_path_buf(),
        })
    }

    // v2.2 Task 2
    /// `paths.traits` resolved as [`OuterConfig::seeds_dir`] resolves
    /// `paths.seeds`; `None` when unset.
    pub fn traits_dir(&self) -> Option<std::path::PathBuf> {
        let traits = std::path::Path::new(self.paths.traits.as_deref()?);
        Some(match &self.config_dir {
            Some(dir) if traits.is_relative() => dir.join(traits),
            _ => traits.to_path_buf(),
        })
    }

    // v2 Task 4
    /// The role this config's supervisor calls run on ([`supervisor_role`]).
    pub fn supervisor_role(&self) -> &'static str {
        supervisor_role(|r| self.models.contains_key(r))
    }

    // Chronicler
    /// Whether the chronicler runs: `[oversight] chronicler` when set;
    /// absent, on exactly when the chronicler's model role
    /// ([`OuterConfig::chronicler_role`]) is served by a real provider, not
    /// a [`MOCK_SCHEME`] fixture. It costs one call per room per sim day.
    pub fn chronicler_on(&self) -> bool {
        match self.knobs.oversight.chronicler {
            Some(Switch::On) => true,
            Some(Switch::Off) => false,
            None => self
                .models
                .get(self.chronicler_role())
                .and_then(|m| self.providers.get(&m.provider))
                .is_some_and(|p| !p.base_url.starts_with(MOCK_SCHEME)),
        }
    }

    // News from outside
    /// Headlines a room receives per sim day (0 = news off): `[news]`
    /// when set (`enabled = false` → 0, else `per_day`); absent, 1 exactly
    /// when `search_keyed` (a real search backend holds a key; a mock
    /// fixture does not count), else 0.
    pub fn news_per_day(&self, search_keyed: bool) -> u32 {
        match &self.news {
            Some(n) if n.enabled => n.per_day,
            Some(_) => 0,
            None => u32::from(search_keyed),
        }
    }

    // Brave budget
    /// When news may arrive: `[news]`'s cadence, or the defaults when it
    /// is absent.
    pub fn news_cadence(&self) -> NewsCadence {
        match &self.news {
            Some(n) => NewsCadence {
                every_days: n.every_days,
                loop_threshold: n.loop_threshold,
                min_gap_days: n.min_gap_days,
            },
            None => NewsCadence {
                every_days: DEFAULT_NEWS_EVERY_DAYS,
                loop_threshold: DEFAULT_NEWS_LOOP_THRESHOLD,
                min_gap_days: DEFAULT_NEWS_MIN_GAP_DAYS,
            },
        }
    }

    // Chronicler role
    /// The model role the chronicler calls: [`CHRONICLER_ROLE`] when
    /// `[models] chronicler` is set, else [`MODERATOR_ROLE`].
    pub fn chronicler_role(&self) -> &'static str {
        if self.models.contains_key(CHRONICLER_ROLE) {
            CHRONICLER_ROLE
        } else {
            MODERATOR_ROLE
        }
    }

    pub fn from_toml_str(s: &str) -> Result<Self, ConfigError> {
        let cfg: Self = toml::from_str(s)?;
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        let c = &self.caps;
        positive("caps.weekly_usd_cap", c.weekly_usd_cap)?;
        positive("caps.usd_per_day", c.usd_per_day)?;
        if c.usd_per_day > c.weekly_usd_cap {
            return invalid("caps.usd_per_day must not exceed caps.weekly_usd_cap");
        }
        // v1 Task 2 (D34): the per-room day nests in the shared day.
        positive("caps.usd_per_room_day", c.usd_per_room_day)?;
        if c.usd_per_room_day > c.usd_per_day {
            return invalid("caps.usd_per_room_day must not exceed caps.usd_per_day");
        }
        nonzero("caps.max_tokens_per_call", u64::from(c.max_tokens_per_call))?;
        nonzero(
            "caps.search_calls_per_hour",
            u64::from(c.search_calls_per_hour),
        )?;
        // Brave budget
        if let Some(m) = c.search_calls_per_month {
            nonzero("caps.search_calls_per_month", u64::from(m))?;
        }

        for (name, p) in &self.providers {
            env_name(&format!("providers.{name}.api_key_env"), &p.api_key_env)?;
        }
        for (role, m) in &self.models {
            if !self.providers.contains_key(&m.provider) {
                return invalid(&format!(
                    "models.{role} uses provider {:?}, which is not configured",
                    m.provider
                ));
            }
        }
        for role in REQUIRED_ROLES {
            if !self.models.contains_key(role) {
                return invalid(&format!("models.{role} is required"));
            }
        }
        if let Some(pool) = &self.pool {
            pool.validate(&self.providers)?; // v2 Task 1 (D47)
        }
        // v1 Task 5: only when `[embeddings]` is present.
        if let Some(e) = &self.embeddings {
            env_name("embeddings.api_key_env", &e.api_key_env)?;
            nonzero("embeddings.dimensions", u64::from(e.dimensions))?;
        }
        env_name("search.api_key_env", &self.search.api_key_env)?;
        // News from outside
        if let Some(n) = &self.news {
            if !(1..=NEWS_PER_DAY_MAX).contains(&n.per_day) {
                return invalid(&format!(
                    "news.per_day must be between 1 and {NEWS_PER_DAY_MAX}"
                ));
            }
            // Brave budget
            if !(1..=NEWS_DAYS_MAX).contains(&n.every_days) {
                return invalid(&format!(
                    "news.every_days must be a whole number from 1 to {NEWS_DAYS_MAX}"
                ));
            }
            if n.min_gap_days > NEWS_DAYS_MAX {
                return invalid(&format!(
                    "news.min_gap_days must be a whole number from 0 to {NEWS_DAYS_MAX}"
                ));
            }
            let t = n.loop_threshold;
            if !(t.is_finite() && t > 0.0 && t <= 1.0) {
                return invalid("news.loop_threshold must be above 0 and at most 1");
            }
        }
        // v1 Task 8
        if let Some(contact) = &self.contact {
            if !is_single_address(&contact.to) {
                return invalid("contact.to must be one plain email address (local@domain)");
            }
        }
        if let Some(smtp) = &self.smtp {
            env_name("smtp.host_env", &smtp.host_env)?;
            env_name("smtp.port_env", &smtp.port_env)?;
            env_name("smtp.user_env", &smtp.user_env)?;
            env_name("smtp.pass_env", &smtp.pass_env)?;
            if let Some(from) = &smtp.from_env {
                env_name("smtp.from_env", from)?;
            }
        }
        // v3 Task 1
        if let Some(s) = &self.society {
            if s.neighbours && !s.wealth {
                return invalid("society.neighbours needs society.wealth: founding costs coins");
            }
            if s.income > SOCIETY_INCOME_MAX {
                return invalid("society.income must be 0 to 1000");
            }
        }
        self.knobs.validate(c, self.neighbours_on())?; // retarget Task 3 (v3 Task 1: split)
        Ok(())
    }
}

fn invalid<T>(msg: &str) -> Result<T, ConfigError> {
    Err(ConfigError::Invalid(msg.to_owned()))
}

fn positive(field: &str, v: f64) -> Result<(), ConfigError> {
    if v.is_finite() && v > 0.0 {
        Ok(())
    } else {
        invalid(&format!("{field} must be a positive number"))
    }
}

fn unit(field: &str, v: f64) -> Result<(), ConfigError> {
    if v.is_finite() && (0.0..=1.0).contains(&v) {
        Ok(())
    } else {
        invalid(&format!("{field} must be between 0 and 1"))
    }
}

fn nonzero(field: &str, v: u64) -> Result<(), ConfigError> {
    if v > 0 {
        Ok(())
    } else {
        invalid(&format!("{field} must be greater than zero"))
    }
}

/// Accepts `UPPER_SNAKE` env var names only. The value is never echoed, in
/// case someone pasted a key.
fn env_name(field: &str, v: &str) -> Result<(), ConfigError> {
    let mut chars = v.chars();
    let ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c == '_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    if ok {
        Ok(())
    } else {
        invalid(&format!(
            "{field} must name an env var (UPPER_SNAKE_CASE), not hold a secret"
        ))
    }
}
