#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use crate::index::SearchDocument;

/// Standard Okapi BM25 term-frequency saturation parameter.
pub const BM25_K1: f64 = 1.2;
/// Standard Okapi BM25 document-length normalization parameter.
pub const BM25_B: f64 = 0.75;
/// Field weight for `SearchDocument::title`.
pub const TITLE_WEIGHT: f64 = 3.0;
/// Field weight for `SearchDocument::subtitle` and `SearchDocument::tags`.
pub const META_WEIGHT: f64 = 2.0;
/// Field weight for `SearchDocument::body`.
pub const BODY_WEIGHT: f64 = 1.0;

/// BM25 inverse document frequency, floored at 0.05.
///
/// Uses `libm::log` rather than `f64::ln` so native and `wasm32` builds produce bit-identical
/// scores: `f64::ln` lowers to the platform libm (glibc on Linux), which can differ from the
/// wasm32 implementation in the last ulp and break native/browser parity.
fn bm25_idf(num_docs: f64, df: f64) -> f64 {
    libm::log((num_docs - df + 0.5) / (df + 0.5) + 1.0).max(0.05)
}

const PREFIX_MATCH_MULTIPLIER: f64 = 0.75;
const TYPO_MATCH_MULTIPLIER: f64 = 0.55;
const MIN_PREFIX_LEN: usize = 3;
const MIN_TYPO_LEN: usize = 5;

/// Unicode case-folding alphanumeric tokenizer.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                current.push(lower);
            }
        } else if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Returns `true` iff `a` and `b` are within Damerau-Levenshtein edit distance `<= 1`
/// (single substitution, insertion, deletion, or adjacent character transposition).
pub fn within_one_edit(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    let alen = ac.len();
    let blen = bc.len();
    if alen.abs_diff(blen) > 1 {
        return false;
    }

    if alen == blen {
        let mut diffs = Vec::with_capacity(2);
        for i in 0..alen {
            if ac[i] != bc[i] {
                diffs.push(i);
                if diffs.len() > 2 {
                    return false;
                }
            }
        }
        return match diffs.as_slice() {
            [_] => true,
            [i, j] => *j == *i + 1 && ac[*i] == bc[*j] && ac[*j] == bc[*i],
            _ => false,
        };
    }

    let (shorter, longer) = if alen < blen { (&ac, &bc) } else { (&bc, &ac) };
    let mut i = 0;
    let mut j = 0;
    let mut skipped = false;
    while i < shorter.len() && j < longer.len() {
        if shorter[i] == longer[j] {
            i += 1;
            j += 1;
        } else if skipped {
            return false;
        } else {
            skipped = true;
            j += 1;
        }
    }
    true
}

#[derive(Debug, Clone)]
struct IndexedDocTerms {
    term_weights: BTreeMap<String, f64>,
    weighted_len: f64,
}

/// Weighted Okapi BM25 lexical index supporting exact, prefix, and bounded 1-edit typo matching.
#[derive(Debug, Clone, Default)]
pub struct Bm25Index {
    docs: Vec<IndexedDocTerms>,
    doc_freq: BTreeMap<String, usize>,
    avg_doc_len: f64,
}

impl Bm25Index {
    /// Builds a weighted Okapi BM25 index over `documents`.
    pub fn build(documents: &[SearchDocument]) -> Self {
        let mut docs = Vec::with_capacity(documents.len());
        let mut doc_freq: BTreeMap<String, usize> = BTreeMap::new();
        let mut total_len = 0.0_f64;

        for doc in documents {
            let mut term_weights: BTreeMap<String, f64> = BTreeMap::new();
            let mut weighted_len = 0.0_f64;

            add_field_tokens(
                &mut term_weights,
                &mut weighted_len,
                &doc.title,
                TITLE_WEIGHT,
            );
            add_field_tokens(
                &mut term_weights,
                &mut weighted_len,
                &doc.subtitle,
                META_WEIGHT,
            );
            for tag in &doc.tags {
                add_field_tokens(&mut term_weights, &mut weighted_len, tag, META_WEIGHT);
            }
            add_field_tokens(&mut term_weights, &mut weighted_len, &doc.body, BODY_WEIGHT);

            for term in term_weights.keys() {
                *doc_freq.entry(term.clone()).or_insert(0) += 1;
            }
            total_len += weighted_len;
            docs.push(IndexedDocTerms {
                term_weights,
                weighted_len,
            });
        }

        let avg_doc_len = if docs.is_empty() {
            1.0
        } else {
            (total_len / docs.len() as f64).max(1.0)
        };

        Self {
            docs,
            doc_freq,
            avg_doc_len,
        }
    }

