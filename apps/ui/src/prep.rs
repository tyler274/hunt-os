//! Interview Prep models, citation parsing, and host JSON decoding.
//!
//! Study modules and glossary entries load through the existing prep routes.
//! This module never opens a store of its own. A missing citation key is
//! labeled as missing rather than invented.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Study track for interactive interview prep modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrepTrack {
    GeneralCareer,
    BehavioralStar,
    SystemsEngineering,
    HealthcareOps,
    FinanceBusiness,
    TradesOperations,
    Custom,
}

impl PrepTrack {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GeneralCareer => "general_career",
            Self::BehavioralStar => "behavioral_star",
            Self::SystemsEngineering => "systems_engineering",
            Self::HealthcareOps => "healthcare_ops",
            Self::FinanceBusiness => "finance_business",
            Self::TradesOperations => "trades_operations",
            Self::Custom => "custom",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::GeneralCareer => "General Career",
            Self::BehavioralStar => "Behavioral & STAR",
            Self::HealthcareOps => "Healthcare & Ops",
            Self::FinanceBusiness => "Finance & Office",
            Self::TradesOperations => "Trades & Logistics",
            Self::SystemsEngineering => "Technical & Systems",
            Self::Custom => "Custom",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "general_career" | "general" | "beginner" | "non_stem" => Some(Self::GeneralCareer),
            "behavioral_star" | "behavioral" | "star" => Some(Self::BehavioralStar),
            "systems_engineering" | "systems" | "technical" | "engineering" => {
                Some(Self::SystemsEngineering)
            }
            "healthcare_ops" | "healthcare" | "clinical" | "operations" => {
                Some(Self::HealthcareOps)
            }
            "finance_business" | "finance" | "business" | "admin" => Some(Self::FinanceBusiness),
            "trades_operations" | "trades" | "warehouse" | "logistics" => {
                Some(Self::TradesOperations)
            }
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    pub const ALL: [Self; 7] = [
        Self::GeneralCareer,
        Self::BehavioralStar,
        Self::HealthcareOps,
        Self::FinanceBusiness,
        Self::TradesOperations,
        Self::SystemsEngineering,
        Self::Custom,
    ];
}

/// Accessible difficulty level for a prep study module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrepDifficulty {
    Beginner,
    Intermediate,
    Advanced,
}

impl PrepDifficulty {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Beginner => "beginner",
            Self::Intermediate => "intermediate",
            Self::Advanced => "advanced",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Beginner => "Beginner",
            Self::Intermediate => "Intermediate",
            Self::Advanced => "Advanced",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "beginner" | "entry" | "starter" | "newcomer" => Some(Self::Beginner),
            "intermediate" | "mid" => Some(Self::Intermediate),
            "advanced" | "senior" | "expert" => Some(Self::Advanced),
            _ => None,
        }
    }

    pub const ALL: [Self; 3] = [Self::Beginner, Self::Intermediate, Self::Advanced];
}

/// One interactive self-check quiz question inside a prep study module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepQuizQuestion {
    pub id: String,
    pub question: String,
    #[serde(default)]
    pub hint: String,
    pub answer: String,
    #[serde(default)]
    pub citation_keys: Vec<String>,
}

/// A verified educational citation rendered as an inline `[cite:<key>]` pill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepCitation {
    #[serde(default)]
    pub id: String,
    pub cite_key: String,
    pub title: String,
    pub source_org: String,
    pub url: String,
    pub plain_english_note: String,
    #[serde(default)]
    pub key_takeaway: String,
    #[serde(default)]
    pub topic_tag: String,
    #[serde(default)]
    pub created_at: String,
}

/// Interactive in-app study module returned by `GET /api/prep/modules`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepStudyModule {
    pub id: String,
    #[serde(default)]
    pub slug: String,
    pub title: String,
    pub track: PrepTrack,
    pub difficulty: PrepDifficulty,
    #[serde(default)]
    pub plain_english_summary: String,
    pub body_markdown: String,
    #[serde(default)]
    pub quiz: Vec<PrepQuizQuestion>,
    #[serde(default)]
    pub mastery_pct: u8,
    #[serde(default)]
    pub completed_questions: Vec<String>,
    #[serde(default)]
    pub linked_application_id: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

/// Aggregate mastery across the study catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PrepStudioSummary {
    #[serde(default)]
    pub total_modules: u32,
    #[serde(default)]
    pub completed_modules: u32,
    #[serde(default)]
    pub average_mastery_pct: u8,
    #[serde(default)]
    pub total_citations: u32,
}

/// One load of the study catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepStudioLoad {
    pub modules: Vec<PrepStudyModule>,
    pub citations: Vec<PrepCitation>,
    pub citations_by_key: BTreeMap<String, PrepCitation>,
    pub summary: PrepStudioSummary,
}

/// Fields posted to `POST /api/prep/modules`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPrepStudyModule {
    pub title: String,
    pub track: PrepTrack,
    pub difficulty: PrepDifficulty,
    pub plain_english_summary: String,
    pub body_markdown: String,
    pub quiz: Vec<PrepQuizQuestion>,
}

impl NewPrepStudyModule {
    pub fn to_json(&self) -> Value {
        json!({
            "title": self.title,
            "track": self.track.as_str(),
            "difficulty": self.difficulty.as_str(),
            "plain_english_summary": self.plain_english_summary,
            "body_markdown": self.body_markdown,
            "quiz": self.quiz,
        })
    }
}

/// One opportunity row used to populate the prep-pack selector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepOpportunityItem {
    pub id: String,
    pub company: String,
    pub role: String,
    pub status: String,
    pub resume: String,
    pub track: String,
}

/// One generated interview prep pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepPackEntry {
    pub opportunity_id: String,
    pub company: String,
    pub role: String,
    pub resume: String,
    pub track: String,
    pub generated_at: String,
    pub markdown: String,
    pub jd_summary: String,
    pub company_brief: String,
    pub prep_topics: Vec<String>,
}

/// Catalog filter chips matching the legacy studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrepFilter {
    All,
    BeginnerNonStem,
    BehavioralStar,
    HealthcareOps,
    SystemsEngineering,
}

impl PrepFilter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::BeginnerNonStem,
        Self::BehavioralStar,
        Self::HealthcareOps,
        Self::SystemsEngineering,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::BeginnerNonStem => "beginner_non_stem",
            Self::BehavioralStar => "behavioral_star",
            Self::HealthcareOps => "healthcare_ops",
            Self::SystemsEngineering => "systems_engineering",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All Guides",
            Self::BeginnerNonStem => "Beginner & Non-STEM",
            Self::BehavioralStar => "Behavioral (STAR)",
            Self::HealthcareOps => "Healthcare & Ops",
            Self::SystemsEngineering => "Technical",
        }
    }
}

/// One block of cited lesson text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CitedBlock {
    Paragraph(Vec<CitedToken>),
    ListItem(Vec<CitedToken>),
}

/// One inline token after citation and markdown splitting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CitedToken {
    Text(String),
    Strong(String),
    Emphasis(String),
    Code(String),
    CitationPill {
        key: String,
        number: u32,
        citation: Box<PrepCitation>,
    },
    MissingCitation(String),
}

