//! Canonical JSON and the number types that keep it deterministic
//! (plan Decision 3).
//!
//! Canonical form: compact (no whitespace), struct fields in declaration
//! order, map keys sorted (`BTreeMap`, and `serde_json::Map` without the
//! `preserve_order` feature), floats in serde_json's shortest round-trip
//! form. Non-finite floats cannot be built: every float in a recorded type
//! is a [`Finite`] or an [`Embedding`].

use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, thiserror::Error)]
#[error("cannot write canonical JSON: {0}")]
pub struct CanonicalError(#[from] serde_json::Error);

pub fn to_canonical_vec<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, CanonicalError> {
    Ok(serde_json::to_vec(value)?)
}

pub fn to_canonical_string<T: Serialize + ?Sized>(value: &T) -> Result<String, CanonicalError> {
    Ok(serde_json::to_string(value)?)
}

#[derive(Debug, thiserror::Error)]
#[error("number is not finite")]
pub struct NonFinite;

/// An `f64` that is never NaN or infinite.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Finite(f64);

impl Finite {
    pub fn new(x: f64) -> Result<Self, NonFinite> {
        if x.is_finite() {
            Ok(Self(x))
        } else {
            Err(NonFinite)
        }
    }

    pub fn get(self) -> f64 {
        self.0
    }
}

impl Serialize for Finite {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_f64(self.0)
    }
}

impl<'de> Deserialize<'de> for Finite {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::new(f64::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EmbeddingError {
    #[error("embedding is empty")]
    Empty,
    #[error("embedding has a non-finite value at index {0}")]
    NonFinite(usize),
    #[error("embedding value at index {0} is not an exact f32")]
    NotF32(usize),
    #[error("embedding blob length {0} is not a multiple of 4")]
    BlobLength(usize),
}

/// An embedding vector and the model that produced it.
///
/// Written to JSON as f64 values (exact for every f32), and read back only
/// if each value is an exact f32, so a JSON round trip is bit-exact. Stored
/// in SQLite as little-endian f32 bytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawEmbedding", deny_unknown_fields)]
pub struct Embedding {
    model: String,
    #[serde(serialize_with = "f32s_as_f64s")]
    vector: Vec<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEmbedding {
    model: String,
    vector: Vec<f64>,
}

fn f32s_as_f64s<S: Serializer>(v: &[f32], s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(v.iter().map(|&x| f64::from(x)))
}

impl TryFrom<RawEmbedding> for Embedding {
    type Error = EmbeddingError;

    fn try_from(raw: RawEmbedding) -> Result<Self, Self::Error> {
        let mut vector = Vec::with_capacity(raw.vector.len());
        for (i, x) in raw.vector.into_iter().enumerate() {
            let y = x as f32; // checked exact below
            if f64::from(y) != x {
                return Err(EmbeddingError::NotF32(i));
            }
            vector.push(y);
        }
        Self::new(raw.model, vector)
    }
}

impl Embedding {
    pub fn new(model: impl Into<String>, vector: Vec<f32>) -> Result<Self, EmbeddingError> {
        if vector.is_empty() {
            return Err(EmbeddingError::Empty);
        }
        if let Some(i) = vector.iter().position(|x| !x.is_finite()) {
            return Err(EmbeddingError::NonFinite(i));
        }
        Ok(Self {
            model: model.into(),
            vector,
        })
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn vector(&self) -> &[f32] {
        &self.vector
    }

    pub fn to_le_bytes(&self) -> Vec<u8> {
        self.vector.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    pub fn from_le_bytes(model: impl Into<String>, blob: &[u8]) -> Result<Self, EmbeddingError> {
        if blob.len() % 4 != 0 {
            return Err(EmbeddingError::BlobLength(blob.len()));
        }
        let vector = blob
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        Self::new(model, vector)
    }
}

// v1 Task 5 (design v1 §5.3, D28)
/// A bare embedding vector for an event payload (`memory.embedded`,
/// `commons.embedded`, whose model is a field beside it): the same JSON
/// rules as [`Embedding`]: written as f64 values (exact for every f32),
/// read back only if each value is an exact f32, never empty, never
/// non-finite, so a JSON round trip is bit-exact.
#[derive(Debug, Clone, PartialEq)]
pub struct Vector(Vec<f32>);

impl Vector {
    pub fn new(v: Vec<f32>) -> Result<Self, EmbeddingError> {
        if v.is_empty() {
            return Err(EmbeddingError::Empty);
        }
        if let Some(i) = v.iter().position(|x| !x.is_finite()) {
            return Err(EmbeddingError::NonFinite(i));
        }
        Ok(Self(v))
    }

    pub fn as_slice(&self) -> &[f32] {
        &self.0
    }

    /// Little-endian f32 bytes (the SQLite BLOB form).
    pub fn to_le_bytes(&self) -> Vec<u8> {
        self.0.iter().flat_map(|x| x.to_le_bytes()).collect()
    }
}

impl From<&Embedding> for Vector {
    fn from(e: &Embedding) -> Self {
        Self(e.vector.clone())
    }
}

impl Serialize for Vector {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        f32s_as_f64s(&self.0, s)
    }
}

impl<'de> Deserialize<'de> for Vector {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = Vec::<f64>::deserialize(d)?;
        let mut v = Vec::with_capacity(raw.len());
        for (i, x) in raw.into_iter().enumerate() {
            let y = x as f32; // checked exact below
            if f64::from(y) != x {
                return Err(serde::de::Error::custom(EmbeddingError::NotF32(i)));
            }
            v.push(y);
        }
        Self::new(v).map_err(serde::de::Error::custom)
    }
}
