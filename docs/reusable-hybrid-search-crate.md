# Reusable Hybrid Full-Text + Vector Search Crate (`crates/hunt-search`)

`crates/hunt-search` is a zero-I/O, `wasm32-unknown-unknown`-compatible Rust library providing domain-agnostic hybrid lexical (weighted Okapi BM25) and dense vector (L2-normalized cosine similarity) search fused via Reciprocal Rank Fusion (`RRF-60`).

## Architecture

```mermaid
flowchart LR
    Doc["SearchDocument<br/>(title, subtitle, body, tags, facets)"] --> BM25["Bm25Index<br/>(Okapi BM25 k1=1.2 b=0.75<br/>+ prefix + 1-edit typo)"]
    Doc --> Emb["Embedder trait<br/>(HashedNgramEmbedder 256d<br/>or BGE-small / Gemini)"]
    Emb --> Vec["DenseVector<br/>(validated unit L2 cosine)"]
    Query["SearchQuery<br/>(query + AND/OR facets + page/limit)"] --> Facets["Facet Filter"]
    Facets --> BM25
    Facets --> Vec
    BM25 --> RRF["RRF-60 Fusion<br/>1 / (60 + rank + 1)"]
    Vec --> RRF
    RRF --> Page["SearchPage<br/>(SearchHit + MatchMode + snippet)"]
```

### Core Modules

- **`vector.rs`**:
  - `DenseVector`: validates non-empty, finite, non-zero-norm slices and stores unit L2-normalized vectors for exact dot-product `cosine_similarity`.
  - `Embedder` trait (`Send + Sync + Debug`): pluggable interface (`dim`, `name`, `embed_query`, `embed_document`).
  - `HashedNgramEmbedder`: built-in zero-dependency 256-dimensional signed feature projector over Unicode word unigrams, character 3-grams, and word bigrams — deterministic across native and `wasm32` targets.
- **`bm25.rs`**:
  - Unicode case-folding tokenizer with weighted fields (`title: 3.0`, `subtitle/tags: 2.0`, `body: 1.0`).
  - Okapi BM25 (`k1 = 1.2`, `b = 0.75`) with prefix matching (`len >= 3`) and bounded Damerau-Levenshtein 1-edit typo tolerance (`len >= 5`).
  - UTF-8-safe contextual snippet extraction centered near the first matched term.
- **`rrf.rs`**:
  - Deterministic Reciprocal Rank Fusion (`1.0 / (60.0 + rank + 1.0)`) combining lexical and semantic ranks into `SearchHit` entries labeled `MatchMode::Hybrid`, `MatchMode::Lexical`, or `MatchMode::Semantic`.
- **`index.rs`**:
  - `HybridIndex<E: Embedder>`: builds and searches domain-agnostic `SearchDocument` collections with faceted filtering (`AND` across distinct facet keys, `OR` within a facet key's values) and 1-based pagination (`page`, `limit`, `total`).

### Portability & Safety Guarantees

- `#![forbid(unsafe_code)]` and workspace Clippy lints (`-D warnings`).
- Only `serde` and `thiserror` as dependencies — no `tokio`, `sqlx`, filesystem, or network I/O.
- CI enforces `cargo clippy -p hunt-domain -p hunt-search -p hunt-ui --target wasm32-unknown-unknown -- -D warnings` on every change.

## Integrating `hunt-search`

### 1. HuntOS Unified Search (`GET /api/search`)

`crates/hunt-cli/src/server.rs` projects all six SeaORM collections (`opportunities`, `candidate_answers`, `b2b_leads`, `recruiter_threads`, `practice_problems`, and `assessments`) into `SearchDocument` records with `kind`, `status`, `ats`, `track`, `category`, `vertical`, `stage`, and `difficulty` facets, then serves ranked hits at:

```http
GET /api/search?q=<query>&kind=<all|opportunity|answer|b2b_lead|thread|practice|assessment>&limit=<1..=50>
```

Each hit carries `tab`, `badge`, `match_mode`, `score`, `lexical_score`, `vector_score`, `matched_terms`, and `snippet` for instant keyboard-first navigation in the HuntOS `⌘K` palette.

### 2. Static Dashboard Rust WASM Engine (`crates/hunt-wasm`)

The static dashboard runs the same ranking in the browser. `crates/hunt-ledger` is a zero-I/O crate that owns the tracker ledger format (`applications.json`), pipeline stats aggregation, and the shared `opportunity_search_document` projection that both `GET /api/search` and the browser use. `crates/hunt-wasm` is a thin `wasm-bindgen` adapter over it, exporting `LedgerEngine` (`statsJson`, `dashboardStatsJson`, `searchJson`) and `engineInfo()` with a capability list that new pure features extend.

- **Build:** `nix develop --command scripts/build-wasm.sh` compiles for `wasm32-unknown-unknown` with the pinned toolchain, runs `wasm-bindgen --target web` and `wasm-opt -Oz`, and writes the committed bundle to `apps/ui/static/assets/wasm/`. CI rebuilds it and fails on any diff.
- **Parity:** `crates/hunt-ledger/tests/fixtures/demo-expected.json` is the native golden for the synthetic demo ledger. `cargo test -p hunt-ledger --test parity` checks native output against it, and `hunt check-wasm-parity` checks the same fixture through the JSON exports the browser bundle compiles. BM25 IDF uses `libm::log` so native and `wasm32` scores are bit-identical.
- **CSP:** the dashboard allows `'wasm-unsafe-eval'` in `script-src`. It permits compiling same-origin WebAssembly only; JavaScript `eval` and `new Function` stay blocked.
- **Fallback:** when the module fails to load, the footer badge and the search palette say "JS fallback" and give the load error. The fallback runs the reduced JavaScript stats and a plain substring match; it never reports BM25 or vector scores.
- **Boundaries:** browser WASM gets only the data already published to the page. SQLite, secrets, Gmail, browser automation, and network ATS calls stay in the native `hunt` process.

### 3. Consuming from External Directories (e.g. `dabney.moe` Recovery Search)

External Rust services or WebAssembly search islands can consume `hunt-search` directly without pulling in any HuntOS persistence or CLI crates:

1. Map each domain listing (e.g., recovery meeting, treatment provider, or resource entry) into a `SearchDocument` with `facets` for modality, city/state, accessibility, and availability.
2. Choose either the zero-dependency `HashedNgramEmbedder` for instant offline/WASM deployment or implement `Embedder` over precomputed L2-normalized 384-dim `bge-small` embeddings.
3. Execute faceted queries with `SearchQuery::new(q).with_facet("state", "AZ").with_facet("format", "online").with_page(1).with_limit(20)` and render `SearchHit::match_mode`, `matched_terms`, and `snippet`.