pub const STUDIO_SNAPSHOT_NOTE: &str = "Read-only static mode: browse the exported study guides. Launch hunt serve or hunt demo locally to save quiz mastery and author custom cited study guides.";

pub const PACK_SNAPSHOT_NOTE: &str = "Read-only static mode: live fact-checked prep pack generation requires hunt serve or hunt demo locally.";

pub const HOST_MISSING_NOTE: &str = "The local host is not answering. Exported study guides stay readable; generation and quiz progress stay off.";

/// True when `url` is an http(s) link safe to open.
pub fn http_url(url: &str) -> Option<&str> {
    let trimmed = url.trim();
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        Some(trimmed)
    } else {
        None
    }
}

/// Filter modules the same way the legacy studio chips do.
pub fn filter_modules(modules: &[PrepStudyModule], filter: PrepFilter) -> Vec<PrepStudyModule> {
    modules
        .iter()
        .filter(|module| match filter {
            PrepFilter::All => true,
            PrepFilter::BeginnerNonStem => {
                module.difficulty == PrepDifficulty::Beginner
                    || matches!(
                        module.track,
                        PrepTrack::GeneralCareer
                            | PrepTrack::BehavioralStar
                            | PrepTrack::HealthcareOps
                            | PrepTrack::FinanceBusiness
                            | PrepTrack::TradesOperations
                    )
            }
            PrepFilter::BehavioralStar => module.track == PrepTrack::BehavioralStar,
            PrepFilter::HealthcareOps => module.track == PrepTrack::HealthcareOps,
            PrepFilter::SystemsEngineering => module.track == PrepTrack::SystemsEngineering,
        })
        .cloned()
        .collect()
}

/// Glossary search across key, title, org, notes, takeaway, and topic.
pub fn filter_citations(citations: &[PrepCitation], query: &str) -> Vec<PrepCitation> {
    let needle = query.trim().to_ascii_lowercase();
    citations
        .iter()
        .filter(|citation| {
            if needle.is_empty() {
                return true;
            }
            [
                citation.cite_key.as_str(),
                citation.title.as_str(),
                citation.source_org.as_str(),
                citation.plain_english_note.as_str(),
                citation.key_takeaway.as_str(),
                citation.topic_tag.as_str(),
            ]
            .join(" ")
            .to_ascii_lowercase()
            .contains(&needle)
        })
        .cloned()
        .collect()
}

/// Split cited markdown into paragraphs and list items.
pub fn parse_cited_markdown(
    markdown: &str,
    citations: &BTreeMap<String, PrepCitation>,
) -> Vec<CitedBlock> {
    let mut blocks = Vec::new();
    let mut cite_index = BTreeMap::<String, u32>::new();
    for raw_line in markdown.split('\n') {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = list_item_rest(trimmed) {
            blocks.push(CitedBlock::ListItem(tokenize_inline(
                rest,
                citations,
                &mut cite_index,
            )));
        } else {
            blocks.push(CitedBlock::Paragraph(tokenize_inline(
                raw_line,
                citations,
                &mut cite_index,
            )));
        }
    }
    blocks
}

/// Visible label for a missing citation key.
pub fn missing_citation_label(key: &str) -> String {
    format!("[missing citation: {key}]")
}

