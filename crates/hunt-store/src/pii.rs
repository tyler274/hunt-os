#![forbid(unsafe_code)]

use std::fmt;

use hunt_domain::Opportunity;
use thiserror::Error;

use crate::LedgerRecord;

/// Categories of personally identifiable or secret material forbidden in public exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PiiKind {
    EmailAddress,
    PhoneNumber,
    StreetAddress,
    SsnLike,
    SecretTokenPrefix,
}

/// Typed violation returned by the zero-PII public export validator.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("forbidden {kind:?} detected in field '{field}'")]
pub struct PiiViolation {
    pub field: &'static str,
    pub kind: PiiKind,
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

fn is_sep(b: u8) -> bool {
    matches!(b, b'-' | b' ' | b'.')
}

/// Matches US phone numbers in `3-3-4` grouping (`(ddd) ddd-dddd`, `ddd-ddd-dddd`,
/// `+1-ddd-ddd-dddd`, `ddd.ddd.dddd`) without false-positives on UUIDs (`8-4-4-4-12`).
fn contains_phone_like(text: &str) -> bool {
    let bytes = text.as_bytes();
    let len = bytes.len();
    for start in 0..len {
        let prev_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        if !prev_ok {
            continue;
        }
        let mut i = start;
        // Optional +1 / 1 country prefix
        if i + 2 < len && bytes[i] == b'+' && bytes[i + 1] == b'1' && is_sep(bytes[i + 2]) {
            i += 3;
        } else if i + 1 < len && bytes[i] == b'1' && is_sep(bytes[i + 1]) {
            i += 2;
        }
        // Area code: either `(ddd)` or `ddd`
        let paren = i < len && bytes[i] == b'(';
        if paren {
            i += 1;
        }
        if i + 3 > len || !bytes[i..i + 3].iter().all(u8::is_ascii_digit) {
            continue;
        }
        i += 3;
        if paren {
            if i >= len || bytes[i] != b')' {
                continue;
            }
            i += 1;
            if i < len && is_sep(bytes[i]) {
                i += 1;
            }
        } else {
            if i >= len || !is_sep(bytes[i]) {
                continue;
            }
            i += 1;
        }
        // Exchange: 3 digits + separator
        if i + 4 > len || !bytes[i..i + 3].iter().all(u8::is_ascii_digit) || !is_sep(bytes[i + 3]) {
            continue;
        }
        i += 4;
        // Subscriber: 4 digits with clean right boundary
        if i + 4 > len || !bytes[i..i + 4].iter().all(u8::is_ascii_digit) {
            continue;
        }
        let end = i + 4;
        let next_ok = end == len || !bytes[end].is_ascii_alphanumeric();
        if next_ok {
            return true;
        }
    }
    false
}

fn contains_ssn_like(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() < 11 {
        return false;
    }
    for i in 0..=(bytes.len() - 11) {
        let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        let next_ok = i + 11 == bytes.len() || !bytes[i + 11].is_ascii_alphanumeric();
        if !prev_ok || !next_ok {
            continue;
        }
        let seg = &bytes[i..i + 11];
        if seg[0..3].iter().all(u8::is_ascii_digit)
            && seg[3] == b'-'
            && seg[4..6].iter().all(u8::is_ascii_digit)
            && seg[6] == b'-'
            && seg[7..11].iter().all(u8::is_ascii_digit)
        {
            return true;
        }
    }
    false
}

fn contains_street_address_like(text: &str) -> bool {
    const SUFFIXES: &[&str] = &[
        "street",
        "st",
        "avenue",
        "ave",
        "boulevard",
        "blvd",
        "road",
        "rd",
        "drive",
        "dr",
        "lane",
        "ln",
        "way",
        "court",
        "ct",
        "parkway",
        "pkwy",
    ];
    const PROSE_CONNECTORS: &[&str] = &[
        "by", "led", "for", "with", "from", "via", "and", "or", "is", "was", "are", "to", "at",
        "on", "in", "as", "days", "day", "weeks", "months", "years",
    ];
    let raw_tokens: Vec<&str> = text.split_whitespace().collect();
    for i in 0..raw_tokens.len() {
        let num_raw = raw_tokens[i].trim_start_matches(['(', '"', '\'']);
        if !(2..=5).contains(&num_raw.len()) || !num_raw.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let max_end = (i + 5).min(raw_tokens.len());
        let mut clause_broken = false;
        for (offset, raw_tok) in raw_tokens.iter().take(max_end).skip(i + 1).enumerate() {
            let cleaned = raw_tok
                .trim_matches(|c: char| !c.is_ascii_alphanumeric())
                .to_ascii_lowercase();
            if offset >= 1 && SUFFIXES.contains(&cleaned.as_str()) {
                return true;
            }
            if raw_tok.ends_with([',', ';', ':', ')'])
                || PROSE_CONNECTORS.contains(&cleaned.as_str())
            {
                clause_broken = true;
                break;
            }
        }
        if clause_broken {
            continue;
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
    if contains_ssn_like(text) {
        return Err(PiiViolation {
            field,
            kind: PiiKind::SsnLike,
        });
    }
    if contains_phone_like(text) {
        return Err(PiiViolation {
            field,
            kind: PiiKind::PhoneNumber,
        });
    }
    if contains_street_address_like(text) {
        return Err(PiiViolation {
            field,
            kind: PiiKind::StreetAddress,
        });
    }
    Ok(())
}

/// Validates all public string fields of a legacy `LedgerRecord`.
pub fn validate_public_record(record: &LedgerRecord) -> Result<(), PiiViolation> {
    validate_public_text("role", &record.role)?;
    validate_public_text("url", &record.url)?;
    validate_public_text("notes", &record.notes)?;
    Ok(())
}

/// Validates all public string fields of a canonical `Opportunity` before public export.
pub fn validate_public_opportunity(opp: &Opportunity) -> Result<(), PiiViolation> {
    validate_public_text("company_name", &opp.company_name)?;
    validate_public_text("role", &opp.role)?;
    validate_public_text("req_id", &opp.req_id)?;
    validate_public_text("location", &opp.location)?;
    validate_public_text("compensation", opp.kind.compensation_display())?;
    validate_public_text("resume", &opp.resume)?;
    validate_public_text("url", &opp.url)?;
    validate_public_text("wave", &opp.wave)?;
    validate_public_text("notes", &opp.notes)?;
    Ok(())
}

impl fmt::Display for PiiKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmailAddress => f.write_str("email_address"),
            Self::PhoneNumber => f.write_str("phone_number"),
            Self::StreetAddress => f.write_str("street_address"),
            Self::SsnLike => f.write_str("ssn_like"),
            Self::SecretTokenPrefix => f.write_str("secret_token_prefix"),
        }
    }
}
