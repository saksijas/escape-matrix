use serde::Deserialize;

use room_core::json::{Finite, NonFinite};

use crate::types::Usage;

/// USD per 1M tokens (spec §16 table 1).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Price {
    pub provider: String,
    pub model: String,
    pub input_per_mtok: f64,
    pub cached_per_mtok: f64,
    pub output_per_mtok: f64,
    /// `false` until the model ID is checked against the provider (Decision 8).
    pub verified: bool,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum PriceError {
    #[error("price table does not parse: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("price for {provider}/{model} is negative or not finite")]
    Invalid { provider: String, model: String },
    #[error("duplicate price for {provider}/{model}")]
    Duplicate { provider: String, model: String },
    #[error("cost is not finite")]
    NonFinite(#[from] NonFinite),
}

#[derive(Debug, Clone, Default)]
pub struct PriceTable {
    entries: Vec<Price>,
}

#[derive(Deserialize)]
struct PriceFile {
    #[serde(rename = "_comment", default)]
    _comment: Option<String>,
    models: Vec<Price>,
}

impl PriceTable {
    pub fn from_json(json: &str) -> Result<Self, PriceError> {
        let file: PriceFile = serde_json::from_str(json)?;
        let mut seen = std::collections::BTreeSet::new();
        for p in &file.models {
            let ok = [p.input_per_mtok, p.cached_per_mtok, p.output_per_mtok]
                .iter()
                .all(|x| x.is_finite() && *x >= 0.0);
            if !ok {
                return Err(PriceError::Invalid {
                    provider: p.provider.clone(),
                    model: p.model.clone(),
                });
            }
            if !seen.insert((p.provider.clone(), p.model.clone())) {
                return Err(PriceError::Duplicate {
                    provider: p.provider.clone(),
                    model: p.model.clone(),
                });
            }
        }
        Ok(Self {
            entries: file.models,
        })
    }

    pub fn entries(&self) -> &[Price] {
        &self.entries
    }

    pub fn get(&self, provider: &str, model: &str) -> Option<&Price> {
        self.entries
            .iter()
            .find(|p| p.provider == provider && p.model == model)
    }
}

impl Price {
    /// Uncached input, cached input and output priced separately.
    pub fn usd(&self, usage: &Usage) -> Result<Finite, PriceError> {
        let uncached = usage.input_tokens.saturating_sub(usage.cached_tokens) as f64;
        let usd = (uncached * self.input_per_mtok
            + usage.cached_tokens as f64 * self.cached_per_mtok
            + usage.output_tokens as f64 * self.output_per_mtok)
            / 1_000_000.0;
        Ok(Finite::new(usd)?)
    }
}