/// Markdown shown for a generated pack. Prefer the host markdown.
pub fn format_prep_pack_markdown(entry: &PrepPackEntry) -> String {
    if !entry.markdown.trim().is_empty() {
        return entry.markdown.clone();
    }
    let mut lines = vec![format!(
        "# Interview Prep Pack — {}{}",
        if entry.company.is_empty() {
            "Opportunity"
        } else {
            entry.company.as_str()
        },
        if entry.role.is_empty() {
            String::new()
        } else {
            format!(" ({})", entry.role)
        }
    )];
    lines.push(String::new());
    lines.push(format!(
        "- **Resume Artifact:** `{}`",
        if entry.resume.is_empty() {
            "Unassigned"
        } else {
            entry.resume.as_str()
        }
    ));
    if !entry.track.is_empty() {
        lines.push(format!("- **Track:** {}", entry.track));
    }
    if !entry.generated_at.is_empty() {
        lines.push(format!("- **Generated At:** {}", entry.generated_at));
    }
    if !entry.jd_summary.is_empty() {
        lines.push(String::new());
        lines.push("## Role Summary".to_owned());
        lines.push(String::new());
        lines.push(entry.jd_summary.clone());
    }
    if !entry.company_brief.is_empty() {
        lines.push(String::new());
        lines.push("## Company Brief".to_owned());
        lines.push(String::new());
        lines.push(entry.company_brief.clone());
    }
    if !entry.prep_topics.is_empty() {
        lines.push(String::new());
        lines.push("## Technical Prep Topics".to_owned());
        lines.push(String::new());
        for topic in &entry.prep_topics {
            lines.push(format!("- {topic}"));
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

/// Filename for a markdown export of one pack.
pub fn prep_pack_filename(entry: &PrepPackEntry) -> String {
    let raw = if entry.opportunity_id.is_empty() {
        entry.company.as_str()
    } else {
        entry.opportunity_id.as_str()
    };
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' {
            slug.push(ch);
            prev_dash = false;
        } else if !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "prep-pack" } else { slug };
    format!("huntos-prep-{slug}.md")
}

/// Decode `GET /api/prep/modules`.
pub fn decode_prep_studio(body: &Value) -> Result<PrepStudioLoad, String> {
    let modules = decode_modules(body.get("modules").unwrap_or(body))?;
    let citations = decode_citations(body.get("citations").unwrap_or(&Value::Array(Vec::new())))?;
    let mut citations_by_key = citations_map(&citations);
    if let Some(map) = body.get("citations_by_key").and_then(Value::as_object) {
        for (key, value) in map {
            if let Ok(citation) = serde_json::from_value::<PrepCitation>(value.clone()) {
                citations_by_key.insert(key.clone(), citation);
            }
        }
    }
    let summary = body
        .get("summary")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_else(|| summarize(&modules, citations.len()));
    Ok(PrepStudioLoad {
        modules,
        citations,
        citations_by_key,
        summary,
    })
}

/// Decode `GET /api/prep/citations`.
pub fn decode_citations_payload(body: &Value) -> Result<Vec<PrepCitation>, String> {
    decode_citations(body.get("citations").unwrap_or(body))
}

/// Decode `GET /api/prep`.
pub fn decode_prep_packs(body: &Value) -> Result<Vec<PrepPackEntry>, String> {
    let items = body
        .get("prep_packs")
        .or_else(|| body.get("packs"))
        .and_then(Value::as_array)
        .ok_or_else(|| "prep packs response is missing prep_packs".to_owned())?;
    items.iter().map(decode_pack_entry).collect()
}

/// Decode `POST /api/prep/generate`.
pub fn decode_generated_pack(body: &Value) -> Result<PrepPackEntry, String> {
    decode_pack_entry(body)
}

/// Decode `POST /api/prep/modules` or progress replies that include `module`.
pub fn decode_module_reply(
    body: &Value,
) -> Result<(PrepStudyModule, Option<PrepStudioSummary>), String> {
    let module = body
        .get("module")
        .ok_or_else(|| "host reply is missing module".to_owned())
        .and_then(decode_module)?;
    let summary = body
        .get("summary")
        .and_then(|value| serde_json::from_value(value.clone()).ok());
    Ok((module, summary))
}

/// Map ledger rows into prep-pack selector items, interview-first.
pub fn opportunities_from_ledger(
    rows: &[hunt_ledger::TrackerApplicationRow],
) -> Vec<PrepOpportunityItem> {
    let mut items: Vec<PrepOpportunityItem> = rows
        .iter()
        .filter(|row| !row.id.trim().is_empty())
        .map(|row| PrepOpportunityItem {
            id: row.id.clone(),
            company: row.company.clone(),
            role: row.role.clone(),
            status: row.status.clone(),
            resume: row.resume.clone(),
            track: row.track.clone(),
        })
        .collect();
    items.sort_by(|left, right| {
        status_priority(&left.status)
            .cmp(&status_priority(&right.status))
            .then_with(|| left.company.cmp(&right.company))
            .then_with(|| left.role.cmp(&right.role))
    });
    items
}

/// Merge pack-only opportunity ids into the selector.
pub fn merge_pack_opportunities(
    mut items: Vec<PrepOpportunityItem>,
    packs: &[PrepPackEntry],
) -> Vec<PrepOpportunityItem> {
    let mut seen: BTreeSet<String> = items.iter().map(|item| item.id.clone()).collect();
    for pack in packs {
        if pack.opportunity_id.is_empty() || !seen.insert(pack.opportunity_id.clone()) {
            continue;
        }
        items.insert(
            0,
            PrepOpportunityItem {
                id: pack.opportunity_id.clone(),
                company: if pack.company.is_empty() {
                    pack.opportunity_id.clone()
                } else {
                    pack.company.clone()
                },
                role: pack.role.clone(),
                status: "interview".to_owned(),
                resume: pack.resume.clone(),
                track: pack.track.clone(),
            },
        );
    }
    items
}

/// Label for one opportunity option.
pub fn opportunity_label(item: &PrepOpportunityItem) -> String {
    let status = if item.status.is_empty() {
        "QUEUED"
    } else {
        item.status.as_str()
    };
    let mut label = format!("[{}] {}", status.to_ascii_uppercase(), item.company);
    if !item.role.is_empty() {
        let _ = write!(label, " — {}", item.role);
    }
    if !item.resume.is_empty() {
        let _ = write!(label, " ({})", item.resume);
    }
    label
}

/// Embedded starter catalog used when the host or snapshot cannot load modules.
pub fn starter_studio() -> PrepStudioLoad {
    let citations = starter_citations();
    let modules = starter_modules();
    let citations_by_key = citations_map(&citations);
    let summary = summarize(&modules, citations.len());
    PrepStudioLoad {
        modules,
        citations,
        citations_by_key,
        summary,
    }
}

/// First citation key found on a module body or quiz, if any.
pub fn first_citation_key(module: &PrepStudyModule) -> Option<String> {
    citation_keys_in(&module.body_markdown)
        .into_iter()
        .chain(module.quiz.iter().flat_map(|question| {
            citation_keys_in(&question.answer)
                .into_iter()
                .chain(question.citation_keys.iter().cloned())
        }))
        .next()
}

/// Source citation shown on a module list item and reader header.
///
/// A key that is absent from the glossary is labeled as missing rather than
/// given an invented source. Modules with no citation key return `None`.
pub fn source_citation_label(
    module: &PrepStudyModule,
    citations: &BTreeMap<String, PrepCitation>,
) -> Option<String> {
    let key = first_citation_key(module)?;
    Some(match citations.get(&key) {
        Some(citation) if !citation.source_org.trim().is_empty() => {
            format!("[cite:{key}] · {}", citation.source_org.trim())
        }
        Some(_) => format!("[cite:{key}]"),
        None => missing_citation_label(&key),
    })
}

fn citation_keys_in(text: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("[cite:") {
        let after = &rest[start + 6..];
        if let Some(end) = after.find(']') {
            let key = after[..end].trim().to_ascii_lowercase();
            if !key.is_empty() {
                keys.push(key);
            }
            rest = &after[end + 1..];
        } else {
            break;
        }
    }
    keys
}

fn list_item_rest(trimmed: &str) -> Option<&str> {
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && (bytes[0] == b'-' || bytes[0] == b'*') && bytes[1].is_ascii_whitespace()
    {
        Some(trimmed[2..].trim_start())
    } else {
        None
    }
}

fn tokenize_inline(
    text: &str,
    citations: &BTreeMap<String, PrepCitation>,
    cite_index: &mut BTreeMap<String, u32>,
) -> Vec<CitedToken> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut plain = String::new();
    while i < chars.len() {
        if starts_with(&chars, i, "[cite:") {
            if let Some(end) = find_from(&chars, i + 6, ']') {
                flush_plain(&mut tokens, &mut plain);
                let key: String = chars[i + 6..end]
                    .iter()
                    .collect::<String>()
                    .trim()
                    .to_ascii_lowercase();
                if key.is_empty() {
                    plain.push_str("[cite:]");
                } else {
                    let number = next_cite_number(cite_index, &key);
                    if let Some(citation) = citations.get(&key) {
                        tokens.push(CitedToken::CitationPill {
                            key,
                            number,
                            citation: Box::new(citation.clone()),
                        });
                    } else {
                        tokens.push(CitedToken::MissingCitation(key));
                    }
                }
                i = end + 1;
                continue;
            }
        }
        if starts_with(&chars, i, "**") {
            if let Some(end) = find_seq(&chars, i + 2, &['*', '*']) {
                flush_plain(&mut tokens, &mut plain);
                tokens.push(CitedToken::Strong(chars[i + 2..end].iter().collect()));
                i = end + 2;
                continue;
            }
        }
        if chars[i] == '`' {
            if let Some(end) = find_from(&chars, i + 1, '`') {
                flush_plain(&mut tokens, &mut plain);
                tokens.push(CitedToken::Code(chars[i + 1..end].iter().collect()));
                i = end + 1;
                continue;
            }
        }
        if chars[i] == '*' && !starts_with(&chars, i, "**") {
            if let Some(end) = find_from(&chars, i + 1, '*') {
                if end > i + 1 {
                    flush_plain(&mut tokens, &mut plain);
                    tokens.push(CitedToken::Emphasis(chars[i + 1..end].iter().collect()));
                    i = end + 1;
                    continue;
                }
            }
        }
        plain.push(chars[i]);
        i += 1;
    }
    flush_plain(&mut tokens, &mut plain);
    tokens
}

fn next_cite_number(cite_index: &mut BTreeMap<String, u32>, key: &str) -> u32 {
    if let Some(number) = cite_index.get(key) {
        *number
    } else {
        let number = u32::try_from(cite_index.len() + 1).unwrap_or(u32::MAX);
        cite_index.insert(key.to_owned(), number);
        number
    }
}

