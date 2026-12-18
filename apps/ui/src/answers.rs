//! Pure Answer Vault model: filtering, sorting, drafts, and swarm copy.
//!
//! Candidate answers are local-only SQLite rows. This module never stores
//! them; it only decides what the view renders and what a write should send.
//! The static Pages snapshot does not include answers, so a snapshot host
//! stays locked rather than rendering an empty vault as if it were loaded.

use hunt_api::{
    AnswerCategory, AnswerListResponse, AnswerStatus, AnswerUpdate, CandidateAnswer,
    NewCandidateAnswer,
};

/// Local-only notice the server returns with every answer list.
pub const STORAGE_NOTICE: &str =
    "Local-only SQLite + encrypted Vault — never exported to public GitHub Pages";

/// Notice shown when the dashboard has no live host.
pub const SNAPSHOT_NOTICE: &str =
    "Answer Vault is local-only. A static Pages snapshot does not include candidate answers, and writes need a live host.";

/// Categories the create and edit forms offer, in display order.
pub const CATEGORIES: [AnswerCategory; 7] = [
    AnswerCategory::Engineering,
    AnswerCategory::Compliance,
    AnswerCategory::Compensation,
    AnswerCategory::Relocation,
    AnswerCategory::Accreditation,
    AnswerCategory::Motivation,
    AnswerCategory::Custom,
];

/// Statuses the filters and forms offer, in the vault's sort order.
pub const STATUSES: [AnswerStatus; 3] = [
    AnswerStatus::NeedsInput,
    AnswerStatus::Verified,
    AnswerStatus::SkipAlways,
];

/// Toolbar filters. `None` means every category or status.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnswerControls {
    pub search: String,
    pub category: Option<AnswerCategory>,
    pub status: Option<AnswerStatus>,
}

impl AnswerControls {
    pub fn set_search(&mut self, search: String) {
        self.search = search;
    }

    pub fn set_category(&mut self, category: Option<AnswerCategory>) {
        self.category = category;
    }

    /// Clicking the active status pill clears the filter.
    pub fn toggle_status(&mut self, status: Option<AnswerStatus>) {
        self.status = if self.status == status { None } else { status };
    }

    pub fn has_filters(&self) -> bool {
        !self.search.trim().is_empty() || self.category.is_some() || self.status.is_some()
    }
}

/// Counts for the summary strip. They describe the whole vault, not the filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnswerCounts {
    pub total: usize,
    pub verified: usize,
    pub needs_input: usize,
    pub skip_always: usize,
}

impl AnswerCounts {
    pub fn from_response(response: &AnswerListResponse) -> Self {
        Self {
            total: response.summary.total,
            verified: response.summary.verified,
            needs_input: response.summary.needs_input,
            skip_always: response.summary.skip_always,
        }
    }
}

/// One card the vault renders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerCard {
    pub id: String,
    pub category: AnswerCategory,
    pub pattern: String,
    pub answer_text: String,
    pub status: AnswerStatus,
    pub notes: String,
    pub hit_count: u32,
    pub updated_at: String,
}

impl AnswerCard {
    fn from_answer(answer: &CandidateAnswer) -> Self {
        Self {
            id: answer.id.clone(),
            category: answer.category,
            pattern: answer.question_pattern.clone(),
            answer_text: answer.answer_text.clone(),
            status: answer.status,
            notes: answer.notes.clone(),
            hit_count: answer.hit_count,
            updated_at: answer.updated_at.clone(),
        }
    }
}

/// Filtered, sorted cards plus the unfiltered summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerPage {
    pub cards: Vec<AnswerCard>,
    pub counts: AnswerCounts,
    pub storage_notice: String,
    pub has_filters: bool,
}

