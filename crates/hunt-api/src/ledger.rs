//! Ledger, health and search wire types: `/api/health`, `/api/demo/info`,
//! `/api/stats`, `/api/applications*`, `/api/policy-check` and `/api/search`.

use serde::{Deserialize, Serialize};

pub use hunt_ledger::{PipelineStats, TrackerApplicationRow, TrackerLedgerFile};

/// Ledger schema state reported by `GET /api/health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SchemaHealth {
    /// Every compiled migration is applied.
    Current {
        applied: usize,
        pending: Vec<String>,
    },
    /// The binary knows migrations the ledger has not applied yet.
    PendingMigrations {
        applied: usize,
        pending: Vec<String>,
    },
    /// The ledger was migrated by a newer `hunt` binary; the server refuses it.
    NewerThanBinary { unknown: Vec<String> },
    /// The ledger could not be opened.
    Unavailable,
}

/// `GET /api/health` body. The server answers 503 with `ok: false` when the
/// ledger is unusable, and the body still decodes as this type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ok: bool,
    pub mode: String,
    pub schema: SchemaHealth,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `GET /api/demo/info` body. Only demo servers set the fixture fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DemoInfo {
    pub demo: bool,
    pub demo_mode: bool,
    #[serde(
        default,
        rename = "vaultPassphrase",
        skip_serializing_if = "Option::is_none"
    )]
    pub vault_passphrase: Option<String>,
    #[serde(
        default,
        rename = "recruiterLockCompany",
        skip_serializing_if = "Option::is_none"
    )]
    pub recruiter_lock_company: Option<String>,
    #[serde(
        default,
        rename = "capCompany",
        skip_serializing_if = "Option::is_none"
    )]
    pub cap_company: Option<String>,
    #[serde(
        default,
        rename = "interviewOpportunityId",
        skip_serializing_if = "Option::is_none"
    )]
    pub interview_opportunity_id: Option<String>,
}

/// `PATCH /api/applications/{id}` (and `POST .../status`) body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplicationStatusUpdate {
    /// Tracker status string, for example `submitted` or `interviewing`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// `YYYY-MM-DD` submission date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_date: Option<String>,
}

/// `PATCH /api/applications/{id}` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplicationStatusResponse {
    pub updated: bool,
    pub application: TrackerApplicationRow,
}

/// `GET /api/policy-check?company=..&opportunity=..` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyCheckResponse {
    pub allowed: bool,
    pub company: String,
    pub opportunity: String,
    pub violation: Option<String>,
}

/// One ranked hit in `GET /api/search`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHitView {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    /// Dashboard tab that owns the record.
    pub tab: String,
    pub score: f64,
    pub lexical_score: f64,
    pub vector_score: f64,
    pub match_mode: String,
    pub matched_terms: Vec<String>,
    pub snippet: String,
    pub badge: String,
}

/// `GET /api/search` response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResponse {
    pub query: String,
    pub kind: String,
    pub total: usize,
    pub engine: String,
    pub took_ms: f64,
    pub hits: Vec<SearchHitView>,
}

/// Error body every `/api/*` route returns with a non-success status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiErrorBody {
    pub error: String,
}

/// AES-256-GCM encrypted snapshot published as `data/encrypted-vault.json`.
///
/// The browser decrypts it with `window.crypto.subtle` (`PBKDF2-SHA256`,
/// 16-byte salt, 12-byte IV). The type carries no plaintext.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedVaultEnvelope {
    pub version: u8,
    pub kdf: String,
    pub iterations: u32,
    pub cipher: String,
    pub salt_b64: String,
    pub iv_b64: String,
    pub ciphertext_b64: String,
}