fn starts_with(chars: &[char], index: usize, needle: &str) -> bool {
    needle
        .chars()
        .enumerate()
        .all(|(offset, ch)| chars.get(index + offset) == Some(&ch))
}

fn find_from(chars: &[char], start: usize, needle: char) -> Option<usize> {
    chars
        .iter()
        .enumerate()
        .skip(start)
        .find_map(|(index, ch)| (*ch == needle).then_some(index))
}

fn find_seq(chars: &[char], start: usize, needle: &[char]) -> Option<usize> {
    if needle.is_empty() || start >= chars.len() {
        return None;
    }
    (start..=chars.len().saturating_sub(needle.len())).find(|&index| {
        chars
            .get(index..index + needle.len())
            .is_some_and(|slice| slice == needle)
    })
}

fn flush_plain(tokens: &mut Vec<CitedToken>, plain: &mut String) {
    if !plain.is_empty() {
        tokens.push(CitedToken::Text(std::mem::take(plain)));
    }
}

fn decode_modules(value: &Value) -> Result<Vec<PrepStudyModule>, String> {
    let items = value
        .as_array()
        .ok_or_else(|| "prep modules response is missing modules".to_owned())?;
    items.iter().map(decode_module).collect()
}

fn decode_module(value: &Value) -> Result<PrepStudyModule, String> {
    serde_json::from_value(value.clone()).map_err(|err| format!("prep module: {err}"))
}

fn decode_citations(value: &Value) -> Result<Vec<PrepCitation>, String> {
    let items = value
        .as_array()
        .ok_or_else(|| "prep citations response is missing citations".to_owned())?;
    items
        .iter()
        .map(|item| {
            serde_json::from_value(item.clone()).map_err(|err| format!("prep citation: {err}"))
        })
        .collect()
}