/// Applies the toolbar to one list response.
///
/// Status ranks `needs_input`, then `verified`, then `skip_always`. Ties break
/// on hit count descending, then the question pattern ascending.
pub fn answer_page(response: &AnswerListResponse, controls: &AnswerControls) -> AnswerPage {
    let query = controls.search.trim().to_ascii_lowercase();
    let mut cards: Vec<AnswerCard> = response
        .answers
        .iter()
        .filter(|answer| {
            controls
                .category
                .is_none_or(|category| answer.category == category)
        })
        .filter(|answer| controls.status.is_none_or(|status| answer.status == status))
        .filter(|answer| query.is_empty() || search_blob(answer).contains(&query))
        .map(AnswerCard::from_answer)
        .collect();
    cards.sort_by(|left, right| {
        status_rank(left.status)
            .cmp(&status_rank(right.status))
            .then_with(|| right.hit_count.cmp(&left.hit_count))
            .then_with(|| left.pattern.cmp(&right.pattern))
    });
    AnswerPage {
        cards,
        counts: AnswerCounts::from_response(response),
        storage_notice: response.storage_notice.clone(),
        has_filters: controls.has_filters(),
    }
}

fn search_blob(answer: &CandidateAnswer) -> String {
    [
        answer.id.as_str(),
        answer.category.as_str(),
        answer.question_pattern.as_str(),
        answer.answer_text.as_str(),
        answer.notes.as_str(),
    ]
    .join(" ")
    .to_ascii_lowercase()
}

fn status_rank(status: AnswerStatus) -> u8 {
    match status {
        AnswerStatus::NeedsInput => 0,
        AnswerStatus::Verified => 1,
        AnswerStatus::SkipAlways => 2,
    }
}

/// A create or edit form. The view keeps this when the server rejects it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerDraft {
    pub pattern: String,
    pub category: AnswerCategory,
    pub status: AnswerStatus,
    pub answer_text: String,
    pub notes: String,
    /// True once the operator picks a status, so typing no longer overrides it.
    pub status_touched: bool,
}

impl Default for AnswerDraft {
    fn default() -> Self {
        Self {
            pattern: String::new(),
            category: AnswerCategory::Custom,
            status: AnswerStatus::NeedsInput,
            answer_text: String::new(),
            notes: String::new(),
            status_touched: false,
        }
    }
}

impl AnswerDraft {
    pub fn from_card(card: &AnswerCard) -> Self {
        Self {
            pattern: card.pattern.clone(),
            category: card.category,
            status: card.status,
            answer_text: card.answer_text.clone(),
            notes: card.notes.clone(),
            status_touched: false,
        }
    }

    pub fn set_pattern(&mut self, pattern: String) {
        self.pattern = pattern;
    }

    pub fn set_category(&mut self, category: AnswerCategory) {
        self.category = category;
    }

    pub fn set_status(&mut self, status: AnswerStatus) {
        self.status = status;
        self.status_touched = true;
    }

    pub fn set_notes(&mut self, notes: String) {
        self.notes = notes;
    }

    /// Typing into an untouched Needs Input draft promotes it to Verified.
    pub fn set_answer_text(&mut self, answer_text: String) {
        if !self.status_touched
            && self.status == AnswerStatus::NeedsInput
            && !answer_text.trim().is_empty()
        {
            self.status = AnswerStatus::Verified;
        }
        self.answer_text = answer_text;
    }
}

/// Why a draft cannot be sent. The form stays on screen either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftBlock {
    /// The question pattern is empty.
    MissingPattern,
    /// Verified answers need text.
    MissingVerifiedText,
}

/// Client-side check matching the server's required fields.
pub fn validate_draft(draft: &AnswerDraft) -> Result<(), DraftBlock> {
    if draft.pattern.trim().is_empty() {
        return Err(DraftBlock::MissingPattern);
    }
    if draft.status == AnswerStatus::Verified && draft.answer_text.trim().is_empty() {
        return Err(DraftBlock::MissingVerifiedText);
    }
    Ok(())
}

