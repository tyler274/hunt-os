#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;

use hunt_domain::{ApplicationStatus, CompanySlug, OpportunityId};

/// Public-safe application ledger record persisted by a `HuntStore`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerRecord {
    pub id: OpportunityId,
    pub company: CompanySlug,
    pub role: String,
    pub status: ApplicationStatus,
    pub url: String,
    pub notes: String,
}

/// Categories of personally identifiable or secret material forbidden in public exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PiiKind {
    EmailAddress,
    PhoneNumber,
    SecretTokenPrefix,
}

/// Typed violation returned by the zero-PII public export validator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PiiViolation {
    pub field: &'static str,
    pub kind: PiiKind,
}

impl fmt::Display for PiiViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "forbidden {:?} detected in field '{}'",
            self.kind, self.field
        )
    }
}

impl std::error::Error for PiiViolation {}

/// Storage boundary errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    NotFound(OpportunityId),
    PiiDetected(PiiViolation),
    Backend(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(id) => write!(f, "opportunity not found: {id}"),
            Self::PiiDetected(v) => write!(f, "public store write rejected: {v}"),
            Self::Backend(msg) => write!(f, "store backend error: {msg}"),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::PiiDetected(v) => Some(v),
            Self::NotFound(_) | Self::Backend(_) => None,
        }
    }
}

fn contains_email_like(text: &str) -> bool {
    for token in text.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| {
            matches!(c, '(' | ')' | ',' | '.' | ';' | '"' | '\'' | '<' | '>')
        });
        if let Some((local, domain)) = cleaned.split_once('@') {
            if !local.is_empty()
                && !domain.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && local
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-'))
            {
                return true;
            }
        }
    }
    false
}

fn contains_phone_like(text: &str) -> bool {
    let bytes = text.as_bytes();
    for start in 0..bytes.len() {
        if !(bytes[start].is_ascii_digit() || bytes[start] == b'(' || bytes[start] == b'+') {
            continue;
        }
        let mut digits = 0u8;
        let mut separators = 0u8;
        for &b in &bytes[start..bytes.len().min(start + 18)] {
            if b.is_ascii_digit() {
                digits += 1;
            } else if matches!(b, b'-' | b' ' | b'.' | b'(' | b')') {
                separators += 1;
            } else if b == b'+' && digits == 0 {
                continue;
            } else {
                break;
            }
            if digits == 10 && separators >= 2 {
                return true;
            }
        }
    }
    false
}

fn contains_secret_prefix(text: &str) -> bool {
    const PREFIXES: &[&str] = &["ghp_", "github_pat_", "sk-", "AIza"];
    PREFIXES.iter().any(|prefix| text.contains(prefix))
}

/// Validates a single public text field against zero-PII and zero-secret rules.
pub fn validate_public_text(field: &'static str, text: &str) -> Result<(), PiiViolation> {
    if contains_secret_prefix(text) {
        return Err(PiiViolation {
            field,
            kind: PiiKind::SecretTokenPrefix,
        });
    }
    if contains_email_like(text) {
        return Err(PiiViolation {
            field,
            kind: PiiKind::EmailAddress,
        });
    }
    if contains_phone_like(text) {
        return Err(PiiViolation {
            field,
            kind: PiiKind::PhoneNumber,
        });
    }
    Ok(())
}

/// Validates all public string fields of a `LedgerRecord`.
pub fn validate_public_record(record: &LedgerRecord) -> Result<(), PiiViolation> {
    validate_public_text("role", &record.role)?;
    validate_public_text("url", &record.url)?;
    validate_public_text("notes", &record.notes)?;
    Ok(())
}

/// Typed persistence boundary implemented by local SQLite and public JSON snapshot stores.
pub trait OpportunityStore {
    fn upsert(&mut self, record: LedgerRecord) -> Result<(), StoreError>;
    fn get(&self, id: &OpportunityId) -> Result<LedgerRecord, StoreError>;
    fn list_by_company(&self, company: &CompanySlug) -> Result<Vec<LedgerRecord>, StoreError>;
    fn count_all(&self) -> Result<usize, StoreError>;
}

/// Reference in-memory store enforcing the zero-PII boundary on every write.
#[derive(Debug, Default)]
pub struct InMemoryStore {
    records: BTreeMap<OpportunityId, LedgerRecord>,
}

impl InMemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl OpportunityStore for InMemoryStore {
    fn upsert(&mut self, record: LedgerRecord) -> Result<(), StoreError> {
        validate_public_record(&record).map_err(StoreError::PiiDetected)?;
        self.records.insert(record.id.clone(), record);
        Ok(())
    }

    fn get(&self, id: &OpportunityId) -> Result<LedgerRecord, StoreError> {
        self.records
            .get(id)
            .cloned()
            .ok_or_else(|| StoreError::NotFound(id.clone()))
    }

    fn list_by_company(&self, company: &CompanySlug) -> Result<Vec<LedgerRecord>, StoreError> {
        Ok(self
            .records
            .values()
            .filter(|rec| &rec.company == company)
            .cloned()
            .collect())
    }

    fn count_all(&self) -> Result<usize, StoreError> {
        Ok(self.records.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_record(notes: &str) -> LedgerRecord {
        LedgerRecord {
            id: OpportunityId::parse("nvidia-jr2029015").expect("valid id"),
            company: CompanySlug::parse("nvidia").expect("valid company"),
            role: "Senior Compiler Engineer".to_owned(),
            status: ApplicationStatus::Submitted,
            url: "https://nvidia.wd5.myworkdayjobs.com/en-US/NVIDIAExternalCareerSite".to_owned(),
            notes: notes.to_owned(),
        }
    }

    #[test]
    fn in_memory_store_accepts_clean_records() {
        let mut store = InMemoryStore::new();
        let rec = sample_record("Verified Application Received on Candidate Home");
        let id = rec.id.clone();
        let company = rec.company.clone();

        store.upsert(rec.clone()).expect("clean record allowed");
        assert_eq!(store.count_all().expect("count"), 1);
        assert_eq!(store.get(&id).expect("fetched"), rec);
        assert_eq!(store.list_by_company(&company).expect("listed").len(), 1);
    }

    #[test]
    fn zero_pii_validator_rejects_email_phone_and_tokens() {
        let mut store = InMemoryStore::new();

        let email_note = format!("Reach {}@example.test for details", "candidate");
        let err = store
            .upsert(sample_record(&email_note))
            .expect_err("email must be rejected");
        assert_eq!(
            err,
            StoreError::PiiDetected(PiiViolation {
                field: "notes",
                kind: PiiKind::EmailAddress,
            })
        );

        let phone_note = format!("Call ({}) {}-{} anytime", "555", "010", "0199");
        let err = store
            .upsert(sample_record(&phone_note))
            .expect_err("phone must be rejected");
        assert_eq!(
            err,
            StoreError::PiiDetected(PiiViolation {
                field: "notes",
                kind: PiiKind::PhoneNumber,
            })
        );

        let token_note = format!("token={}1234567890abcdef", "ghp_");
        let err = store
            .upsert(sample_record(&token_note))
            .expect_err("token prefix must be rejected");
        assert_eq!(
            err,
            StoreError::PiiDetected(PiiViolation {
                field: "notes",
                kind: PiiKind::SecretTokenPrefix,
            })
        );
    }
}