fn decode_pack_entry(value: &Value) -> Result<PrepPackEntry, String> {
    let pack = value.get("pack").unwrap_or(value);
    let opportunity_id = string_field(value, "opportunity_id")
        .or_else(|| string_field(pack, "opportunity_id"))
        .or_else(|| string_field(pack, "opportunityId"))
        .unwrap_or_default();
    if opportunity_id.is_empty() {
        return Err("prep pack is missing opportunity_id".to_owned());
    }
    let topics = pack
        .get("prep_topics")
        .or_else(|| pack.get("prepTopics"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Ok(PrepPackEntry {
        opportunity_id,
        company: string_field(value, "company")
            .or_else(|| string_field(pack, "company_slug"))
            .or_else(|| string_field(pack, "companySlug"))
            .unwrap_or_default(),
        role: string_field(value, "role").unwrap_or_default(),
        resume: string_field(value, "resume")
            .or_else(|| string_field(pack, "resume_artifact"))
            .or_else(|| string_field(pack, "resumeArtifact"))
            .unwrap_or_default(),
        track: string_field(value, "track").unwrap_or_default(),
        generated_at: string_field(value, "generated_at").unwrap_or_default(),
        markdown: string_field(value, "markdown").unwrap_or_default(),
        jd_summary: string_field(pack, "jd_summary")
            .or_else(|| string_field(pack, "jdSummary"))
            .unwrap_or_default(),
        company_brief: string_field(pack, "company_brief")
            .or_else(|| string_field(pack, "companyBrief"))
            .unwrap_or_default(),
        prep_topics: topics,
    })
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToOwned::to_owned)
}

fn citations_map(citations: &[PrepCitation]) -> BTreeMap<String, PrepCitation> {
    citations
        .iter()
        .map(|citation| (citation.cite_key.clone(), citation.clone()))
        .collect()
}

fn summarize(modules: &[PrepStudyModule], citation_count: usize) -> PrepStudioSummary {
    let total_modules = u32::try_from(modules.len()).unwrap_or(u32::MAX);
    let completed_modules = u32::try_from(
        modules
            .iter()
            .filter(|module| module.mastery_pct >= 100)
            .count(),
    )
    .unwrap_or(u32::MAX);
    let average_mastery_pct = if modules.is_empty() {
        0
    } else {
        let sum: u32 = modules
            .iter()
            .map(|module| u32::from(module.mastery_pct))
            .sum();
        u8::try_from(sum / total_modules.max(1)).unwrap_or(0)
    };
    PrepStudioSummary {
        total_modules,
        completed_modules,
        average_mastery_pct,
        total_citations: u32::try_from(citation_count).unwrap_or(u32::MAX),
    }
}

fn status_priority(status: &str) -> u8 {
    match status {
        "interview" => 0,
        "submitted" => 1,
        "ready_to_submit" => 2,
        "action_needed" => 3,
        "queued" => 4,
        "already_applied_prior" => 5,
        "declined" => 6,
        "closed" => 7,
        _ => 99,
    }
}

type CitationRow = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

fn starter_citations() -> Vec<PrepCitation> {
    const ROWS: [CitationRow; 14] = [
        (
            "cite-ats-keywords",
            "ats-keywords",
            "Resumes & Applicant Tracking Systems",
            "U.S. DOL CareerOneStop",
            "https://www.careeronestop.org/JobSearch/Resumes/resumes.aspx",
            "An Applicant Tracking System (ATS) is the hiring software most companies use to organize resumes. Clean headings and plain words from the job posting help your resume get read by a human.",
            "Mirror the exact skill phrases from the job description honestly on a clean, single-column resume.",
            "job_search",
        ),
        (
            "cite-bls-ooh",
            "bls-ooh",
            "Occupational Outlook Handbook",
            "U.S. Bureau of Labor Statistics",
            "https://www.bls.gov/ooh/",
            "The Bureau of Labor Statistics publishes plain-English profiles for hundreds of careers—showing typical daily duties, required training, median pay, and 10-year job growth.",
            "Check BLS career profiles to spot fast-growing roles and verify realistic pay ranges before applying.",
            "career_exploration",
        ),
        (
            "cite-star-method",
            "star-method",
            "Interview Tips & Behavioral Questions",
            "U.S. DOL CareerOneStop",
            "https://www.careeronestop.org/JobSearch/Interview/interview-tips.aspx",
            "STAR stands for Situation, Task, Action, and Result. It gives you a simple 4-step story outline so you never ramble when an interviewer asks 'Tell me about a time when...'.",
            "Spend most of your answer on the Action YOU took and the concrete Result—even from everyday work or volunteering.",
            "behavioral",
        ),
        (
            "cite-onet-skills",
            "onet-skills",
            "O*NET OnLine Skills & Work Activities",
            "O*NET / U.S. Department of Labor",
            "https://www.onetonline.org/",
            "O*NET maps how everyday skills—like scheduling, customer care, inventory tracking, or conflict resolution—transfer directly into dozens of other job titles.",
            "Your past experience counts even when switching fields: translate job duties into transferable skills.",
            "career_exploration",
        ),
        (
            "cite-eeoc-rights",
            "eeoc-rights",
            "Job Applicant Rights & Equal Employment Opportunity",
            "U.S. Equal Employment Opportunity Commission (EEOC)",
            "https://www.eeoc.gov/youth/job-applicants",
            "Federal law protects job applicants from discrimination and clarifies that demographic/EEO questions on applications are voluntary and separated from hiring decisions.",
            "You always have the right to select 'Prefer not to answer' on voluntary demographic fields.",
            "workplace_rights",
        ),
        (
            "cite-bls-wage",
            "bls-wage",
            "Occupational Employment and Wage Statistics",
            "U.S. Bureau of Labor Statistics",
            "https://www.bls.gov/oes/",
            "OEWS tracks real hourly and annual pay percentiles across US cities and industries so you can prepare a fair salary expectation backed by public data.",
            "Use local wage data to state a confident range instead of guessing under pressure.",
            "compensation",
        ),
        (
            "cite-hhs-hipaa",
            "hhs-hipaa",
            "Summary of the HIPAA Privacy Rule",
            "U.S. Dept. of Health & Human Services (HHS)",
            "https://www.hhs.gov/hipaa/for-professionals/privacy/laws-regulations/index.html",
            "HIPAA is the U.S. rule that protects patients' private medical details (Protected Health Information). Healthcare and clinic staff share only the 'minimum necessary' information with authorized teammates.",
            "Never discuss patient details in public areas or send private records over unapproved channels.",
            "healthcare",
        ),
        (
            "cite-osha-safety",
            "osha-safety",
            "Worker Rights & Workplace Safety Fundamentals",
            "U.S. OSHA",
            "https://www.osha.gov/workers",
            "OSHA sets clear safety practices for warehouses, clinics, labs, and offices—including hazard reporting, protective gear, and escalation when something looks unsafe.",
            "In operations interviews, showing you follow checklists and escalate hazards early is a major strength.",
            "operations",
        ),
        (
            "cite-mdn-http",
            "mdn-http",
            "An Overview of HTTP & Web APIs",
            "MDN Web Docs",
            "https://developer.mozilla.org/en-US/docs/Web/HTTP/Overview",
            "HTTP is the request-and-response language web browsers and servers use to talk to each other. Status codes like 200 (OK), 404 (Not Found), and 500 (Server Error) tell you what happened.",
            "Understanding HTTP methods (GET, POST, PUT, DELETE) and status codes unlocks almost every web interview.",
            "technical",
        ),
        (
            "cite-mdn-a11y",
            "mdn-a11y",
            "Web Accessibility & Keyboard Navigation",
            "MDN Web Docs",
            "https://developer.mozilla.org/en-US/docs/Web/Accessibility",
            "Accessible software works smoothly with keyboards, screen readers, clear labels, and high contrast—making tools faster and easier for everyone to use.",
            "Clear labels, keyboard navigation (Tab/Escape), and plain language help every user succeed.",
            "accessibility",
        ),
        (
            "cite-cuda-memory",
            "cuda-memory",
            "CUDA C++ Programming Guide — Memory Hierarchy",
            "NVIDIA CUDA Documentation",
            "https://docs.nvidia.com/cuda/cuda-c-programming-guide/",
            "GPUs get huge speedups by running thousands of tiny threads at once, but memory speed is the main bottleneck. Fast on-chip shared memory and coalesced global reads keep GPU cores busy.",
            "Think about memory layout first: coalesced accesses and shared-memory tiling often beat raw math optimizations.",
            "gpu_systems",
        ),
        (
            "cite-rust-ownership",
            "rust-ownership",
            "Understanding Ownership & Memory Safety",
            "The Rust Programming Language Book",
            "https://doc.rust-lang.org/book/ch04-00-understanding-ownership.html",
            "Rust tracks which part of a program 'owns' every piece of memory at compile time, preventing crashes and security bugs like use-after-free without needing a slow garbage collector.",
            "One owner at a time, plus either many shared readers OR one mutable writer—checked before the program even runs.",
            "systems",
        ),
        (
            "cite-rust-concurrency",
            "rust-concurrency",
            "Fearless Concurrency (Send & Sync)",
            "The Rust Programming Language Book",
            "https://doc.rust-lang.org/book/ch16-00-concurrency.html",
            "Data races happen when two threads change the same data at the same time unpredictably. Rust uses the Send and Sync traits to catch unsafe cross-thread sharing at compile time.",
            "Prefer message passing or scoped synchronization primitives so concurrent code stays predictable.",
            "systems",
        ),
        (
            "cite-nist-sec",
            "nist-sec",
            "NIST Cybersecurity Framework Overview",
            "National Institute of Standards and Technology (NIST)",
            "https://www.nist.gov/cyberframework",
            "NIST groups practical security habits into Govern, Identify, Protect, Detect, Respond, and Recover—giving both technical and non-technical teams a shared security checklist.",
            "Least privilege, strong unique passwords, and failing closed on unknown prompts protect every workflow.",
            "security",
        ),
    ];
    ROWS.into_iter()
        .map(
            |(id, cite_key, title, source_org, url, note, takeaway, tag)| PrepCitation {
                id: id.to_owned(),
                cite_key: cite_key.to_owned(),
                title: title.to_owned(),
                source_org: source_org.to_owned(),
                url: url.to_owned(),
                plain_english_note: note.to_owned(),
                key_takeaway: takeaway.to_owned(),
                topic_tag: tag.to_owned(),
                created_at: String::new(),
            },
        )
        .collect()
}

fn quiz(
    id: &str,
    question: &str,
    hint: &str,
    answer: &str,
    citation_keys: &[&str],
) -> PrepQuizQuestion {
    PrepQuizQuestion {
        id: id.to_owned(),
        question: question.to_owned(),
        hint: hint.to_owned(),
        answer: answer.to_owned(),
        citation_keys: citation_keys.iter().map(|key| (*key).to_owned()).collect(),
    }
}

fn starter_modules() -> Vec<PrepStudyModule> {
    vec![
        module(StarterModule {
            id: "mod-ats-plain-english",
            slug: "job-search-ats-plain-english",
            title: "Job Search & ATS Basics in Plain English",
            track: PrepTrack::GeneralCareer,
            difficulty: PrepDifficulty::Beginner,
            summary: "Learn how online job portals read your resume, what voluntary application questions mean, and how to stay organized without feeling overwhelmed.",
            body: "When you apply online, your application usually lands in an Applicant Tracking System (ATS) [cite:ats-keywords]. Rather than a mysterious robot rejecting people at random, an ATS is mostly a searchable folder recruiters use to filter by job requirements.\n\n- Keep your resume clean, single-column, and easy to skim, using the same everyday phrases that appear in the job posting [cite:ats-keywords].\n- Voluntary questions about demographics or veteran status are protected by federal Equal Employment Opportunity guidelines and never hurt your application if you prefer not to answer [cite:eeoc-rights].\n- Before stating a desired wage or salary, check public local pay ranges so you feel grounded and confident [cite:bls-wage].",
            quiz: vec![
                quiz(
                    "q-ats-1",
                    "What does an Applicant Tracking System (ATS) actually do when you submit an online application?",
                    "Think of a digital filing cabinet with a search bar for recruiters.",
                    "An ATS stores applications and lets hiring teams search and filter by clear skills and keywords from the job description [cite:ats-keywords]. Clean formatting and matching truthful keywords help your resume surface quickly.",
                    &["ats-keywords"],
                ),
                quiz(
                    "q-ats-2",
                    "Do you have to answer demographic (EEO) questions on a job application?",
                    "Consider federal applicant protections.",
                    "No—demographic questions are strictly voluntary and separated from hiring decisions under EEOC rules [cite:eeoc-rights]. Choosing 'Prefer not to answer' is completely normal and protected.",
                    &["eeoc-rights"],
                ),
                quiz(
                    "q-ats-3",
                    "How can you prepare a fair answer when an application asks for expected pay?",
                    "There is free U.S. public data broken down by occupation and city.",
                    "Look up the occupation and local wage percentiles using Bureau of Labor Statistics wage data [cite:bls-wage] and career profiles [cite:bls-ooh] to share a realistic range.",
                    &["bls-wage", "bls-ooh"],
                ),
            ],
        }),
        module(StarterModule {
            id: "mod-behavioral-star",
            slug: "behavioral-star-coaching",
            title: "Behavioral Interviews & STAR Method Coaching",
            track: PrepTrack::BehavioralStar,
            difficulty: PrepDifficulty::Beginner,
            summary: "Turn everyday work, school, volunteer, or customer-service moments into clear, memorable 90-second interview stories using the STAR framework.",
            body: "Interviewers ask behavioral questions ('Tell me about a time you handled a tough problem') because past habits show how you work with others [cite:star-method].\n\n- **Situation (15%):** Set the scene in one clear sentence.\n- **Task (15%):** Explain what needed to get done or what was at stake.\n- **Action (50%):** Focus on the specific steps YOU took—communication, checklists, follow-through [cite:star-method].\n- **Result (20%):** Share what improved (faster turnaround, happy customer, fewer mistakes) and what you learned.\n\nEven if you are switching careers, stories from retail, caregiving, volunteering, or school projects count strongly when you highlight transferable skills [cite:onet-skills].",
            quiz: vec![
                quiz(
                    "q-star-1",
                    "Which part of a STAR story should take up the largest share of your answer?",
                    "Hiring managers want to know what YOU personally did.",
                    "The **Action** section should be roughly half your answer—clearly walking through the steps you personally took and why [cite:star-method].",
                    &["star-method"],
                ),
                quiz(
                    "q-star-2",
                    "What if you have never held the exact job title before and feel short on examples?",
                    "Think about skills that carry across different workplaces.",
                    "Use transferable-skill stories from customer service, school, family caregiving, or volunteering—showing reliability, organization, and teamwork [cite:onet-skills] [cite:star-method].",
                    &["onet-skills", "star-method"],
                ),
                quiz(
                    "q-star-3",
                    "How do you wrap up a STAR answer so it leaves a strong final impression?",
                    "Connect your actions to a concrete outcome.",
                    "Finish with a clear **Result**—what changed because of your effort (time saved, issue resolved, smoother handoff) and one brief takeaway you carry forward [cite:star-method].",
                    &["star-method"],
                ),
            ],
        }),
        module(StarterModule {
            id: "mod-transferable-skills",
            slug: "reading-jds-transferable-skills",
            title: "Reading Job Descriptions & Spotting Transferable Skills",
            track: PrepTrack::GeneralCareer,
            difficulty: PrepDifficulty::Beginner,
            summary: "Decode intimidating job postings into must-haves vs. nice-to-haves, and connect your real-life strengths to new career paths.",
            body: "Many people skip great jobs because a posting looks like a long wish list. Most job descriptions mix true day-one requirements with 'nice-to-have' bonuses [cite:bls-ooh].\n\n- Highlight the top 3–5 daily duties and ask: *Where have I done something similar?* Tools like O*NET show how skills such as scheduling, documentation, troubleshooting, and coaching bridge industries [cite:onet-skills].\n- Use plain, specific words on your resume and in HuntOS's Answer Vault so recruiters immediately see the match [cite:ats-keywords].\n- Research typical training paths and growth outlooks before committing time to extra certificates [cite:bls-ooh].",
            quiz: vec![
                quiz(
                    "q-jd-1",
                    "Should you meet 100% of every bullet on a job posting before applying?",
                    "Postings often describe an ideal wish list rather than a minimum floor.",
                    "No—focus on meeting the core day-one duties and clearly explaining how your transferable skills cover the rest [cite:onet-skills] [cite:bls-ooh].",
                    &["onet-skills", "bls-ooh"],
                ),
                quiz(
                    "q-jd-2",
                    "How can someone moving from retail or hospitality prove readiness for an office or operations role?",
                    "Break daily tasks down into universal workplace skills.",
                    "Map your daily duties—handling high-volume schedules, resolving customer escalations, tracking inventory, training new hires—using the exact skill phrasing from the target posting [cite:onet-skills] [cite:ats-keywords].",
                    &["onet-skills", "ats-keywords"],
                ),
                quiz(
                    "q-jd-3",
                    "Where can you verify whether a new career path actually requires a degree vs. on-the-job training?",
                    "Check the U.S. government's free career handbook.",
                    "The BLS Occupational Outlook Handbook lists typical entry-level education, on-the-job training, and growth outlook for hundreds of roles [cite:bls-ooh].",
                    &["bls-ooh"],
                ),
            ],
        }),
        module(StarterModule {
            id: "mod-healthcare-ops",
            slug: "healthcare-operations-readiness",
            title: "Healthcare & Operations Career Readiness",
            track: PrepTrack::HealthcareOps,
            difficulty: PrepDifficulty::Beginner,
            summary: "Master patient privacy (HIPAA), workplace safety checklists (OSHA), and calm communication for clinic, admin, healthcare support, and operations interviews.",
            body: "Healthcare support, clinic coordination, and warehouse/logistics teams rely on trust, accuracy, and safety every single shift.\n\n- **Privacy First (HIPAA):** In any health-adjacent role, protect patient details by sharing only the minimum necessary information with authorized staff and locking screens when stepping away [cite:hhs-hipaa].\n- **Safety & Checklists (OSHA):** Follow standard operating procedures, spot hazards early, and speak up constructively when a process puts teammates or customers at risk [cite:osha-safety].\n- **Calm Escalation:** Pair clear documentation with a respectful STAR story showing how you stayed composed during a busy shift [cite:star-method].",
            quiz: vec![
                quiz(
                    "q-hc-1",
                    "What does the 'minimum necessary' principle mean in a clinic or healthcare office?",
                    "Think about who needs to see a patient's private information.",
                    "Under the HIPAA Privacy Rule, staff should access and share only the smallest amount of patient information needed to complete an authorized task [cite:hhs-hipaa].",
                    &["hhs-hipaa"],
                ),
                quiz(
                    "q-hc-2",
                    "An interviewer asks what you would do if you noticed an unsafe shortcut on a busy shift. What is the strongest answer?",
                    "Combine safety fundamentals with calm teamwork.",
                    "Pause the unsafe step if possible, follow the site's written checklist, and report or escalate the hazard immediately so the team fixes it safely [cite:osha-safety] [cite:star-method].",
                    &["osha-safety", "star-method"],
                ),
                quiz(
                    "q-hc-3",
                    "Why do employers ask about password hygiene and locking workstations in office and healthcare roles?",
                    "Connect everyday habits to privacy and security frameworks.",
                    "Unique passwords, locked screens, and careful verification prevent accidental data leaks and protect both patient privacy [cite:hhs-hipaa] and organizational security [cite:nist-sec].",
                    &["hhs-hipaa", "nist-sec"],
                ),
            ],
        }),
        module(StarterModule {
            id: "mod-gpu-parallel",
            slug: "gpu-parallel-computing-fundamentals",
            title: "GPU & Parallel Computing Fundamentals",
            track: PrepTrack::SystemsEngineering,
            difficulty: PrepDifficulty::Intermediate,
            summary: "Understand GPU execution models, memory hierarchy, coalesced reads, and performance bottlenecks for AI infrastructure and CUDA/systems interviews.",
            body: "Modern GPUs trade single-thread latency for massive throughput across thousands of concurrent threads grouped into warps [cite:cuda-memory].\n\n- **Memory Hierarchy:** Registers and on-chip shared memory are orders of magnitude faster than off-chip global DRAM (HBM/GDDR). Tiling data into shared memory dramatically cuts global memory traffic [cite:cuda-memory].\n- **Coalescing & Occupancy:** Align neighboring threads to read contiguous memory addresses so memory transactions coalesce cleanly, and balance register usage so enough warps stay resident to hide latency [cite:cuda-memory].\n- **Measuring First:** Profile whether a kernel is memory-bandwidth bound or compute bound before micro-optimizing arithmetic.",
            quiz: vec![
                quiz(
                    "q-gpu-1",
                    "Why does tiling a matrix multiplication into shared memory speed up a CUDA kernel so dramatically?",
                    "Compare how many times each element is fetched from global DRAM.",
                    "Shared memory sits on-chip with far higher bandwidth and lower latency than global DRAM; loading a tile once and reusing it across threads eliminates redundant global memory fetches [cite:cuda-memory].",
                    &["cuda-memory"],
                ),
                quiz(
                    "q-gpu-2",
                    "What is memory coalescing on a GPU and why does strided access hurt throughput?",
                    "Think about how threads in a warp issue load instructions together.",
                    "When threads in a warp access consecutive aligned addresses, the hardware combines them into minimal cache-line transactions; strided accesses waste bandwidth fetching unused bytes [cite:cuda-memory].",
                    &["cuda-memory"],
                ),
                quiz(
                    "q-gpu-3",
                    "How do you explain GPU performance optimization clearly to a cross-functional interviewer?",
                    "Pair technical accuracy with a structured story.",
                    "Frame the bottleneck first (compute-bound vs. memory-bound [cite:cuda-memory]) and walk through your profiling evidence, fix, and measured speedup using a crisp STAR arc [cite:star-method].",
                    &["cuda-memory", "star-method"],
                ),
            ],
        }),
        module(StarterModule {
            id: "mod-systems-memory-safety",
            slug: "systems-memory-safety-concepts",
            title: "Systems & Memory Safety Concepts",
            track: PrepTrack::SystemsEngineering,
            difficulty: PrepDifficulty::Intermediate,
            summary: "Explain ownership, borrowing, fearless concurrency, HTTP API boundaries, and fail-closed security clearly in systems and backend interviews.",
            body: "Reliable systems software eliminates entire classes of bugs at compile time and enforces clean boundaries at runtime.\n\n- **Ownership & Borrowing:** Rust ensures every heap allocation has a single clear owner and enforces aliasing XOR mutability at compile time, stopping use-after-free and double-free bugs without garbage-collection pauses [cite:rust-ownership].\n- **Concurrency Safety:** `Send` and `Sync` make thread-safety contracts compiler-checked so data races cannot slip silently into production [cite:rust-concurrency].\n- **Web & Security Boundaries:** Pair predictable HTTP status codes [cite:mdn-http] with fail-closed security validation and accessible interfaces [cite:nist-sec] [cite:mdn-a11y].",
            quiz: vec![
                quiz(
                    "q-sys-1",
                    "How does Rust prevent use-after-free and dangling pointer bugs without a garbage collector?",
                    "Think about compile-time ownership and lifetime checks.",
                    "The borrow checker verifies at compile time that references never outlive their owner and that mutable access is exclusive, freeing resources deterministically when owners go out of scope [cite:rust-ownership].",
                    &["rust-ownership"],
                ),
                quiz(
                    "q-sys-2",
                    "What is the practical difference between the `Send` and `Sync` marker traits in Rust?",
                    "Moving ownership to another thread vs. sharing references across threads.",
                    "`Send` means ownership of a value can safely move to another thread; `Sync` means an immutable reference (`&T`) can safely be shared across threads simultaneously [cite:rust-concurrency].",
                    &["rust-concurrency"],
                ),
                quiz(
                    "q-sys-3",
                    "Why should a local-first web API return clear 4xx vs. 5xx HTTP status codes and fail closed on invalid input?",
                    "Connect API contracts to reliability and security.",
                    "Distinguishing client validation errors (4xx) from server faults (5xx) keeps clients predictable [cite:mdn-http], while failing closed prevents malformed inputs from bypassing security invariants [cite:nist-sec].",
                    &["mdn-http", "nist-sec"],
                ),
            ],
        }),
    ]
}

struct StarterModule<'a> {
    id: &'a str,
    slug: &'a str,
    title: &'a str,
    track: PrepTrack,
    difficulty: PrepDifficulty,
    summary: &'a str,
    body: &'a str,
    quiz: Vec<PrepQuizQuestion>,
}