    /// Scores document `doc_idx` against `query_tokens`, returning `(bm25_score, matched_terms)`
    /// when at least one query token matches (exact, prefix, or bounded 1-edit typo).
    pub fn score_document(
        &self,
        doc_idx: usize,
        query_tokens: &[String],
    ) -> Option<(f64, Vec<String>)> {
        let doc = self.docs.get(doc_idx)?;
        if query_tokens.is_empty() || doc.term_weights.is_empty() {
            return None;
        }

        let num_docs = self.docs.len() as f64;
        let norm = 1.0 - BM25_B + BM25_B * (doc.weighted_len / self.avg_doc_len);
        let mut total_score = 0.0_f64;
        let mut matched: BTreeSet<String> = BTreeSet::new();

        let mut seen_query = BTreeSet::new();
        for qtok in query_tokens {
            if !seen_query.insert(qtok.as_str()) {
                continue;
            }

            // 1. Exact token match (highest priority)
            if let Some(&tf) = doc.term_weights.get(qtok) {
                let df = *self.doc_freq.get(qtok).unwrap_or(&1) as f64;
                let idf = bm25_idf(num_docs, df);
                let bm25 = idf * ((tf * (BM25_K1 + 1.0)) / (tf + BM25_K1 * norm));
                total_score += bm25;
                matched.insert(qtok.clone());
                continue;
            }

            let qlen = qtok.chars().count();

            // 2. Prefix match ("nvid" -> "nvidia") for tokens >= 3 chars
            if qlen >= MIN_PREFIX_LEN {
                let mut best_prefix: Option<(f64, &str)> = None;
                for (term, &tf) in &doc.term_weights {
                    if term.starts_with(qtok.as_str()) {
                        let df = *self.doc_freq.get(term).unwrap_or(&1) as f64;
                        let idf = bm25_idf(num_docs, df);
                        let bm25 = idf
                            * ((tf * (BM25_K1 + 1.0)) / (tf + BM25_K1 * norm))
                            * PREFIX_MATCH_MULTIPLIER;
                        if best_prefix.is_none_or(|(s, _)| bm25 > s) {
                            best_prefix = Some((bm25, term.as_str()));
                        }
                    }
                }
                if let Some((score, matched_term)) = best_prefix {
                    total_score += score;
                    matched.insert(matched_term.to_owned());
                    continue;
                }
            }

            // 3. Bounded 1-edit typo match ("kubernets" -> "kubernetes") for tokens >= 5 chars
            if qlen >= MIN_TYPO_LEN {
                let mut best_typo: Option<(f64, &str)> = None;
                for (term, &tf) in &doc.term_weights {
                    let tlen = term.chars().count();
                    if tlen >= MIN_TYPO_LEN
                        && tlen.abs_diff(qlen) <= 1
                        && within_one_edit(qtok, term)
                    {
                        let df = *self.doc_freq.get(term).unwrap_or(&1) as f64;
                        let idf = bm25_idf(num_docs, df);
                        let bm25 = idf
                            * ((tf * (BM25_K1 + 1.0)) / (tf + BM25_K1 * norm))
                            * TYPO_MATCH_MULTIPLIER;
                        if best_typo.is_none_or(|(s, _)| bm25 > s) {
                            best_typo = Some((bm25, term.as_str()));
                        }
                    }
                }
                if let Some((score, matched_term)) = best_typo {
                    total_score += score;
                    matched.insert(matched_term.to_owned());
                }
            }
        }

        if total_score > 0.0 {
            Some((total_score, matched.into_iter().collect()))
        } else {
            None
        }
    }
}

fn add_field_tokens(
    term_weights: &mut BTreeMap<String, f64>,
    weighted_len: &mut f64,
    text: &str,
    weight: f64,
) {
    for tok in tokenize(text) {
        *term_weights.entry(tok).or_insert(0.0) += weight;
        *weighted_len += weight;
    }
}

/// Extracts a concise UTF-8-safe snippet centered near the first matched term.
pub fn extract_snippet(doc: &SearchDocument, matched_terms: &[String], max_chars: usize) -> String {
    let source = if !doc.body.trim().is_empty() {
        doc.body.trim()
    } else if !doc.subtitle.trim().is_empty() {
        doc.subtitle.trim()
    } else {
        doc.title.trim()
    };

    let limit = max_chars.max(32);
    let collapsed: String = source.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = collapsed.chars().collect();
    if chars.len() <= limit {
        return collapsed;
    }

    let lower_chars: Vec<char> = collapsed.to_lowercase().chars().collect();
    let mut match_pos: Option<usize> = None;
    for term in matched_terms {
        let needle: Vec<char> = term.to_lowercase().chars().collect();
        if needle.is_empty() || needle.len() > lower_chars.len() {
            continue;
        }
        if let Some(pos) = lower_chars
            .windows(needle.len())
            .position(|w| w == needle.as_slice())
        {
            match_pos = Some(pos);
            break;
        }
    }

    let start = match_pos
        .map(|pos| pos.saturating_sub(limit / 3))
        .unwrap_or(0)
        .min(chars.len().saturating_sub(limit));
    let end = (start + limit).min(chars.len());
    let slice: String = chars[start..end].iter().collect();

    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(slice.trim());
    if end < chars.len() {
        out.push('…');
    }
    out
}