impl DraftBlock {
    pub fn message(self) -> &'static str {
        match self {
            Self::MissingPattern => "Question pattern is required.",
            Self::MissingVerifiedText => "Status \"Verified\" requires non-empty answer text.",
        }
    }
}

/// Body for `POST /api/answers`.
pub fn new_answer(draft: &AnswerDraft) -> NewCandidateAnswer {
    NewCandidateAnswer {
        id: None,
        question_pattern: draft.pattern.trim().to_owned(),
        category: Some(draft.category),
        status: Some(draft.status),
        answer_text: Some(draft.answer_text.clone()),
        notes: Some(draft.notes.trim().to_owned()),
        hit_count: None,
    }
}

/// Body for `PATCH /api/answers/{id}`. An emptied pattern keeps the saved one.
pub fn answer_update(draft: &AnswerDraft, saved_pattern: &str) -> AnswerUpdate {
    let pattern = draft.pattern.trim();
    AnswerUpdate {
        category: Some(draft.category),
        question_pattern: Some(if pattern.is_empty() {
            saved_pattern.to_owned()
        } else {
            pattern.to_owned()
        }),
        answer_text: Some(draft.answer_text.clone()),
        status: Some(draft.status),
        notes: Some(draft.notes.trim().to_owned()),
        hit_count: None,
    }
}

/// What a rejected write leaves behind: the same draft and the server message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedWrite {
    pub draft: AnswerDraft,
    pub message: String,
}

/// Keeps the operator's input when the server refuses a write.
pub fn retain_rejected(draft: &AnswerDraft, message: impl Into<String>) -> RejectedWrite {
    RejectedWrite {
        draft: draft.clone(),
        message: message.into(),
    }
}

/// Markdown of every verified answer that has text, grouped by category.
///
/// Returns `None` when there is nothing to copy. Categories follow
/// [`CATEGORIES`] order, and answers inside a category keep vault sort order.
pub fn verified_swarm_markdown(answers: &[CandidateAnswer]) -> Option<String> {
    let verified: Vec<&CandidateAnswer> = answers
        .iter()
        .filter(|answer| {
            answer.status == AnswerStatus::Verified && !answer.answer_text.trim().is_empty()
        })
        .collect();
    if verified.is_empty() {
        return None;
    }
    let mut lines = vec![
        "# Verified Candidate Answers (Local-Only Swarm Context)".to_owned(),
        String::new(),
        "Use ONLY these verified answers verbatim or adapted faithfully. Pause on any question not covered below.".to_owned(),
        String::new(),
    ];
    for category in CATEGORIES {
        let items: Vec<&&CandidateAnswer> = verified
            .iter()
            .filter(|answer| answer.category == category)
            .collect();
        if items.is_empty() {
            continue;
        }
        lines.push(format!("## {}", category_label(category)));
        lines.push(String::new());
        for item in items {
            lines.push(format!("- **{}** ({})", item.question_pattern, item.id));
            lines.push(format!("  - Answer: {}", item.answer_text));
            if !item.notes.trim().is_empty() {
                lines.push(format!("  - Notes: {}", item.notes));
            }
        }
        lines.push(String::new());
    }
    Some(lines.join("\n"))
}

pub fn category_label(category: AnswerCategory) -> &'static str {
    match category {
        AnswerCategory::Engineering => "Engineering",
        AnswerCategory::Compliance => "Compliance",
        AnswerCategory::Compensation => "Compensation",
        AnswerCategory::Relocation => "Relocation",
        AnswerCategory::Accreditation => "Accreditation",
        AnswerCategory::Motivation => "Motivation",
        AnswerCategory::Custom => "Custom",
    }
}

pub fn status_label(status: AnswerStatus) -> &'static str {
    match status {
        AnswerStatus::Verified => "Verified",
        AnswerStatus::NeedsInput => "Needs Input",
        AnswerStatus::SkipAlways => "Skip Always",
    }
}