fn module(spec: StarterModule<'_>) -> PrepStudyModule {
    let StarterModule {
        id,
        slug,
        title,
        track,
        difficulty,
        summary,
        body,
        quiz,
    } = spec;
    PrepStudyModule {
        id: id.to_owned(),
        slug: slug.to_owned(),
        title: title.to_owned(),
        track,
        difficulty,
        plain_english_summary: summary.to_owned(),
        body_markdown: body.to_owned(),
        quiz,
        mastery_pct: 0,
        completed_questions: Vec::new(),
        linked_application_id: None,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_citation(key: &str, title: &str) -> PrepCitation {
        PrepCitation {
            id: format!("cite-{key}"),
            cite_key: key.to_owned(),
            title: title.to_owned(),
            source_org: "Example Org".to_owned(),
            url: "https://example.test/cite".to_owned(),
            plain_english_note: "A verified note.".to_owned(),
            key_takeaway: "Keep it honest.".to_owned(),
            topic_tag: "job_search".to_owned(),
            created_at: String::new(),
        }
    }

    fn sample_module(id: &str, title: &str, body: &str) -> PrepStudyModule {
        module(StarterModule {
            id,
            slug: id,
            title,
            track: PrepTrack::GeneralCareer,
            difficulty: PrepDifficulty::Beginner,
            summary: "A short summary.",
            body,
            quiz: vec![quiz(
                "q-1",
                "What should you check first?",
                "Look at the posting.",
                "Check the posting language.",
                &[],
            )],
        })
    }

    #[test]
    fn test_module_with_and_without_citation() {
        let cited = sample_module(
            "mod-cited",
            "ATS Basics",
            "Applications land in an ATS [cite:ats-keywords].",
        );
        let plain = sample_module(
            "mod-plain",
            "Uncited Notes",
            "Keep the resume clean and easy to skim.",
        );
        let mut citations = BTreeMap::new();
        citations.insert(
            "ats-keywords".to_owned(),
            sample_citation("ats-keywords", "Resumes & Applicant Tracking Systems"),
        );

        let cited_blocks = parse_cited_markdown(&cited.body_markdown, &citations);
        assert!(cited_blocks.iter().any(|block| match block {
            CitedBlock::Paragraph(tokens) | CitedBlock::ListItem(tokens) => tokens.iter().any(|token| {
                matches!(
                    token,
                    CitedToken::CitationPill { key, citation, .. }
                        if key == "ats-keywords" && citation.title == "Resumes & Applicant Tracking Systems"
                )
            }),
        }));
        assert_eq!(first_citation_key(&cited).as_deref(), Some("ats-keywords"));
        assert_eq!(
            source_citation_label(&cited, &citations).as_deref(),
            Some("[cite:ats-keywords] · Example Org")
        );

        let plain_blocks = parse_cited_markdown(&plain.body_markdown, &citations);
        assert!(plain_blocks.iter().all(|block| match block {
            CitedBlock::Paragraph(tokens) | CitedBlock::ListItem(tokens) =>
                tokens.iter().all(|token| {
                    !matches!(
                        token,
                        CitedToken::CitationPill { .. } | CitedToken::MissingCitation(_)
                    )
                }),
        }));
        assert_eq!(first_citation_key(&plain), None);
        assert_eq!(source_citation_label(&plain, &citations), None);
        assert_eq!(plain.title, "Uncited Notes");
        assert_eq!(cited.track.label(), "General Career");

        let missing = sample_module(
            "mod-missing",
            "Missing Source",
            "This claim cites a key that is not in the glossary [cite:not-a-real-source].",
        );
        assert_eq!(
            source_citation_label(&missing, &citations).as_deref(),
            Some("[missing citation: not-a-real-source]")
        );
    }

    #[test]
    fn test_missing_citation_fallback() {
        let citations = BTreeMap::new();
        let blocks = parse_cited_markdown(
            "This claim has no glossary entry [cite:not-a-real-source].",
            &citations,
        );
        let missing = blocks.iter().find_map(|block| match block {
            CitedBlock::Paragraph(tokens) | CitedBlock::ListItem(tokens) => {
                tokens.iter().find_map(|token| match token {
                    CitedToken::MissingCitation(key) => Some(key.clone()),
                    _ => None,
                })
            }
        });
        assert_eq!(missing.as_deref(), Some("not-a-real-source"));
        assert_eq!(
            missing_citation_label("not-a-real-source"),
            "[missing citation: not-a-real-source]"
        );
    }

    #[test]
    fn test_decode_host_studio_json() {
        let body = json!({
            "modules": [{
                "id": "mod-ats-plain-english",
                "slug": "job-search-ats-plain-english",
                "title": "Job Search & ATS Basics in Plain English",
                "track": "general_career",
                "difficulty": "beginner",
                "plain_english_summary": "Learn how portals read a resume.",
                "body_markdown": "Applications land in an ATS [cite:ats-keywords].",
                "quiz": [{
                    "id": "q-ats-1",
                    "question": "What does an ATS do?",
                    "hint": "Think of a filing cabinet.",
                    "answer": "It stores applications [cite:ats-keywords].",
                    "citation_keys": ["ats-keywords"]
                }],
                "mastery_pct": 0,
                "completed_questions": []
            }],
            "citations": [{
                "id": "cite-ats-keywords",
                "cite_key": "ats-keywords",
                "title": "Resumes & Applicant Tracking Systems",
                "source_org": "U.S. DOL CareerOneStop",
                "url": "https://www.careeronestop.org/JobSearch/Resumes/resumes.aspx",
                "plain_english_note": "An ATS organizes resumes.",
                "key_takeaway": "Mirror the posting honestly.",
                "topic_tag": "job_search",
                "created_at": "2026-01-01T00:00:00Z"
            }],
            "summary": {
                "total_modules": 1,
                "completed_modules": 0,
                "average_mastery_pct": 0,
                "total_citations": 1
            }
        });
        let loaded = decode_prep_studio(&body).expect("host studio json");
        assert_eq!(loaded.modules.len(), 1);
        assert_eq!(
            loaded.modules[0].title,
            "Job Search & ATS Basics in Plain English"
        );
        assert_eq!(loaded.modules[0].track, PrepTrack::GeneralCareer);
        assert!(loaded.citations_by_key.contains_key("ats-keywords"));
        assert_eq!(
            loaded.citations_by_key["ats-keywords"].source_org,
            "U.S. DOL CareerOneStop"
        );
    }

    #[test]
    fn test_markdown_export() {
        let entry = PrepPackEntry {
            opportunity_id: "opp-1".to_owned(),
            company: "Northwind".to_owned(),
            role: "Coordinator".to_owned(),
            resume: "resume.pdf".to_owned(),
            track: "ops".to_owned(),
            generated_at: "2026-01-01T00:00:00Z".to_owned(),
            markdown: String::new(),
            jd_summary: "Coordinate the front desk.".to_owned(),
            company_brief: "A clinic network.".to_owned(),
            prep_topics: vec!["HIPAA".to_owned()],
        };
        let markdown = format_prep_pack_markdown(&entry);
        assert!(markdown.contains("# Interview Prep Pack — Northwind (Coordinator)"));
        assert!(markdown.contains("resume.pdf"));
        assert!(markdown.contains("## Role Summary"));
        assert!(markdown.contains("HIPAA"));
        assert_eq!(prep_pack_filename(&entry), "huntos-prep-opp-1.md");

        let host = PrepPackEntry {
            markdown: "# Host pack\n".to_owned(),
            ..entry
        };
        assert_eq!(format_prep_pack_markdown(&host), "# Host pack\n");
    }

    #[test]
    fn starter_catalog_has_cited_and_plain_paths() {
        let studio = starter_studio();
        assert_eq!(studio.citations.len(), 14);
        assert_eq!(studio.modules.len(), 6);
        let cited = studio
            .modules
            .iter()
            .find(|module| module.id == "mod-ats-plain-english")
            .expect("ats module");
        assert!(first_citation_key(cited).is_some());
        let blocks = parse_cited_markdown(&cited.body_markdown, &studio.citations_by_key);
        assert!(blocks.iter().any(|block| match block {
            CitedBlock::Paragraph(tokens) | CitedBlock::ListItem(tokens) => {
                tokens
                    .iter()
                    .any(|token| matches!(token, CitedToken::CitationPill { .. }))
            }
        }));
    }
}
