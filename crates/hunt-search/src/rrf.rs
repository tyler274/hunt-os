#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Reciprocal Rank Fusion smoothing constant (`RRF-60`).
pub const RRF_K: f64 = 60.0;

/// Explains which retrieval channels matched a search result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchMode {
    Hybrid,
    Lexical,
    Semantic,
}

/// Ranked hybrid search result returned by [`crate::HybridIndex::search`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub score: f64,
    pub lexical_score: f64,
    pub vector_score: f64,
    pub match_mode: MatchMode,
    pub matched_terms: Vec<String>,
    pub snippet: String,
}

/// Intermediate fused ranking entry prior to document hydration & pagination.
#[derive(Debug, Clone, PartialEq)]
pub struct FusedCandidate {
    pub doc_idx: usize,
    pub score: f64,
    pub lexical_score: f64,
    pub vector_score: f64,
    pub match_mode: MatchMode,
    pub matched_terms: Vec<String>,
}

/// Exact Reciprocal Rank Fusion contribution for a 0-based rank: `1.0 / (60.0 + rank + 1.0)`.
pub fn rrf_score(rank_zero_based: usize) -> f64 {
    1.0 / (RRF_K + (rank_zero_based as f64) + 1.0)
}

/// Fuses pre-sorted lexical `(doc_idx, bm25_score, matched_terms)` and semantic
/// `(doc_idx, cosine_similarity)` ranked lists using deterministic `RRF-60`.
pub fn fuse_rankings<'a>(
    lexical_ranked: &[(usize, f64, Vec<String>)],
    semantic_ranked: &[(usize, f32)],
    doc_id_lookup: impl Fn(usize) -> &'a str,
) -> Vec<FusedCandidate> {
    struct Accum {
        score: f64,
        lexical_score: f64,
        vector_score: f64,
        has_lexical: bool,
        has_semantic: bool,
        matched_terms: Vec<String>,
    }

    let mut fused: BTreeMap<usize, Accum> = BTreeMap::new();

    for (rank, (doc_idx, lex_score, terms)) in lexical_ranked.iter().enumerate() {
        let entry = fused.entry(*doc_idx).or_insert_with(|| Accum {
            score: 0.0,
            lexical_score: 0.0,
            vector_score: 0.0,
            has_lexical: false,
            has_semantic: false,
            matched_terms: Vec::new(),
        });
        entry.score += rrf_score(rank);
        entry.lexical_score = *lex_score;
        entry.has_lexical = true;
        entry.matched_terms = terms.clone();
    }

    for (rank, (doc_idx, vec_score)) in semantic_ranked.iter().enumerate() {
        let entry = fused.entry(*doc_idx).or_insert_with(|| Accum {
            score: 0.0,
            lexical_score: 0.0,
            vector_score: 0.0,
            has_lexical: false,
            has_semantic: false,
            matched_terms: Vec::new(),
        });
        entry.score += rrf_score(rank);
        entry.vector_score = f64::from(*vec_score);
        entry.has_semantic = true;
    }

    let mut out: Vec<FusedCandidate> = fused
        .into_iter()
        .map(|(doc_idx, acc)| {
            let match_mode = match (acc.has_lexical, acc.has_semantic) {
                (true, true) => MatchMode::Hybrid,
                (true, false) => MatchMode::Lexical,
                (false, _) => MatchMode::Semantic,
            };
            FusedCandidate {
                doc_idx,
                score: acc.score,
                lexical_score: acc.lexical_score,
                vector_score: acc.vector_score,
                match_mode,
                matched_terms: acc.matched_terms,
            }
        })
        .collect();

    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| b.lexical_score.total_cmp(&a.lexical_score))
            .then_with(|| b.vector_score.total_cmp(&a.vector_score))
            .then_with(|| doc_id_lookup(a.doc_idx).cmp(doc_id_lookup(b.doc_idx)))
    });

    out
}
