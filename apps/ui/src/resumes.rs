//! Resume catalog and 1-page gate model for the Resumes tab.
//!
//! Live and demo catalogs arrive from `GET /api/resumes`. A published Pages
//! snapshot has no resume route, so the tab falls back to unique filenames
//! already recorded on the ledger. Private Studio drafts stay in the browser
//! session and are never written into a snapshot or a second store.

use std::collections::BTreeMap;

use hunt_ledger::TrackerLedgerFile;
use serde_json::Value;

/// One catalog row from `GET /api/resumes`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeCard {
    pub id: String,
    pub filename: String,
    pub track: String,
    pub page_count: Option<u32>,
    pub page_size: String,
    pub sha256: String,
    pub status: GateStatus,
    pub defects: Vec<String>,
    pub grounded_claims_only: bool,
}

/// Hard-gate outcome. Anything other than an explicit pass is blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateStatus {
    Pass,
    Fail,
}

impl GateStatus {
    pub fn is_pass(self) -> bool {
        matches!(self, Self::Pass)
    }

    pub fn badge(self, page_count: Option<u32>) -> String {
        match self {
            Self::Pass => {
                let pages = page_count.filter(|count| *count > 0).unwrap_or(1);
                format!("{pages} / 1 page · PASS")
            }
            Self::Fail => fail_badge(page_count),
        }
    }

    /// Footer line under a catalog card. A failing gate is not ready to submit.
    pub fn footer(self) -> &'static str {
        match self {
            Self::Pass => "1-page Letter invariant verified",
            Self::Fail => "Blocked by 1-page / provenance hard gate",
        }
    }
}

/// Where the catalog came from. Drives the mode pill and whether Studio shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumesMode {
    /// `hunt serve` reading the operator's resume directory.
    Live,
    /// Built-in demo catalog. Studio stays hidden; nothing is compiled.
    Demo,
    /// Published snapshot. Variants come from the ledger only.
    Static,
}

impl ResumesMode {
    pub fn pill(self) -> &'static str {
        match self {
            Self::Live => "Live PDF Gate",
            Self::Demo => "Demo 1-Page Gate",
            Self::Static => "Static Mode",
        }
    }

    /// Studio edits a private draft. A snapshot and the demo catalog cannot.
    pub fn studio_enabled(self) -> bool {
        matches!(self, Self::Live)
    }
}

/// Header counts for the catalog strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResumesSummary {
    pub total: usize,
    pub passed: usize,
    pub blocked: usize,
}

impl ResumesSummary {
    pub fn from_cards(cards: &[ResumeCard]) -> Self {
        let passed = cards.iter().filter(|card| card.status.is_pass()).count();
        Self {
            total: cards.len(),
            passed,
            blocked: cards.len().saturating_sub(passed),
        }
    }
}

/// One resume filename already attached to ledger rows. No PDF bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticResumeVariant {
    pub filename: String,
    pub count: usize,
    pub submitted: usize,
    /// Ledger statuses counted as submitted or interviewing, matching the static JS view.
    pub active: usize,
    pub tracks: Vec<String>,
}

/// Aggregate of ledger-backed variants for the static snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticResumeSummary {
    pub variants: Vec<StaticResumeVariant>,
    pub tracked_with_resume: usize,
}

/// `POST /api/resumes/tailor` reply. The reordered source stays in the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailorResult {
    pub latex: String,
    pub matches: Vec<String>,
}

/// `POST /api/resumes/compile` reply. Preview uses the same-origin PDF route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileResult {
    pub filename: String,
    pub sha256: String,
    pub page_count: u32,
}

/// Decodes `{ mode, resumes }` from `GET /api/resumes`.
pub fn catalog_from_json(value: &Value) -> Result<(ResumesMode, Vec<ResumeCard>), String> {
    let mode = match value.get("mode").and_then(Value::as_str) {
        Some("demo") => ResumesMode::Demo,
        _ => ResumesMode::Live,
    };
    let rows = value
        .get("resumes")
        .and_then(Value::as_array)
        .ok_or_else(|| "Resume catalog has no resumes array.".to_owned())?;
    let cards = rows
        .iter()
        .map(card_from_json)
        .collect::<Result<Vec<_>, _>>()?;
    Ok((mode, cards))
}