/// CSS slug for the card border and status badge.
pub fn status_class(status: AnswerStatus) -> &'static str {
    status.as_str()
}

/// Badge class. Reuses the stylesheet's policy colors: allowed for verified,
/// lock for needs input, and already-tracked for skip always.
pub fn status_badge_class(status: AnswerStatus) -> &'static str {
    match status {
        AnswerStatus::Verified => "policy-badge policy-allowed",
        AnswerStatus::NeedsInput => "policy-badge policy-blocked_recruiter_lock",
        AnswerStatus::SkipAlways => "policy-badge policy-already_tracked",
    }
}

/// Subtitle under the card head.
pub fn subtitle(page: Option<&AnswerPage>, read_only: bool) -> String {
    if read_only {
        return "Local-only answers stay on the host that recorded them.".to_owned();
    }
    match page {
        None => "Loading the answer vault…".to_owned(),
        Some(page) => {
            let noun = if page.cards.len() == 1 {
                "answer"
            } else {
                "answers"
            };
            if page.has_filters {
                format!(
                    "Showing {} {noun} of {} in the local vault.",
                    page.cards.len(),
                    page.counts.total
                )
            } else {
                format!("{} reusable {noun} in the local vault.", page.counts.total)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hunt_api::AnswerSummary;

    fn answer(
        id: &str,
        category: AnswerCategory,
        pattern: &str,
        text: &str,
        status: AnswerStatus,
        notes: &str,
        hits: u32,
    ) -> CandidateAnswer {
        CandidateAnswer {
            id: id.to_owned(),
            category,
            question_pattern: pattern.to_owned(),
            answer_text: text.to_owned(),
            status,
            notes: notes.to_owned(),
            hit_count: hits,
            updated_at: "2026-01-01T00:00:00Z".to_owned(),
        }
    }

    fn response(answers: Vec<CandidateAnswer>) -> AnswerListResponse {
        let summary = AnswerSummary {
            total: answers.len(),
            verified: answers
                .iter()
                .filter(|a| a.status == AnswerStatus::Verified)
                .count(),
            needs_input: answers
                .iter()
                .filter(|a| a.status == AnswerStatus::NeedsInput)
                .count(),
            skip_always: answers
                .iter()
                .filter(|a| a.status == AnswerStatus::SkipAlways)
                .count(),
        };
        AnswerListResponse {
            answers,
            summary,
            storage_notice: STORAGE_NOTICE.to_owned(),
        }
    }

    fn sample() -> AnswerListResponse {
        response(vec![
            answer(
                "visa",
                AnswerCategory::Compliance,
                "Are you authorized to work?",
                "Yes.",
                AnswerStatus::Verified,
                "Do not elaborate.",
                4,
            ),
            answer(
                "salary",
                AnswerCategory::Compensation,
                "What are your salary expectations?",
                "",
                AnswerStatus::NeedsInput,
                "Ask the range first.",
                9,
            ),
            answer(
                "stack",
                AnswerCategory::Engineering,
                "Which languages do you use?",
                "Rust.",
                AnswerStatus::Verified,
                "",
                2,
            ),
            answer(
                "sponsor",
                AnswerCategory::Compliance,
                "Do you need sponsorship?",
                "",
                AnswerStatus::SkipAlways,
                "Never answer this one.",
                7,
            ),
        ])
    }

    #[test]
    fn filters_by_category_status_and_search_across_pattern_text_notes_and_id() {
        let listed = sample();
        let controls = AnswerControls {
            search: "VISA".to_owned(),
            category: Some(AnswerCategory::Compliance),
            status: Some(AnswerStatus::Verified),
        };
        let page = answer_page(&listed, &controls);
        assert_eq!(page.cards.len(), 1);
        assert_eq!(page.cards[0].id, "visa");
        // The strip counts the whole vault, not the filtered page.
        assert_eq!(page.counts.total, 4);
        assert_eq!(page.counts.verified, 2);
        assert_eq!(page.counts.needs_input, 1);
        assert!(page.has_filters);

        let by_notes = AnswerControls {
            search: "range first".to_owned(),
            ..AnswerControls::default()
        };
        assert_eq!(
            answer_page(&listed, &by_notes).cards[0].id,
            "salary",
            "search covers notes"
        );
        let by_text = AnswerControls {
            search: "rust".to_owned(),
            ..AnswerControls::default()
        };
        assert_eq!(answer_page(&listed, &by_text).cards[0].id, "stack");
        let by_id = AnswerControls {
            search: "sponsor".to_owned(),
            ..AnswerControls::default()
        };
        assert_eq!(answer_page(&listed, &by_id).cards[0].id, "sponsor");
        let missed = AnswerControls {
            search: "relocation".to_owned(),
            category: Some(AnswerCategory::Relocation),
            status: None,
        };
        assert!(answer_page(&listed, &missed).cards.is_empty());
    }

    #[test]
    fn sorts_needs_input_ahead_of_verified_then_by_hits_and_pattern() {
        let listed = response(vec![
            answer(
                "b",
                AnswerCategory::Custom,
                "Bravo",
                "x",
                AnswerStatus::Verified,
                "",
                3,
            ),
            answer(
                "a",
                AnswerCategory::Custom,
                "Alpha",
                "",
                AnswerStatus::NeedsInput,
                "",
                1,
            ),
            answer(
                "c",
                AnswerCategory::Custom,
                "Charlie",
                "",
                AnswerStatus::SkipAlways,
                "",
                99,
            ),
            answer(
                "d",
                AnswerCategory::Custom,
                "Delta",
                "y",
                AnswerStatus::Verified,
                "",
                8,
            ),
            answer(
                "e",
                AnswerCategory::Custom,
                "Echo",
                "z",
                AnswerStatus::Verified,
                "",
                8,
            ),
        ]);
        let page = answer_page(&listed, &AnswerControls::default());
        let ids: Vec<&str> = page.cards.iter().map(|card| card.id.as_str()).collect();
        assert_eq!(ids, ["a", "d", "e", "b", "c"]);
    }

    #[test]
    fn status_pill_toggles_off_when_clicked_again() {
        let mut controls = AnswerControls::default();
        controls.toggle_status(Some(AnswerStatus::NeedsInput));
        assert_eq!(controls.status, Some(AnswerStatus::NeedsInput));
        controls.toggle_status(Some(AnswerStatus::NeedsInput));
        assert_eq!(controls.status, None);
        controls.toggle_status(None);
        assert_eq!(controls.status, None);
    }

    #[test]
    fn typing_promotes_an_untouched_needs_input_draft_and_stops_once_touched() {
        let mut draft = AnswerDraft::default();
        draft.set_answer_text("  ".to_owned());
        assert_eq!(draft.status, AnswerStatus::NeedsInput);
        draft.set_answer_text("Yes.".to_owned());
        assert_eq!(draft.status, AnswerStatus::Verified);

        let mut touched = AnswerDraft::from_card(&AnswerCard {
            id: "q".to_owned(),
            category: AnswerCategory::Custom,
            pattern: "Question?".to_owned(),
            answer_text: String::new(),
            status: AnswerStatus::NeedsInput,
            notes: String::new(),
            hit_count: 0,
            updated_at: String::new(),
        });
        touched.set_status(AnswerStatus::SkipAlways);
        touched.set_answer_text("Still skipping.".to_owned());
        assert_eq!(touched.status, AnswerStatus::SkipAlways);
    }

    #[test]
    fn drafts_refuse_an_empty_pattern_or_a_verified_answer_without_text() {
        let mut draft = AnswerDraft::default();
        assert_eq!(validate_draft(&draft), Err(DraftBlock::MissingPattern));
        draft.set_pattern("  ".to_owned());
        assert_eq!(validate_draft(&draft), Err(DraftBlock::MissingPattern));
        draft.set_pattern("Authorized?".to_owned());
        assert_eq!(validate_draft(&draft), Ok(()));
        draft.set_status(AnswerStatus::Verified);
        draft.set_answer_text("   ".to_owned());
        assert_eq!(validate_draft(&draft), Err(DraftBlock::MissingVerifiedText));
        draft.set_answer_text("Yes.".to_owned());
        assert_eq!(validate_draft(&draft), Ok(()));
    }

    #[test]
    fn a_rejected_write_keeps_the_draft_and_the_server_message() {
        let mut draft = AnswerDraft::default();
        draft.set_pattern("Phone number?".to_owned());
        draft.set_answer_text("555-0100".to_owned());
        draft.set_notes("personal".to_owned());
        let kept = retain_rejected(&draft, "zero-PII: phone number");
        assert_eq!(kept.draft, draft);
        assert_eq!(kept.message, "zero-PII: phone number");
        assert_eq!(kept.draft.answer_text, "555-0100");
    }

    #[test]
    fn create_and_update_bodies_trim_and_keep_a_blank_edit_pattern() {
        let mut draft = AnswerDraft::default();
        draft.set_pattern("  Work authorization?  ".to_owned());
        draft.set_category(AnswerCategory::Compliance);
        draft.set_answer_text("Yes.".to_owned());
        draft.set_notes("  keep short  ".to_owned());
        let created = new_answer(&draft);
        assert_eq!(created.question_pattern, "Work authorization?");
        assert_eq!(created.category, Some(AnswerCategory::Compliance));
        assert_eq!(created.status, Some(AnswerStatus::Verified));
        assert_eq!(created.notes.as_deref(), Some("keep short"));
        assert!(created.id.is_none());

        draft.set_pattern("   ".to_owned());
        let updated = answer_update(&draft, "Saved pattern");
        assert_eq!(updated.question_pattern.as_deref(), Some("Saved pattern"));
    }

    #[test]
    fn swarm_markdown_groups_verified_answers_and_skips_empty_ones() {
        let listed = sample();
        let markdown = verified_swarm_markdown(&listed.answers).expect("verified");
        assert!(markdown.starts_with("# Verified Candidate Answers"));
        let engineering = markdown.find("## Engineering").expect("engineering");
        let compliance = markdown.find("## Compliance").expect("compliance");
        assert!(engineering < compliance, "categories follow display order");
        assert!(markdown.contains("- **Are you authorized to work?** (visa)"));
        assert!(markdown.contains("  - Answer: Yes."));
        assert!(markdown.contains("  - Notes: Do not elaborate."));
        assert!(markdown.contains("- **Which languages do you use?** (stack)"));
        assert!(
            !markdown.contains("salary"),
            "needs input is not swarm context"
        );
        assert!(!markdown.contains("sponsorship"), "skip always is omitted");

        let empty = response(vec![answer(
            "blank",
            AnswerCategory::Custom,
            "Blank?",
            "   ",
            AnswerStatus::Verified,
            "",
            1,
        )]);
        assert!(verified_swarm_markdown(&empty.answers).is_none());
    }

    #[test]
    fn subtitle_distinguishes_a_locked_snapshot_from_a_filtered_vault() {
        assert_eq!(
            subtitle(None, true),
            "Local-only answers stay on the host that recorded them."
        );
        assert_eq!(subtitle(None, false), "Loading the answer vault…");
        let page = answer_page(&sample(), &AnswerControls::default());
        assert_eq!(
            subtitle(Some(&page), false),
            "4 reusable answers in the local vault."
        );
        let filtered = answer_page(
            &sample(),
            &AnswerControls {
                search: String::new(),
                category: Some(AnswerCategory::Compliance),
                status: None,
            },
        );
        assert_eq!(
            subtitle(Some(&filtered), false),
            "Showing 2 answers of 4 in the local vault."
        );
    }
}
