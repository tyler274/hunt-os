#![forbid(unsafe_code)]

//! Reusable, zero-I/O, `wasm32-unknown-unknown`-compatible hybrid full-text (Okapi BM25) +
//! dense vector (L2-normalized cosine similarity) search crate fused with Reciprocal Rank Fusion
//! (`RRF-60`).
//!
//! Designed so both HuntOS (`/api/search`) and external directories (such as `dabney.moe`
//! Recovery Search) can index domain-agnostic [`SearchDocument`] collections on native servers
//! or directly inside WebAssembly browser bundles.

pub mod bm25;
pub mod index;
pub mod rrf;
pub mod vector;

pub use bm25::{
    extract_snippet, tokenize, within_one_edit, Bm25Index, BM25_B, BM25_K1, BODY_WEIGHT,
    META_WEIGHT, TITLE_WEIGHT,
};
pub use index::{HybridIndex, SearchDocument, SearchPage, SearchQuery, DEFAULT_MIN_VECTOR_SIM};
pub use rrf::{fuse_rankings, rrf_score, FusedCandidate, MatchMode, SearchHit, RRF_K};
pub use vector::{DenseVector, Embedder, HashedNgramEmbedder, SearchError, DEFAULT_EMBEDDING_DIM};
