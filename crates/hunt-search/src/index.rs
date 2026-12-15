#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::bm25::{extract_snippet, tokenize, Bm25Index};
use crate::rrf::{fuse_rankings, MatchMode, SearchHit};
use crate::vector::{DenseVector, Embedder, HashedNgramEmbedder, SearchError};

/// Default cosine similarity threshold for semantic-only vector hits.
pub const DEFAULT_MIN_VECTOR_SIM: f32 = 0.14;

/// Domain-agnostic indexed record consumable by HuntOS, Recovery Search, or any Rust/WASM app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchDocument {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub body: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub facets: BTreeMap<String, Vec<String>>,
}

/// Structured hybrid search query with faceted filtering (AND across keys, OR within values)
/// and 1-based pagination.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchQuery {
    pub query: String,
    pub facets: BTreeMap<String, Vec<String>>,
    pub page: usize,
    pub limit: usize,
    pub min_vector_similarity: f32,
}

impl SearchQuery {
    /// Creates a search query with default page 1, limit 20, and [`DEFAULT_MIN_VECTOR_SIM`].
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            facets: BTreeMap::new(),
            page: 1,
            limit: 20,
            min_vector_similarity: DEFAULT_MIN_VECTOR_SIM,
        }
    }

    /// Adds a facet constraint value (multiple values on the same key match via OR;
    /// distinct facet keys combine via AND).
    pub fn with_facet(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.facets
            .entry(key.into())
            .or_default()
            .push(value.into());
        self
    }

    /// Sets the 1-based page number (clamped to `>= 1`).
    pub fn with_page(mut self, page: usize) -> Self {
        self.page = page.max(1);
        self
    }

    /// Sets the page size limit (clamped to `1..=100`).
    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = limit.clamp(1, 100);
        self
    }

    /// Sets the minimum cosine similarity required for semantic vector matches.
    pub fn with_min_vector_similarity(mut self, min_sim: f32) -> Self {
        self.min_vector_similarity = min_sim;
        self
    }
}

/// Paginated hybrid search response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchPage {
    pub query: String,
    pub total: usize,
    pub page: usize,
    pub limit: usize,
    pub hits: Vec<SearchHit>,
}

/// In-memory hybrid full-text (BM25) + dense vector (cosine similarity) search index fused via
/// Reciprocal Rank Fusion (`RRF-60`).
#[derive(Debug, Clone)]
pub struct HybridIndex<E: Embedder = HashedNgramEmbedder> {
    documents: Vec<SearchDocument>,
    bm25: Bm25Index,
    vectors: Vec<Option<DenseVector>>,
    embedder: E,
}

impl HybridIndex<HashedNgramEmbedder> {
    /// Builds a hybrid index using the built-in zero-dependency 256-dim [`HashedNgramEmbedder`].
    pub fn from_documents(documents: Vec<SearchDocument>) -> Result<Self, SearchError> {
        Self::build(documents, HashedNgramEmbedder::default())
    }
}

impl<E: Embedder> HybridIndex<E> {
    /// Builds a hybrid index over `documents` using a custom [`Embedder`] (e.g., BGE-small or
    /// Gemini embeddings).
    pub fn build(documents: Vec<SearchDocument>, embedder: E) -> Result<Self, SearchError> {
        let bm25 = Bm25Index::build(&documents);
        let mut vectors = Vec::with_capacity(documents.len());
        for doc in &documents {
            let vec_opt = embedder.embed_document(doc)?;
            if let Some(ref v) = vec_opt {
                if v.dim() != embedder.dim() {
                    return Err(SearchError::DimensionMismatch {
                        expected: embedder.dim(),
                        actual: v.dim(),
                    });
                }
            }
            vectors.push(vec_opt);
        }
        Ok(Self {
            documents,
            bm25,
            vectors,
            embedder,
        })
    }

    /// Number of indexed documents.
    pub fn len(&self) -> usize {
        self.documents.len()
    }

    /// Returns `true` when zero documents are indexed.
    pub fn is_empty(&self) -> bool {
        self.documents.is_empty()
    }

    /// Configured embedder identifier.
    pub fn embedder_name(&self) -> &str {
        self.embedder.name()
    }

    /// Configured embedding dimensionality.
    pub fn embedding_dim(&self) -> usize {
        self.embedder.dim()
    }