fn card_from_json(value: &Value) -> Result<ResumeCard, String> {
    let filename = value
        .get("filename")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| "A resume row is missing its filename.".to_owned())?
        .to_owned();
    let status = match value.get("status").and_then(Value::as_str) {
        Some("pass") => GateStatus::Pass,
        _ => GateStatus::Fail,
    };
    let defects = value
        .get("defects")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Ok(ResumeCard {
        id: value
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or(&filename)
            .to_owned(),
        filename,
        track: value
            .get("track")
            .and_then(Value::as_str)
            .unwrap_or("—")
            .to_owned(),
        page_count: value
            .get("page_count")
            .and_then(Value::as_u64)
            .map(|count| u32::try_from(count).unwrap_or(u32::MAX)),
        page_size: value
            .get("page_size")
            .and_then(Value::as_str)
            .unwrap_or("—")
            .to_owned(),
        sha256: value
            .get("sha256")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        status,
        defects,
        grounded_claims_only: value
            .get("grounded_claims_only")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// Folds a fresh verify report onto the matching catalog row.
pub fn apply_verification(cards: &mut [ResumeCard], report: &Value) -> Result<(), String> {
    let filename = report
        .get("filename")
        .and_then(Value::as_str)
        .ok_or_else(|| "Verification report has no filename.".to_owned())?;
    let card = cards
        .iter_mut()
        .find(|card| card.filename == filename)
        .ok_or_else(|| format!("No catalog row matches {filename}."))?;
    let verified = card_from_json(report)?;
    card.page_count = verified.page_count;
    card.page_size = verified.page_size;
    card.sha256 = verified.sha256;
    card.status = verified.status;
    card.defects = verified.defects;
    card.grounded_claims_only = verified.grounded_claims_only;
    Ok(())
}

/// Counts ledger rows per resume filename. Empty filenames are skipped.
pub fn usage_counts(ledger: &TrackerLedgerFile) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for row in &ledger.applications {
        let filename = row.resume.trim();
        if filename.is_empty() {
            continue;
        }
        *counts.entry(filename.to_owned()).or_insert(0) += 1;
    }
    counts
}

/// Unique resume variants recorded on the ledger, for a snapshot with no catalog.
pub fn static_variants(ledger: &TrackerLedgerFile) -> StaticResumeSummary {
    let mut grouped: BTreeMap<String, StaticResumeVariant> = BTreeMap::new();
    let mut tracked_with_resume = 0usize;
    for row in &ledger.applications {
        let filename = row.resume.trim();
        if filename.is_empty() {
            continue;
        }
        tracked_with_resume += 1;
        let entry = grouped
            .entry(filename.to_owned())
            .or_insert_with(|| StaticResumeVariant {
                filename: filename.to_owned(),
                count: 0,
                submitted: 0,
                active: 0,
                tracks: Vec::new(),
            });
        entry.count += 1;
        if row.status.eq_ignore_ascii_case("submitted") {
            entry.submitted += 1;
            entry.active += 1;
        } else if row.status.eq_ignore_ascii_case("interview") {
            entry.active += 1;
        }
        let track = row.track.trim();
        if !track.is_empty() && !entry.tracks.iter().any(|known| known == track) {
            entry.tracks.push(track.to_owned());
        }
    }
    let mut variants: Vec<_> = grouped.into_values().collect();
    variants.sort_by(|left, right| {
        right
            .count
            .cmp(&left.count)
            .then_with(|| left.filename.cmp(&right.filename))
    });
    StaticResumeSummary {
        variants,
        tracked_with_resume,
    }
}

pub fn tailor_from_json(value: &Value) -> Result<TailorResult, String> {
    let latex = value
        .get("latex")
        .and_then(Value::as_str)
        .ok_or_else(|| "Tailor reply has no LaTeX source.".to_owned())?;
    let matches = value
        .get("matches")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Ok(TailorResult {
        latex: latex.to_owned(),
        matches,
    })
}

pub fn compile_from_json(value: &Value) -> Result<CompileResult, String> {
    let filename = value
        .get("filename")
        .and_then(Value::as_str)
        .filter(|name| is_safe_pdf_name(name))
        .ok_or_else(|| "Compile reply has no previewable PDF name.".to_owned())?;
    let sha256 = value
        .get("sha256")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let page_count = value
        .get("page_count")
        .and_then(Value::as_u64)
        .and_then(|count| u32::try_from(count).ok())
        .ok_or_else(|| "Compile reply has no page count.".to_owned())?;
    Ok(CompileResult {
        filename: filename.to_owned(),
        sha256: sha256.to_owned(),
        page_count,
    })
}

/// Same-origin preview path. Refuses anything that is not a bare PDF filename.
pub fn pdf_preview_path(filename: &str) -> Option<String> {
    is_safe_pdf_name(filename).then(|| format!("/api/resumes/pdf/{filename}"))
}

fn is_safe_pdf_name(filename: &str) -> bool {
    let bytes = filename.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 180
        && filename.ends_with(".pdf")
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

pub fn short_hash(sha256: &str) -> String {
    let trimmed = sha256.trim();
    if trimmed.len() < 12 {
        return trimmed.to_owned();
    }
    format!("{}…{}", &trimmed[..6], &trimmed[trimmed.len() - 4..])
}

pub fn usage_label(count: usize) -> String {
    match count {
        0 => "Not used in tracker".to_owned(),
        1 => "Used in 1 application".to_owned(),
        n => format!("Used in {n} applications"),
    }
}

pub fn static_count_label(count: usize) -> String {
    format!("{count} application{}", if count == 1 { "" } else { "s" })
}

pub fn static_active_label(active: usize) -> String {
    format!("{active} submitted / interviewing")
}

/// Badge text for a failing gate, including the measured page count.
pub fn fail_badge(page_count: Option<u32>) -> String {
    match page_count {
        Some(pages) if pages != 1 => format!("{pages} pages — BLOCKED"),
        _ => "BLOCKED".to_owned(),
    }
}

/// Error text from a failed compile or verify body, falling back to the status.
pub fn api_error_message(status: u16, body: &Value) -> String {
    body.get("error")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Request failed ({status})."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ledger(rows: &[(&str, &str, &str)]) -> TrackerLedgerFile {
        TrackerLedgerFile {
            schema_version: 1,
            updated_at: "2026-12-18T00:00:00Z".to_owned(),
            daily_goal: 5,
            campaign_name: "test".to_owned(),
            applications: rows
                .iter()
                .enumerate()
                .map(
                    |(index, (resume, status, track))| hunt_ledger::TrackerApplicationRow {
                        id: format!("row-{index}"),
                        company: "Example".to_owned(),
                        role: "Engineer".to_owned(),
                        req_id: String::new(),
                        ats: "greenhouse".to_owned(),
                        track: (*track).to_owned(),
                        location: String::new(),
                        remote_eligible: true,
                        compensation: String::new(),
                        resume: (*resume).to_owned(),
                        url: String::new(),
                        wave: String::new(),
                        status: (*status).to_owned(),
                        applied_date: None,
                        submitted_via: "portal".to_owned(),
                        notes: String::new(),
                        kind: None,
                    },
                )
                .collect(),
        }
    }

    #[test]
    fn passing_gate_is_one_page_letter() {
        let (mode, cards) = catalog_from_json(&json!({
            "mode": "live",
            "resumes": [{
                "id": "primary",
                "filename": "example-resume.pdf",
                "track": "swe",
                "page_count": 1,
                "page_size": "612.0x792.0",
                "sha256": "abcdef0123456789ffff",
                "status": "pass",
                "defects": [],
                "grounded_claims_only": true
            }]
        }))
        .expect("catalog");
        assert_eq!(mode, ResumesMode::Live);
        assert!(mode.studio_enabled());
        assert_eq!(cards[0].status, GateStatus::Pass);
        assert_eq!(
            cards[0].status.badge(cards[0].page_count),
            "1 / 1 page · PASS"
        );
        assert_eq!(cards[0].status.footer(), "1-page Letter invariant verified");
        assert!(cards[0].defects.is_empty());
        assert!(cards[0].grounded_claims_only);
        let summary = ResumesSummary::from_cards(&cards);
        assert_eq!(summary.passed, 1);
        assert_eq!(summary.blocked, 0);
        assert_eq!(
            pdf_preview_path(&cards[0].filename).as_deref(),
            Some("/api/resumes/pdf/example-resume.pdf")
        );
    }

    #[test]
    fn failing_gate_stays_blocked_with_defects() {
        let (mode, mut cards) = catalog_from_json(&json!({
            "mode": "demo",
            "resumes": [{
                "id": "bad",
                "filename": "two-page.pdf",
                "track": "swe",
                "page_count": 2,
                "page_size": "612.0x792.0",
                "sha256": "0123456789abcdef0000",
                "status": "fail",
                "defects": ["2 pages (ATS hard gate requires exactly 1 page)"],
                "grounded_claims_only": false
            }]
        }))
        .expect("catalog");
        assert_eq!(mode, ResumesMode::Demo);
        assert!(!mode.studio_enabled());
        assert_eq!(cards[0].status, GateStatus::Fail);
        assert_eq!(fail_badge(cards[0].page_count), "2 pages — BLOCKED");
        assert_eq!(
            cards[0].status.footer(),
            "Blocked by 1-page / provenance hard gate"
        );
        assert_eq!(cards[0].defects.len(), 1);
        assert_eq!(ResumesSummary::from_cards(&cards).blocked, 1);

        apply_verification(
            &mut cards,
            &json!({
                "filename": "two-page.pdf",
                "page_count": 1,
                "page_size": "612.0x792.0",
                "sha256": "fedcba9876543210aaaa",
                "status": "pass",
                "defects": [],
                "grounded_claims_only": true
            }),
        )
        .expect("verify");
        assert_eq!(cards[0].status, GateStatus::Pass);
        assert!(cards[0].defects.is_empty());
        assert_eq!(cards[0].page_count, Some(1));
    }

    #[test]
    fn unknown_status_is_blocked() {
        let (_, cards) = catalog_from_json(&json!({
            "resumes": [{ "filename": "mystery.pdf", "status": "maybe" }]
        }))
        .expect("catalog");
        assert_eq!(cards[0].status, GateStatus::Fail);
        assert_eq!(fail_badge(None), "BLOCKED");
    }

    #[test]
    fn static_variants_aggregate_ledger_filenames_only() {
        let summary = static_variants(&ledger(&[
            ("a.pdf", "submitted", "swe"),
            ("b.pdf", "draft", "ml"),
            ("a.pdf", "submitted", "swe"),
            ("a.pdf", "recruiter", "security"),
            ("", "submitted", "swe"),
            ("  ", "submitted", "swe"),
        ]));
        assert_eq!(summary.tracked_with_resume, 4);
        assert_eq!(summary.variants.len(), 2);
        assert_eq!(summary.variants[0].filename, "a.pdf");
        assert_eq!(summary.variants[0].count, 3);
        assert_eq!(summary.variants[0].submitted, 2);
        assert_eq!(summary.variants[0].active, 2);
        assert_eq!(summary.variants[0].tracks, vec!["swe", "security"]);
        assert_eq!(summary.variants[1].filename, "b.pdf");
        assert_eq!(
            usage_counts(&ledger(&[
                ("a.pdf", "submitted", "swe"),
                ("a.pdf", "draft", "ml")
            ])),
            BTreeMap::from([("a.pdf".to_owned(), 2)])
        );
    }

    #[test]
    fn compile_and_tailor_replies_decode() {
        let compiled = compile_from_json(&json!({
            "filename": "tailored-abcd1234.pdf",
            "sha256": "0123456789abcdef",
            "page_count": 1
        }))
        .expect("compile");
        assert_eq!(compiled.page_count, 1);
        assert!(pdf_preview_path("../secret.pdf").is_none());
        assert!(pdf_preview_path("nested/name.pdf").is_none());
        assert!(compile_from_json(&json!({"filename": "../x.pdf", "page_count": 1})).is_err());

        let tailored = tailor_from_json(&json!({
            "latex": "\\documentclass{article}",
            "matches": ["rust"]
        }))
        .expect("tailor");
        assert_eq!(tailored.matches, vec!["rust".to_owned()]);
        assert!(!tailored.latex.contains("style="));
    }

    #[test]
    fn labels_and_errors_stay_plain_text() {
        assert_eq!(usage_label(0), "Not used in tracker");
        assert_eq!(usage_label(1), "Used in 1 application");
        assert_eq!(static_count_label(2), "2 applications");
        assert_eq!(static_active_label(1), "1 submitted / interviewing");
        assert_eq!(short_hash("abcdef0123456789"), "abcdef…6789");
        assert_eq!(
            api_error_message(422, &json!({"error": "resume exceeds one page"})),
            "resume exceeds one page"
        );
        assert!(mode_pill_has_no_markup(ResumesMode::Static.pill()));
    }

    fn mode_pill_has_no_markup(text: &str) -> bool {
        !text.contains('<') && !text.contains("style=")
    }
}
