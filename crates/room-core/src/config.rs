//! Outer-sandbox config (`room.toml`, spec §13, §15.1).
//!
//! Parsed and validated once at boot by non-agent code. It holds env var
//! *names* for secrets, never secret values.

use std::collections::BTreeMap;

use serde::Deserialize;

/// Model roles the v0 round loop needs.
pub const REQUIRED_ROLES: [&str; 2] = ["moderator", "persona"];

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("room.toml does not parse: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("room.toml is invalid: {0}")]
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OuterConfig {
    pub caps: Caps,
    pub providers: BTreeMap<String, ProviderConfig>,
    /// Role → model.
    pub models: BTreeMap<String, ModelRef>,
    pub embeddings: EmbeddingsConfig,
    pub search: SearchConfig,
    pub paths: PathsConfig,
}

/// Hard caps, enforced outside the agent loop.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Caps {
    /// Rolling 7-day hard cap; the top-level outer limit.
    pub weekly_usd_cap: f64,
    pub usd_per_day: f64,
    pub usd_per_session: f64,
    pub max_tokens_per_call: u32,
    pub max_tokens_per_session: u64,
    pub search_calls_per_hour: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    #[serde(rename = "openai_compatible")]
    OpenAiCompatible,
    Anthropic,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    pub kind: ProviderKind,
    pub base_url: String,
    /// Name of the env var holding the key, e.g. `ANTHROPIC_API_KEY`.
    pub api_key_env: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelRef {
    pub provider: String,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbeddingsConfig {
    pub kind: ProviderKind,
    pub base_url: String,
    pub api_key_env: String,
    pub model: String,
    pub dimensions: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchKind {
    Brave,
    Serper,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchConfig {
    pub kind: SearchKind,
    pub base_url: String,
    pub api_key_env: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathsConfig {
    pub db: String,
    pub exports: String,
    pub kill_file: String,
}

impl OuterConfig {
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
        positive("caps.usd_per_session", c.usd_per_session)?;
        if c.usd_per_session > c.usd_per_day {
            return invalid("caps.usd_per_session must not exceed caps.usd_per_day");
        }
        nonzero("caps.max_tokens_per_call", u64::from(c.max_tokens_per_call))?;
        nonzero("caps.max_tokens_per_session", c.max_tokens_per_session)?;
        nonzero(
            "caps.search_calls_per_hour",
            u64::from(c.search_calls_per_hour),
        )?;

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
        env_name("embeddings.api_key_env", &self.embeddings.api_key_env)?;
        nonzero(
            "embeddings.dimensions",
            u64::from(self.embeddings.dimensions),
        )?;
        env_name("search.api_key_env", &self.search.api_key_env)?;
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
