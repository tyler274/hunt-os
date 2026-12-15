#![forbid(unsafe_code)]

use std::fmt::Debug;

use thiserror::Error;

use crate::bm25::tokenize;
use crate::index::SearchDocument;

/// Default dimension for [`HashedNgramEmbedder`].
pub const DEFAULT_EMBEDDING_DIM: usize = 256;

/// Typed errors produced by vector validation, embedding, and hybrid search.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SearchError {
    #[error("dense vector must contain at least one component")]
    EmptyVector,
    #[error("dense vector contains non-finite component at index {index}")]
    NonFiniteComponent { index: usize },
    #[error("dense vector has zero L2 norm and cannot be normalized")]
    ZeroNorm,
    #[error("dense vector dimension mismatch: expected {expected}, got {actual}")]
    DimensionMismatch { expected: usize, actual: usize },
    #[error("embedder error: {0}")]
    EmbedderFailed(String),
}

/// Validated, finite, unit L2-normalized dense embedding vector.
#[derive(Debug, Clone, PartialEq)]
pub struct DenseVector {
    values: Vec<f32>,
}

impl DenseVector {
    /// Validates and L2-normalizes a raw floating-point vector.
    ///
    /// Fails closed on empty slices, `NaN`/`Infinity` components, or zero-norm vectors.
    pub fn from_unnormalized(mut values: Vec<f32>) -> Result<Self, SearchError> {
        if values.is_empty() {
            return Err(SearchError::EmptyVector);
        }
        let mut sq_sum = 0.0_f64;
        for (index, &v) in values.iter().enumerate() {
            if !v.is_finite() {
                return Err(SearchError::NonFiniteComponent { index });
            }
            let vf = f64::from(v);
            sq_sum += vf * vf;
        }
        let norm = sq_sum.sqrt();
        if !norm.is_finite() || norm <= 1e-12 {
            return Err(SearchError::ZeroNorm);
        }
        let inv = (1.0 / norm) as f32;
        for v in &mut values {
            *v *= inv;
        }
        Ok(Self { values })
    }

    /// Validates an already-normalized vector (re-normalizing to preserve unit length invariant).
    pub fn from_normalized(values: Vec<f32>) -> Result<Self, SearchError> {
        Self::from_unnormalized(values)
    }

    /// Embedding dimensionality.
    pub fn dim(&self) -> usize {
        self.values.len()
    }

    /// Read-only view of unit-length components.
    pub fn as_slice(&self) -> &[f32] {
        &self.values
    }

    /// Computes cosine similarity (exact dot product on unit-normalized vectors), failing closed
    /// on mismatched dimensions.
    pub fn cosine_similarity(&self, other: &Self) -> Result<f32, SearchError> {
        if self.values.len() != other.values.len() {
            return Err(SearchError::DimensionMismatch {
                expected: self.values.len(),
                actual: other.values.len(),
            });
        }
        let dot: f64 = self
            .values
            .iter()
            .zip(other.values.iter())
            .map(|(&a, &b)| f64::from(a) * f64::from(b))
            .sum();
        Ok((dot as f32).clamp(-1.0, 1.0))
    }
}

/// Pluggable dense embedding interface.
///
/// Ships with [`HashedNgramEmbedder`] for zero-dependency offline and `wasm32` execution, while
/// allowing drop-in external embedders (e.g., 384-dim BGE-small or Gemini Embeddings).
pub trait Embedder: Send + Sync + Debug {
    /// Fixed output dimensionality for all produced vectors.
    fn dim(&self) -> usize;

    /// Human-readable embedder identifier for diagnostics and telemetry.
    fn name(&self) -> &str;

    /// Embeds a user query string into a unit L2-normalized vector, returning `Ok(None)` when
    /// the query has no indexable content.
    fn embed_query(&self, query: &str) -> Result<Option<DenseVector>, SearchError>;

    /// Embeds a [`SearchDocument`] into a unit L2-normalized vector, returning `Ok(None)` when
    /// the document has no indexable content.
    fn embed_document(&self, doc: &SearchDocument) -> Result<Option<DenseVector>, SearchError>;
}