    /// Executes a hybrid full-text + dense vector search with faceted filtering and pagination.
    pub fn search(&self, req: &SearchQuery) -> Result<SearchPage, SearchError> {
        let page = req.page.max(1);
        let limit = req.limit.clamp(1, 100);
        let trimmed_query = req.query.trim();

        let candidate_indices: Vec<usize> = self
            .documents
            .iter()
            .enumerate()
            .filter(|(_, doc)| matches_facets(doc, &req.facets))
            .map(|(idx, _)| idx)
            .collect();

        if trimmed_query.is_empty() {
            let mut ordered = candidate_indices;
            ordered.sort_by(|&a, &b| {
                self.documents[a]
                    .title
                    .to_ascii_lowercase()
                    .cmp(&self.documents[b].title.to_ascii_lowercase())
                    .then_with(|| self.documents[a].id.cmp(&self.documents[b].id))
            });
            let total = ordered.len();
            let offset = page.saturating_sub(1).saturating_mul(limit);
            let hits = ordered
                .into_iter()
                .skip(offset)
                .take(limit)
                .map(|idx| {
                    let doc = &self.documents[idx];
                    SearchHit {
                        id: doc.id.clone(),
                        kind: doc.kind.clone(),
                        title: doc.title.clone(),
                        subtitle: doc.subtitle.clone(),
                        score: 0.0,
                        lexical_score: 0.0,
                        vector_score: 0.0,
                        match_mode: MatchMode::Lexical,
                        matched_terms: Vec::new(),
                        snippet: extract_snippet(doc, &[], 150),
                    }
                })
                .collect();
            return Ok(SearchPage {
                query: String::new(),
                total,
                page,
                limit,
                hits,
            });
        }

        let query_tokens = tokenize(trimmed_query);

        // 1. Lexical BM25 channel
        let mut lexical_ranked: Vec<(usize, f64, Vec<String>)> = Vec::new();
        for &idx in &candidate_indices {
            if let Some((score, matched)) = self.bm25.score_document(idx, &query_tokens) {
                lexical_ranked.push((idx, score, matched));
            }
        }
        lexical_ranked.sort_by(|a, b| {
            b.1.total_cmp(&a.1)
                .then_with(|| self.documents[a.0].id.cmp(&self.documents[b.0].id))
        });

        // 2. Dense vector cosine channel
        let query_vec = self.embedder.embed_query(trimmed_query)?;
        let mut semantic_ranked: Vec<(usize, f32)> = Vec::new();
        if let Some(ref qv) = query_vec {
            if qv.dim() != self.embedder.dim() {
                return Err(SearchError::DimensionMismatch {
                    expected: self.embedder.dim(),
                    actual: qv.dim(),
                });
            }
            for &idx in &candidate_indices {
                if let Some(ref dv) = self.vectors[idx] {
                    let sim = qv.cosine_similarity(dv)?;
                    if sim >= req.min_vector_similarity {
                        semantic_ranked.push((idx, sim));
                    }
                }
            }
            semantic_ranked.sort_by(|a, b| {
                b.1.total_cmp(&a.1)
                    .then_with(|| self.documents[a.0].id.cmp(&self.documents[b.0].id))
            });
        }

        // 3. Deterministic RRF-60 fusion
        let fused = fuse_rankings(&lexical_ranked, &semantic_ranked, |idx| {
            self.documents[idx].id.as_str()
        });

        let total = fused.len();
        let offset = page.saturating_sub(1).saturating_mul(limit);
        let hits = fused
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|cand| {
                let doc = &self.documents[cand.doc_idx];
                let snippet = extract_snippet(doc, &cand.matched_terms, 150);
                SearchHit {
                    id: doc.id.clone(),
                    kind: doc.kind.clone(),
                    title: doc.title.clone(),
                    subtitle: doc.subtitle.clone(),
                    score: cand.score,
                    lexical_score: cand.lexical_score,
                    vector_score: cand.vector_score,
                    match_mode: cand.match_mode,
                    matched_terms: cand.matched_terms,
                    snippet,
                }
            })
            .collect();

        Ok(SearchPage {
            query: trimmed_query.to_owned(),
            total,
            page,
            limit,
            hits,
        })
    }
}

