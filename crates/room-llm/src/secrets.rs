use std::collections::BTreeMap;
use std::fmt;

use room_core::config::OuterConfig;

/// An API key. Never `Debug`-printed, serialised or recorded.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    pub fn new(key: impl Into<String>) -> Self {
        Self(key.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey([redacted])")
    }
}

/// Keys read once at boot from the env vars `room.toml` names (spec §13).
#[derive(Debug, Default)]
pub struct Secrets {
    by_env: BTreeMap<String, ApiKey>,
}

impl Secrets {
    pub fn from_env(cfg: &OuterConfig) -> Self {
        Self::from_lookup(cfg, |name| std::env::var(name).ok())
    }

    /// Reads only the env var names in `cfg`; missing ones are absent.
    pub fn from_lookup(cfg: &OuterConfig, lookup: impl Fn(&str) -> Option<String>) -> Self {
        let names = cfg
            .providers
            .values()
            .map(|p| p.api_key_env.as_str())
            // v1 Task 5: `[embeddings]` is optional.
            .chain(cfg.embeddings.iter().map(|e| e.api_key_env.as_str()))
            .chain([cfg.search.api_key_env.as_str()]);
        let by_env = names
            .filter_map(|name| {
                lookup(name)
                    .filter(|v| !v.is_empty())
                    .map(|v| (name.to_owned(), ApiKey(v)))
            })
            .collect();
        Self { by_env }
    }

    pub fn get(&self, env_name: &str) -> Option<&ApiKey> {
        self.by_env.get(env_name)
    }
}