/// Deterministic zero-dependency dense projector combining signed character 3-grams, word
/// unigrams, and word bigrams into an L2-normalized dense vector (`DEFAULT_EMBEDDING_DIM = 256`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HashedNgramEmbedder {
    dim: usize,
}

impl Default for HashedNgramEmbedder {
    fn default() -> Self {
        Self {
            dim: DEFAULT_EMBEDDING_DIM,
        }
    }
}

impl HashedNgramEmbedder {
    /// Creates an embedder with the default 256-dimensional projection.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an embedder with a custom dimensionality (minimum 32).
    pub fn with_dim(dim: usize) -> Self {
        Self { dim: dim.max(32) }
    }

    fn accumulate_text(&self, acc: &mut [f32], text: &str, field_weight: f32) {
        let tokens = tokenize(text);
        if tokens.is_empty() {
            return;
        }

        for tok in &tokens {
            // Whole word feature (strongest signal for exact concepts)
            project_feature(acc, b"w:", tok.as_bytes(), field_weight * 2.0);

            // Character 3-grams over boundary-padded word (`^word$`) for morphological & semantic overlap
            let padded = format!("^{tok}$");
            let chars: Vec<char> = padded.chars().collect();
            if chars.len() >= 3 {
                let mut gram = String::with_capacity(12);
                for win in chars.windows(3) {
                    gram.clear();
                    for &ch in win {
                        gram.push(ch);
                    }
                    project_feature(acc, b"g:", gram.as_bytes(), field_weight);
                }
            }
        }

        // Adjacent word bigrams for multi-word domain phrases ("gpu compiler", "zero phi", "legal ai")
        for pair in tokens.windows(2) {
            let mut bigram = String::with_capacity(pair[0].len() + pair[1].len() + 1);
            bigram.push_str(&pair[0]);
            bigram.push('\0');
            bigram.push_str(&pair[1]);
            project_feature(acc, b"b:", bigram.as_bytes(), field_weight * 1.5);
        }
    }
}

impl Embedder for HashedNgramEmbedder {
    fn dim(&self) -> usize {
        self.dim
    }

    fn name(&self) -> &str {
        "HashedNgramEmbedder"
    }

    fn embed_query(&self, query: &str) -> Result<Option<DenseVector>, SearchError> {
        let mut acc = vec![0.0_f32; self.dim];
        self.accumulate_text(&mut acc, query, 1.0);
        if acc.iter().all(|&v| v == 0.0) {
            return Ok(None);
        }
        DenseVector::from_unnormalized(acc).map(Some)
    }

    fn embed_document(&self, doc: &SearchDocument) -> Result<Option<DenseVector>, SearchError> {
        let mut acc = vec![0.0_f32; self.dim];
        self.accumulate_text(&mut acc, &doc.title, 2.5);
        self.accumulate_text(&mut acc, &doc.subtitle, 1.75);
        for tag in &doc.tags {
            self.accumulate_text(&mut acc, tag, 1.75);
        }
        self.accumulate_text(&mut acc, &doc.body, 1.0);
        if acc.iter().all(|&v| v == 0.0) {
            return Ok(None);
        }
        DenseVector::from_unnormalized(acc).map(Some)
    }
}

fn fnv1a_64(prefix: &[u8], bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in prefix.iter().chain(bytes.iter()) {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    // SplitMix64 finalizer for crisp avalanche across buckets and sign bit
    hash ^= hash >> 30;
    hash = hash.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    hash ^= hash >> 27;
    hash = hash.wrapping_mul(0x94d0_49bb_1331_11eb);
    hash ^ (hash >> 31)
}

fn project_feature(acc: &mut [f32], prefix: &[u8], feature: &[u8], weight: f32) {
    let h = fnv1a_64(prefix, feature);
    let bucket = usize::try_from(h % u64::try_from(acc.len()).unwrap_or(1)).unwrap_or(0);
    let sign = if (h >> 63) == 0 { 1.0_f32 } else { -1.0_f32 };
    acc[bucket] += sign * weight;
}