/// Evaluates faceted filters: AND across distinct facet keys, OR within a key's allowed values.
fn matches_facets(doc: &SearchDocument, filters: &BTreeMap<String, Vec<String>>) -> bool {
    for (key, allowed_values) in filters {
        if allowed_values.is_empty() {
            continue;
        }
        let doc_values = if key.eq_ignore_ascii_case("kind") {
            vec![doc.kind.as_str()]
        } else {
            match doc.facets.get(key) {
                Some(vals) => vals.iter().map(String::as_str).collect(),
                None => return false,
            }
        };
        let matched = allowed_values.iter().any(|wanted| {
            let wanted_clean = wanted.trim();
            doc_values
                .iter()
                .any(|actual| actual.trim().eq_ignore_ascii_case(wanted_clean))
        });
        if !matched {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_docs() -> Vec<SearchDocument> {
        vec![
            SearchDocument {
                id: "opp-nvidia-cuda".to_owned(),
                kind: "opportunity".to_owned(),
                title: "NVIDIA — Senior GPU Compiler Engineer".to_owned(),
                subtitle: "Santa Clara, CA · Workday · submitted".to_owned(),
                body: "Build deterministic CUDA and LLVM lowering passes for warp schedulers."
                    .to_owned(),
                tags: vec!["gpu".to_owned(), "cuda".to_owned(), "compiler".to_owned()],
                facets: BTreeMap::from([
                    ("ats".to_owned(), vec!["workday".to_owned()]),
                    ("status".to_owned(), vec!["submitted".to_owned()]),
                ]),
            },
            SearchDocument {
                id: "opp-k8s-cloud".to_owned(),
                kind: "opportunity".to_owned(),
                title: "Nimbus Cloud — Kubernetes Control Plane Engineer".to_owned(),
                subtitle: "Seattle, WA · Greenhouse · queued".to_owned(),
                body: "Operate multi-tenant Kubernetes clusters with OpenTelemetry tracing."
                    .to_owned(),
                tags: vec![
                    "kubernetes".to_owned(),
                    "cloud".to_owned(),
                    "rust".to_owned(),
                ],
                facets: BTreeMap::from([
                    ("ats".to_owned(), vec!["greenhouse".to_owned()]),
                    ("status".to_owned(), vec!["queued".to_owned()]),
                ]),
            },
            SearchDocument {
                id: "b2b-lexforge".to_owned(),
                kind: "b2b_lead".to_owned(),
                title: "LexForge AI — Legal AI Verification".to_owned(),
                subtitle: "New York, NY · discovery".to_owned(),
                body: "Deterministic Rust citation checking and zero-hallucination retrieval."
                    .to_owned(),
                tags: vec!["legal_ai".to_owned(), "rust".to_owned()],
                facets: BTreeMap::from([
                    ("vertical".to_owned(), vec!["legal_ai".to_owned()]),
                    ("stage".to_owned(), vec!["discovery".to_owned()]),
                ]),
            },
            SearchDocument {
                id: "ans-hipaa".to_owned(),
                kind: "answer".to_owned(),
                title: "HIPAA and Zero-PHI Clinical Systems".to_owned(),
                subtitle: "compliance · verified".to_owned(),
                body: "Formal TLA+ state machine proofs and fail-closed zero-PHI export gates."
                    .to_owned(),
                tags: vec!["hipaa".to_owned(), "compliance".to_owned()],
                facets: BTreeMap::from([("status".to_owned(), vec!["verified".to_owned()])]),
            },
        ]
    }

    #[test]
    fn bm25_title_weight_prefix_and_typo_tolerance_rank_accurately() {
        let index = HybridIndex::from_documents(sample_docs()).expect("build index");

        // Exact + title weight
        let exact = index
            .search(&SearchQuery::new("CUDA compiler"))
            .expect("search");
        assert!(!exact.hits.is_empty());
        assert_eq!(exact.hits[0].id, "opp-nvidia-cuda");
        assert_eq!(exact.hits[0].match_mode, MatchMode::Hybrid);

        // Prefix match ("nvid" -> "nvidia")
        let prefix = index.search(&SearchQuery::new("nvid")).expect("prefix");
        assert!(!prefix.hits.is_empty());
        assert_eq!(prefix.hits[0].id, "opp-nvidia-cuda");
        assert!(prefix.hits[0].matched_terms.iter().any(|t| t == "nvidia"));

        // Bounded 1-edit typo tolerance ("kubernets" -> "kubernetes")
        let typo = index
            .search(&SearchQuery::new("kubernets"))
            .expect("typo search");
        assert!(!typo.hits.is_empty());
        assert_eq!(typo.hits[0].id, "opp-k8s-cloud");
        assert!(typo.hits[0].matched_terms.iter().any(|t| t == "kubernetes"));
    }

    #[test]
    fn dense_vector_validation_and_custom_semantic_embedder_rrf_boost() {
        // Validation rejects empty, NaN, Inf, zero-norm, and mismatched dimensions
        assert_eq!(
            DenseVector::from_unnormalized(vec![]),
            Err(SearchError::EmptyVector)
        );
        assert_eq!(
            DenseVector::from_unnormalized(vec![1.0, f32::NAN]),
            Err(SearchError::NonFiniteComponent { index: 1 })
        );
        assert_eq!(
            DenseVector::from_unnormalized(vec![f32::INFINITY]),
            Err(SearchError::NonFiniteComponent { index: 0 })
        );
        assert_eq!(
            DenseVector::from_unnormalized(vec![0.0, 0.0]),
            Err(SearchError::ZeroNorm)
        );
        let v2 = DenseVector::from_unnormalized(vec![3.0, 4.0]).expect("v2");
        let v3 = DenseVector::from_unnormalized(vec![1.0, 0.0, 0.0]).expect("v3");
        assert_eq!(
            v2.cosine_similarity(&v3),
            Err(SearchError::DimensionMismatch {
                expected: 2,
                actual: 3
            })
        );

        // Custom semantic embedder demonstrating pluggable BGE-style vectors & RRF dual-match boost
        #[derive(Debug)]
        struct MockSemanticEmbedder;
        impl Embedder for MockSemanticEmbedder {
            fn dim(&self) -> usize {
                3
            }
            fn name(&self) -> &str {
                "mock-3d"
            }
            fn embed_query(&self, query: &str) -> Result<Option<DenseVector>, SearchError> {
                if query.contains("attorney") || query.contains("legal") {
                    Ok(Some(DenseVector::from_unnormalized(vec![1.0, 0.0, 0.0])?))
                } else {
                    Ok(Some(DenseVector::from_unnormalized(vec![0.0, 1.0, 0.0])?))
                }
            }
            fn embed_document(
                &self,
                doc: &SearchDocument,
            ) -> Result<Option<DenseVector>, SearchError> {
                if doc.id == "b2b-lexforge" {
                    Ok(Some(DenseVector::from_unnormalized(vec![1.0, 0.0, 0.0])?))
                } else if doc.id == "ans-hipaa" {
                    Ok(Some(DenseVector::from_unnormalized(vec![0.7, 0.7, 0.0])?))
                } else {
                    Ok(Some(DenseVector::from_unnormalized(vec![0.0, 0.0, 1.0])?))
                }
            }
        }

        let index = HybridIndex::build(sample_docs(), MockSemanticEmbedder).expect("custom index");

        // Pure semantic hit ("attorney" is absent lexically, yet semantic vector matches LexForge!)
        let sem = index
            .search(&SearchQuery::new("attorney"))
            .expect("semantic");
        assert!(!sem.hits.is_empty());
        assert_eq!(sem.hits[0].id, "b2b-lexforge");
        assert_eq!(sem.hits[0].match_mode, MatchMode::Semantic);
        assert!(sem.hits[0].vector_score > 0.99);

        // Dual lexical + semantic match ("legal") gets RRF boost over semantic-only doc
        let hyb = index.search(&SearchQuery::new("legal")).expect("hybrid");
        assert_eq!(hyb.hits[0].id, "b2b-lexforge");
        assert_eq!(hyb.hits[0].match_mode, MatchMode::Hybrid);
        assert!(hyb.hits[0].score > hyb.hits[1].score);
    }

    #[test]
    fn faceted_filtering_empty_query_and_pagination_behave_deterministically() {
        let index = HybridIndex::from_documents(sample_docs()).expect("build index");

        // Empty query returns all facet-filtered docs sorted deterministically
        let all = index.search(&SearchQuery::new("   ")).expect("empty query");
        assert_eq!(all.total, 4);
        assert_eq!(all.hits.len(), 4);

        // AND across keys, OR within values
        let filtered = index
            .search(
                &SearchQuery::new("")
                    .with_facet("kind", "opportunity")
                    .with_facet("ats", "workday")
                    .with_facet("ats", "greenhouse"),
            )
            .expect("faceted");
        assert_eq!(filtered.total, 2);

        let narrow = index
            .search(
                &SearchQuery::new("rust")
                    .with_facet("kind", "b2b_lead")
                    .with_facet("stage", "discovery"),
            )
            .expect("narrow");
        assert_eq!(narrow.total, 1);
        assert_eq!(narrow.hits[0].id, "b2b-lexforge");

        // Pagination
        let page2 = index
            .search(&SearchQuery::new("").with_limit(2).with_page(2))
            .expect("page 2");
        assert_eq!(page2.total, 4);
        assert_eq!(page2.page, 2);
        assert_eq!(page2.hits.len(), 2);
    }
}
