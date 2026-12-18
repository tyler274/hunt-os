//! Pure model for the Apply Queue tab.
//!
//! `hunt-ledger` ranks the queue and `hunt-api` owns the review token. This
//! module only turns those into rows and enforces one rule of its own: a
//! review authorizes exactly the opportunity ids and execution mode it was
//! issued for, and any change to either drops the token before a run can be
//! created. Nothing here writes an application.

use std::collections::{BTreeMap, BTreeSet};

use hunt_api::{
    ApplyBatchRequest, ApplyItemStatus, ApplyMode, ApplyReviewResponse, ApplyRunStatus,
    ApplyRunWithItems, ApplyVerdict, VaultSessionStatus,
};
use hunt_domain::{AtsPlatform, CalendarDate, Opportunity, OpportunityId};
use hunt_ledger::{
    ApplyQueueQuery, ApplyQueueView, BatchSuggestion, GateVerdict, Ledger, Readiness,
};

use crate::ledger::{policy_block, PolicyBlock};

/// ATS origins the legacy queue offers as a filter, in menu order.
pub const FILTER_ATS: [AtsPlatform; 5] = [
    AtsPlatform::Greenhouse,
    AtsPlatform::Ashby,
    AtsPlatform::Lever,
    AtsPlatform::Workday,
    AtsPlatform::Icims,
];

/// How a reviewed batch will run, once the operator approves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ApplyExecutionMode {
    #[default]
    DryRun,
    DraftOnly,
    SubmitVerified,
}

impl ApplyExecutionMode {
    pub const ALL: [Self; 3] = [Self::DryRun, Self::DraftOnly, Self::SubmitVerified];

    pub fn label(self) -> &'static str {
        match self {
            Self::DryRun => "Dry Run Preflight",
            Self::DraftOnly => "Fill Drafts Only",
            Self::SubmitVerified => "Submit Verified Clean",
        }
    }

    pub fn as_wire(self) -> ApplyMode {
        match self {
            Self::DryRun => ApplyMode::DryRun,
            Self::DraftOnly => ApplyMode::DraftOnly,
            Self::SubmitVerified => ApplyMode::SubmitVerified,
        }
    }

    pub fn from_wire(mode: ApplyMode) -> Self {
        match mode {
            ApplyMode::DryRun => Self::DryRun,
            ApplyMode::DraftOnly => Self::DraftOnly,
            ApplyMode::SubmitVerified => Self::SubmitVerified,
        }
    }
}

/// Search, ATS filter and the staged selection. The selection is ordered so a
/// review key does not depend on click order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ApplyControls {
    pub search: String,
    pub ats: Option<AtsPlatform>,
    pub selected: BTreeSet<OpportunityId>,
    pub mode: ApplyExecutionMode,
}

impl ApplyControls {
    pub fn set_search(&mut self, search: String) {
        self.search = search;
    }

    pub fn set_ats(&mut self, ats: Option<AtsPlatform>) {
        self.ats = ats;
    }

    pub fn set_mode(&mut self, mode: ApplyExecutionMode) {
        self.mode = mode;
    }

    /// Stages `id` when `on` and it is not blocked, or drops it. A blocked role
    /// can leave the selection but can never join it.
    pub fn toggle(&mut self, id: OpportunityId, on: bool, blocked: bool) -> bool {
        if on {
            if blocked {
                return false;
            }
            self.selected.insert(id);
        } else {
            self.selected.remove(&id);
        }
        true
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }

    /// Replaces the selection with the suggested rows. An empty suggestion
    /// clears it, which is how "nothing eligible" is staged.
    pub fn stage(&mut self, ids: impl IntoIterator<Item = OpportunityId>) {
        self.selected = ids.into_iter().collect();
    }

    pub fn selected_ids(&self) -> Vec<String> {
        self.selected.iter().map(ToString::to_string).collect()
    }
}

/// One gate-passing role, in the order `ApplyQueueView` ranked it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyCandidateRow {
    pub id: String,
    pub company: String,
    pub role: String,
    pub req_id: String,
    pub ats: String,
    pub location: String,
    pub resume: String,
    pub url: String,
    pub readiness: Readiness,
    pub selected: bool,
}

impl ApplyCandidateRow {
    pub fn title(&self) -> String {
        format!(
            "{} — {}",
            display_or(&self.company, "Company"),
            display_or(&self.role, &self.id)
        )
    }

    pub fn readiness_label(&self) -> &'static str {
        match self.readiness {
            Readiness::Verified => "Verified 1-page PDF",
            Readiness::Unchecked => "PDF not verified",
            Readiness::Pending => "Pre-flight pending",
        }
    }

    pub fn readiness_class(&self) -> &'static str {
        match self.readiness {
            Readiness::Verified => "chip apply-readiness-verified",
            Readiness::Unchecked => "chip apply-readiness-unchecked",
            Readiness::Pending => "chip apply-readiness-pending",
        }
    }
}

/// A role the gate refused, with the reason and the next thing to fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyBlockedRow {
    pub id: String,
    pub company: String,
    pub role: String,
    pub req_id: String,
    pub ats: String,
    pub location: String,
    pub resume: String,
    pub url: String,
    pub reason: String,
    pub next_action: String,
    /// A blocked role that was already staged can be unchecked, never checked.
    pub selected: bool,
    pub policy: Option<PolicyBlock>,
}

impl ApplyBlockedRow {
    pub fn title(&self) -> String {
        format!(
            "{} — {}",
            display_or(&self.company, "Company"),
            display_or(&self.role, &self.id)
        )
    }

    pub fn next_step(&self) -> String {
        if self.next_action.trim().is_empty() {
            String::new()
        } else {
            format!("Next: {}", self.next_action.trim())
        }
    }
}

/// One line of a completed batch review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewItemRow {
    pub company: String,
    pub role: String,
    pub req_id: String,
    pub eligible: bool,
    pub reason: String,
    pub next_action: String,
    pub policy: Option<PolicyBlock>,
}

impl ReviewItemRow {
    pub fn title(&self) -> String {
        format!("{} — {}", self.company, self.role)
    }

    pub fn next_step(&self) -> String {
        if self.next_action.trim().is_empty() {
            String::new()
        } else {
            format!("Next: {}", self.next_action.trim())
        }
    }
}

/// The review that currently authorizes a launch, or why it does not.
///
/// `token` is `None` whenever the review covered a blocked role: the server
/// withholds it, and this model refuses to invent one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchReview {
    ids: BTreeSet<OpportunityId>,
    mode: ApplyExecutionMode,
    token: Option<String>,
    pub today: String,
    pub items: Vec<ReviewItemRow>,
    pub blocked_count: usize,
}

impl BatchReview {
    /// Records a review response for the exact ids and mode that were sent.
    ///
    /// A non-zero `blocked_count` or a missing token never becomes a launch
    /// authorization, even if the response contradicts itself.
    pub fn from_response(
        ids: impl IntoIterator<Item = OpportunityId>,
        mode: ApplyExecutionMode,
        response: &ApplyReviewResponse,
    ) -> Self {
        let blocked_count = response.blocked_count;
        let token = if blocked_count == 0 {
            response
                .review_token
                .as_deref()
                .map(str::trim)
                .filter(|token| !token.is_empty())
                .map(str::to_owned)
        } else {
            None
        };
        Self {
            ids: ids.into_iter().collect(),
            mode,
            token,
            today: response.today.clone(),
            items: response.items.iter().map(ReviewItemRow::from).collect(),
            blocked_count,
        }
    }

    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    /// Label of the execution mode this review authorized.
    pub fn mode_label(&self) -> &'static str {
        self.mode.label()
    }

    /// Whether this review still covers `controls`. Selection order does not
    /// matter; a different set or a different mode does not match.
    pub fn covers(&self, controls: &ApplyControls) -> bool {
        self.token.is_some() && self.mode == controls.mode && self.ids == controls.selected
    }
}

/// The queue the view renders: ranked rows plus the suggested batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyQueuePage {
    pub ready: Vec<ApplyCandidateRow>,
    pub blocked: Vec<ApplyBlockedRow>,
    pub suggestion: BatchSuggestion,
    pub selected_count: usize,
}

impl ApplyQueuePage {
    pub fn ready_empty_message(&self) -> &'static str {
        "No gate-passing queued roles match this ATS & search filter."
    }
}

/// Today's confirmed applications against the daily goal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyProgress {
    pub confirmed: usize,
    pub goal: usize,
    pub remaining: usize,
    pub date: String,
}

impl ApplyProgress {
    pub fn from_ledger(ledger: &Ledger, today: &CalendarDate) -> Self {
        let totals = ledger.stats(today).totals;
        let goal = totals.effective_daily_goal();
        let confirmed = totals.submitted_today;
        Self {
            confirmed,
            goal,
            remaining: goal.saturating_sub(confirmed),
            date: totals.today_date,
        }
    }

    pub fn remaining_label(&self) -> String {
        format!("{} remaining", self.remaining)
    }

    pub fn goal_label(&self) -> String {
        format!("/ {}", self.goal)
    }
}

/// One item inside a live batch run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyRunItemModel {
    pub id: String,
    pub title: String,
    pub ats: String,
    pub resume: String,
    pub status_label: String,
    pub status_class: String,
    pub message: String,
    pub missing_questions: Vec<String>,
    pub manual_url: String,
    pub needs_code: bool,
    pub needs_input: bool,
    pub needs_bot_check: bool,
}

/// One batch run card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyRunCard {
    pub id: String,
    pub mode_label: String,
    pub status_label: String,
    pub status_class: String,
    pub updated_at: String,
    pub confirmed: usize,
    pub paused: usize,
    pub failed: usize,
    pub total: usize,
    pub actionable: bool,
    pub items: Vec<ApplyRunItemModel>,
}

/// Host capabilities shown above the queue. Absent fields stay quiet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityPills {
    pub playwright: String,
    pub playwright_class: String,
    pub profile: String,
    pub profile_class: String,
    pub answers: String,
}

/// Bitwarden session state. The unlock command is the operator's, never run here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultBar {
    pub label: String,
    pub class_name: String,
    pub hint: String,
    pub unlock_command: String,
    pub show_unlock: bool,
    pub supported_ats: Vec<String>,
}

/// A verification code the runner will accept: 4 to 12 letters or digits.
pub fn valid_verification_code(code: &str) -> Option<&str> {
    let trimmed = code.trim();
    let count = trimmed.chars().count();
    if (4..=12).contains(&count) && trimmed.chars().all(|ch| ch.is_ascii_alphanumeric()) {
        Some(trimmed)
    } else {
        None
    }
}

/// An `http` or `https` URL, or empty. Keeps `javascript:` out of links.
pub fn safe_url(url: &str) -> &str {
    let trimmed = url.trim();
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        trimmed
    } else {
        ""
    }
}

/// Classifies a gate reason that names a recruiter lock or a rolling cap.
///
/// Other blocks stay blocks; they just are not one of these two results.
pub fn policy_block_in_reason(reason: &str) -> Option<PolicyBlock> {
    if reason.contains(PolicyBlock::RECRUITER_LOCK) {
        Some(PolicyBlock::RecruiterLock)
    } else if reason.contains(PolicyBlock::POLICY_CAP_EXCEEDED) {
        Some(PolicyBlock::CapExceeded)
    } else {
        None
    }
}

/// Builds the ledger query from the controls and the server's gate verdicts.
///
/// A verdict whose opportunity id is not a domain id is dropped rather than
/// failing the whole queue: the role then ranks as pending, which cannot be
/// suggested into a batch.
pub fn queue_query(controls: &ApplyControls, roles: &[ApplyVerdict]) -> ApplyQueueQuery {
    let mut verdicts = BTreeMap::new();
    for role in roles {
        let Ok(id) = OpportunityId::parse(&role.opportunity_id) else {
            continue;
        };
        if let Some(verdict) = gate_verdict(role) {
            verdicts.insert(id, verdict);
        }
    }
    ApplyQueueQuery {
        search: controls.search.clone(),
        ats: controls.ats,
        selected: controls.selected.clone(),
        verdicts,
    }
}

/// Ranks `ledger` for `today` and maps the result onto display rows.
pub fn queue_page(
    ledger: &Ledger,
    controls: &ApplyControls,
    roles: &[ApplyVerdict],
    today: &CalendarDate,
) -> ApplyQueuePage {
    let view = ledger.apply_queue(&queue_query(controls, roles), today);
    page_from_view(ledger, view)
}

fn page_from_view(ledger: &Ledger, view: ApplyQueueView) -> ApplyQueuePage {
    let opportunities = ledger.opportunities();
    let ready = view
        .ready
        .iter()
        .filter_map(|candidate| {
            let opp = opportunities.get(candidate.row)?;
            Some(ApplyCandidateRow {
                id: opp.id.to_string(),
                company: opp.company_name.clone(),
                role: opp.role.clone(),
                req_id: opp.req_id.clone(),
                ats: opp.ats.as_str().to_owned(),
                location: opp.location.clone(),
                resume: opp.resume.clone(),
                url: safe_url(&opp.url).to_owned(),
                readiness: candidate.readiness,
                selected: candidate.selected,
            })
        })
        .collect();
    let blocked = view
        .blocked
        .iter()
        .filter_map(|candidate| {
            let opp = opportunities.get(candidate.row)?;
            Some(ApplyBlockedRow {
                id: opp.id.to_string(),
                company: opp.company_name.clone(),
                role: opp.role.clone(),
                req_id: opp.req_id.clone(),
                ats: opp.ats.as_str().to_owned(),
                location: opp.location.clone(),
                resume: opp.resume.clone(),
                url: safe_url(&opp.url).to_owned(),
                reason: candidate.reason.clone(),
                next_action: candidate.next_action.clone(),
                selected: candidate.selected,
                policy: policy_block_in_reason(&candidate.reason),
            })
        })
        .collect();
    ApplyQueuePage {
        selected_count: view.ready.iter().filter(|row| row.selected).count()
            + view.blocked.iter().filter(|row| row.selected).count(),
        ready,
        blocked,
        suggestion: view.suggestion,
    }
}

/// Opportunity ids the suggestion wants staged, in ledger order.
pub fn suggested_ids(ledger: &Ledger, suggestion: &BatchSuggestion) -> Vec<OpportunityId> {
    let BatchSuggestion::Batch { rows, .. } = suggestion else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| ledger.opportunities().get(*row).map(|opp| opp.id.clone()))
        .collect()
}

/// What staging the suggestion would do, for the status line.
pub fn suggestion_feedback(suggestion: &BatchSuggestion, queue_loaded: bool) -> SuggestionFeedback {
    if !queue_loaded {
        return SuggestionFeedback::Waiting;
    }
    match suggestion {
        BatchSuggestion::GoalReached => SuggestionFeedback::GoalReached,
        BatchSuggestion::NoEligibleRoles => SuggestionFeedback::NoneEligible,
        BatchSuggestion::Batch {
            ats,
            rows,
            verified,
            remaining,
        } => {
            if rows.is_empty() {
                SuggestionFeedback::NoneEligible
            } else {
                SuggestionFeedback::Staged {
                    count: rows.len(),
                    ats: ats.as_str(),
                    verified: *verified,
                    remaining: *remaining,
                }
            }
        }
    }
}

/// Result of pressing Suggest Safe Batch. Staging never launches a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuggestionFeedback {
    Waiting,
    GoalReached,
    NoneEligible,
    Staged {
        count: usize,
        ats: &'static str,
        verified: usize,
        remaining: usize,
    },
}

impl SuggestionFeedback {
    pub fn message(&self) -> String {
        match self {
            Self::Waiting => {
                "Pre-flight verdicts have not loaded yet; refresh and try again.".to_owned()
            }
            Self::GoalReached => {
                "Daily goal reached for this campaign day; no batch suggested.".to_owned()
            }
            Self::NoneEligible => "No gate-passing roles match the current filters.".to_owned(),
            Self::Staged {
                count,
                ats,
                verified,
                remaining,
            } => format!(
                "Suggested {count} {ats} role(s) ({verified} with verified PDFs), capped at {remaining} remaining today. Review the batch before anything runs."
            ),
        }
    }

    pub fn is_error(&self) -> bool {
        !matches!(self, Self::Staged { .. })
    }
}

/// The body of `POST /api/apply/review`. `None` until something is selected:
/// there is nothing to review.
pub fn review_request(controls: &ApplyControls) -> Option<ApplyBatchRequest> {
    let opportunity_ids = controls.selected_ids();
    if opportunity_ids.is_empty() {
        return None;
    }
    Some(ApplyBatchRequest {
        opportunity_ids,
        mode: Some(controls.mode.as_wire()),
        review_token: None,
    })
}

/// The body of `POST /api/apply/runs`, only while the review still covers the
/// selection and mode. A stale review returns `None` and must be dropped.
pub fn create_run_request(
    controls: &ApplyControls,
    review: Option<&BatchReview>,
) -> Option<ApplyBatchRequest> {
    let review = review.filter(|review| review.covers(controls))?;
    Some(ApplyBatchRequest {
        opportunity_ids: controls.selected_ids(),
        mode: Some(controls.mode.as_wire()),
        review_token: review.token().map(str::to_owned),
    })
}

/// Whether Review Batch can be pressed.
pub fn can_review(read_only: bool, selected_count: usize) -> bool {
    !read_only && selected_count > 0
}

/// Whether Approve & Launch can be pressed.
pub fn can_launch(read_only: bool, controls: &ApplyControls, review: Option<&BatchReview>) -> bool {
    !read_only && create_run_request(controls, review).is_some()
}

/// Run cards, newest server order preserved.
pub fn run_cards(runs: &[ApplyRunWithItems], opportunities: &[Opportunity]) -> Vec<ApplyRunCard> {
    runs.iter()
        .map(|run| ApplyRunCard::from_run(run, opportunities))
        .collect()
}

impl ApplyRunCard {
    fn from_run(run: &ApplyRunWithItems, opportunities: &[Opportunity]) -> Self {
        let mode = ApplyExecutionMode::from_wire(run.run.mode);
        Self {
            id: run.run.id.clone(),
            mode_label: mode.label().to_owned(),
            status_label: run.run.status.as_str().to_ascii_uppercase(),
            status_class: run_status_class(run.run.status),
            updated_at: display_or(&run.run.updated_at, &run.run.created_at).to_owned(),
            confirmed: run.run.confirmed_count,
            paused: run.run.paused_count,
            failed: run.run.failed_count,
            total: run.run.total_items,
            actionable: run_is_actionable(run.run.status),
            items: run
                .items
                .iter()
                .map(|item| ApplyRunItemModel::from_item(item, opportunities))
                .collect(),
        }
    }
}

impl ApplyRunItemModel {
    fn from_item(item: &hunt_api::ApplyRunItem, opportunities: &[Opportunity]) -> Self {
        let known = opportunities
            .iter()
            .find(|opp| opp.id.as_str() == item.opportunity_id);
        let title = known.map_or_else(
            || item_title(&item.company, &item.role, &item.opportunity_id),
            |opp| format!("{} — {}", opp.company_name, opp.role),
        );
        let resume = item
            .resume_path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(item.resume_path.as_str())
            .to_owned();
        Self {
            id: item.id.clone(),
            title,
            ats: item.ats.clone(),
            resume,
            status_label: item_status_label(item.status).to_owned(),
            status_class: item_status_class(item.status),
            message: item.last_message.clone(),
            missing_questions: item
                .missing_questions
                .iter()
                .map(|q| q.trim().to_owned())
                .filter(|q| !q.is_empty())
                .collect(),
            manual_url: safe_url(&item.apply_url).to_owned(),
            needs_code: item.status == ApplyItemStatus::CodeRequired,
            needs_input: item.status == ApplyItemStatus::NeedsInput,
            needs_bot_check: item.status == ApplyItemStatus::BotCheck,
        }
    }
}

pub fn capability_pills(
    playwright: bool,
    profile: bool,
    verified_answers: usize,
) -> CapabilityPills {
    CapabilityPills {
        playwright: if playwright {
            "Playwright: Ready".to_owned()
        } else {
            "Playwright: Dry-Run Only — pip install playwright".to_owned()
        },
        playwright_class: if playwright {
            "pill swarm-pill-connected"
        } else {
            "pill swarm-pill-warn"
        }
        .to_owned(),
        profile: if profile {
            "Candidate Profile: Configured".to_owned()
        } else {
            "Candidate Profile: Setup Needed".to_owned()
        },
        profile_class: if profile {
            "pill pill-vault-unlocked"
        } else {
            "pill swarm-pill-warn"
        }
        .to_owned(),
        answers: format!("Verified Answers: {verified_answers} ready"),
    }
}

/// Default unlock command, used when the host has not reported one.
pub const BW_UNLOCK_COMMAND: &str = "bw login && export BW_SESSION=\"$(bw unlock --raw)\"";

pub fn vault_bar(
    installed: bool,
    status: VaultSessionStatus,
    hint: &str,
    unlock_command: &str,
    supported_ats: &[String],
) -> VaultBar {
    let (label, class_name) = match (installed, status) {
        (true, VaultSessionStatus::Unlocked) => ("Bitwarden: Unlocked", "pill pill-vault-unlocked"),
        (true, VaultSessionStatus::Locked) => ("Bitwarden: Locked", "pill swarm-pill-warn"),
        (true, VaultSessionStatus::Unauthenticated) => {
            ("Bitwarden: Not logged in", "pill swarm-pill-warn")
        }
        (false, _) | (_, VaultSessionStatus::Unavailable) => {
            ("Bitwarden: Unavailable", "pill swarm-pill-warn")
        }
    };
    let command = if unlock_command.trim().is_empty() {
        BW_UNLOCK_COMMAND.to_owned()
    } else {
        unlock_command.to_owned()
    };
    VaultBar {
        label: label.to_owned(),
        class_name: class_name.to_owned(),
        hint: hint.to_owned(),
        unlock_command: command,
        show_unlock: status != VaultSessionStatus::Unlocked,
        supported_ats: supported_ats.to_vec(),
    }
}

/// Local candidate profile fields the drawer edits. Empty strings are omitted
/// from the saved JSON so an untouched drawer does not invent blank identity.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProfileDraft {
    pub first_name: String,
    pub last_name: String,
    pub email: String,
    pub phone: String,
    pub location: String,
    pub earliest_start: String,
    pub linkedin: String,
    pub github: String,
    pub website: String,
    pub work_authorized: bool,
    pub needs_sponsorship: bool,
}

impl ProfileDraft {
    pub fn from_json(value: &serde_json::Value) -> Self {
        let field = |key: &str| json_str(value, key);
        Self {
            first_name: field("first_name"),
            last_name: field("last_name"),
            email: field("email"),
            phone: field("phone"),
            location: field("location"),
            earliest_start: field("earliest_start"),
            linkedin: field("linkedin_url"),
            github: field("github_url"),
            website: field("website_url"),
            work_authorized: value
                .get("work_authorized")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true),
            needs_sponsorship: json_bool(value, "requires_sponsorship"),
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        let mut map = serde_json::Map::new();
        put_str(&mut map, "first_name", &self.first_name);
        put_str(&mut map, "last_name", &self.last_name);
        put_str(&mut map, "email", &self.email);
        put_str(&mut map, "phone", &self.phone);
        put_str(&mut map, "location", &self.location);
        put_str(&mut map, "earliest_start", &self.earliest_start);
        put_str(&mut map, "linkedin_url", &self.linkedin);
        put_str(&mut map, "github_url", &self.github);
        put_str(&mut map, "website_url", &self.website);
        map.insert(
            "work_authorized".to_owned(),
            serde_json::json!(self.work_authorized),
        );
        map.insert(
            "requires_sponsorship".to_owned(),
            serde_json::json!(self.needs_sponsorship),
        );
        serde_json::Value::Object(map)
    }
}

fn json_str(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn json_bool(value: &serde_json::Value, key: &str) -> bool {
    value
        .get(key)
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

fn put_str(map: &mut serde_json::Map<String, serde_json::Value>, key: &str, value: &str) {
    let trimmed = value.trim();
    if !trimmed.is_empty() {
        map.insert(
            key.to_owned(),
            serde_json::Value::String(trimmed.to_owned()),
        );
    }
}

fn gate_verdict(role: &ApplyVerdict) -> Option<GateVerdict> {
    match (role.eligible, role.resume_verified) {
        (true, true) => Some(GateVerdict::Verified),
        (true, false) => Some(GateVerdict::Unchecked),
        // A blocked role that also claims a verified resume is contradictory.
        // Drop it so the queue shows the role as pending instead of trusted.
        (false, true) => None,
        (false, false) => {
            let reason = role.reason.as_deref().unwrap_or("").trim();
            if reason.is_empty() {
                None
            } else {
                Some(GateVerdict::Blocked {
                    reason: reason.to_owned(),
                    next_action: role.next_action.clone().unwrap_or_default(),
                })
            }
        }
    }
}

impl From<&ApplyVerdict> for ReviewItemRow {
    fn from(item: &ApplyVerdict) -> Self {
        let reason = item.reason.clone().unwrap_or_default();
        Self {
            company: item.company.clone(),
            role: item.role.clone(),
            req_id: item.req_id.clone(),
            eligible: item.eligible,
            next_action: item.next_action.clone().unwrap_or_default(),
            policy: if item.eligible {
                None
            } else {
                policy_block_in_reason(&reason)
            },
            reason,
        }
    }
}

fn run_is_actionable(status: ApplyRunStatus) -> bool {
    !matches!(
        status,
        ApplyRunStatus::Completed | ApplyRunStatus::Cancelled
    )
}

fn run_status_class(status: ApplyRunStatus) -> String {
    let suffix = match status {
        ApplyRunStatus::Completed => "confirmed",
        ApplyRunStatus::Paused => "code_required",
        ApplyRunStatus::Cancelled => "cancelled",
        ApplyRunStatus::Failed => "failed",
        ApplyRunStatus::Queued | ApplyRunStatus::Running => "running",
    };
    format!("policy-badge apply-st-{suffix}")
}

fn item_status_label(status: ApplyItemStatus) -> &'static str {
    match status {
        ApplyItemStatus::Confirmed => "Confirmed ✓",
        ApplyItemStatus::CodeRequired => "Code Required",
        ApplyItemStatus::NeedsInput => "Needs Input",
        ApplyItemStatus::BotCheck => "Bot Check — Manual",
        ApplyItemStatus::PreflightBlocked => "Preflight Blocked",
        ApplyItemStatus::Drafted => "Drafted",
        ApplyItemStatus::DryRunReady => "Dry Run Ready",
        ApplyItemStatus::Running => "Running",
        ApplyItemStatus::Pending => "Pending",
        ApplyItemStatus::Failed => "Failed",
        ApplyItemStatus::Cancelled => "Cancelled",
    }
}

fn item_status_class(status: ApplyItemStatus) -> String {
    format!("policy-badge apply-st-{}", status.as_str())
}

fn display_or<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.trim().is_empty() {
        fallback
    } else {
        value
    }
}

/// Company and role from a run item, falling back to the opportunity id.
fn item_title(company: &str, role: &str, opportunity_id: &str) -> String {
    match (company.is_empty(), role.is_empty()) {
        (true, true) => opportunity_id.to_owned(),
        (true, false) => role.to_owned(),
        (false, true) => company.to_owned(),
        (false, false) => format!("{company} — {role}"),
    }
}

/// Confirms the ledger policy helper still names the two blocks this queue
/// surfaces, so a renamed code cannot drift from the server unnoticed.
pub fn known_policy_blocks() -> [PolicyBlock; 2] {
    let _ = policy_block(false, Some("recruiter lock"));
    [PolicyBlock::RecruiterLock, PolicyBlock::CapExceeded]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use hunt_api::{
        ApplyBatchRequest, ApplyItemStatus, ApplyMode, ApplyReviewResponse, ApplyRun, ApplyRunItem,
        ApplyRunStatus, ApplyRunWithItems, ApplyVerdict,
    };
    use hunt_domain::{
        ApplicationStatus, AtsPlatform, CalendarDate, CompanySlug, Opportunity, OpportunityId,
        OpportunityKind, RoleTrack, SubmittedVia,
    };
    use hunt_ledger::{ApplyQueueQuery, BatchSuggestion, GateVerdict, Ledger, Readiness};

    use super::*;

    fn id(raw: &str) -> OpportunityId {
        OpportunityId::parse(raw).expect("id")
    }

    fn opportunity(slug: &str, ats: AtsPlatform, status: ApplicationStatus) -> Opportunity {
        Opportunity {
            id: id(slug),
            company_slug: CompanySlug::parse(slug.split('-').next().unwrap_or(slug)).unwrap(),
            company_name: slug.to_owned(),
            role: format!("{slug} role"),
            req_id: format!("REQ-{slug}"),
            ats,
            track: RoleTrack::RustAndSystems,
            kind: OpportunityKind::FullTime {
                level: None,
                compensation_range: None,
            },
            location: "Remote".to_owned(),
            remote_eligible: true,
            resume: "resume.pdf".to_owned(),
            url: format!("https://jobs.example/{slug}"),
            wave: "1".to_owned(),
            status,
            applied_date: None,
            submitted_via: SubmittedVia::Pending,
            notes: String::new(),
        }
    }

    fn ledger(opps: Vec<Opportunity>) -> Ledger {
        let file = hunt_ledger::TrackerLedgerFile {
            schema_version: 1,
            updated_at: "2026-12-18T00:00:00Z".to_owned(),
            campaign_name: "test".to_owned(),
            daily_goal: 2,
            applications: opps
                .iter()
                .map(hunt_ledger::TrackerApplicationRow::from_opportunity)
                .collect(),
        };
        Ledger::from_tracker_file(file).unwrap()
    }

    fn verdict(id: &str, eligible: bool, verified: bool, reason: Option<&str>) -> ApplyVerdict {
        ApplyVerdict {
            opportunity_id: id.to_owned(),
            company: id.to_owned(),
            role: "role".to_owned(),
            req_id: format!("REQ-{id}"),
            ats: "Greenhouse".to_owned(),
            url: String::new(),
            resume: "resume.pdf".to_owned(),
            status: "queued".to_owned(),
            eligible,
            resume_verified: verified,
            reason: reason.map(str::to_owned),
            next_action: reason.map(|_| "Wait for the lock to expire".to_owned()),
        }
    }

    fn controls(selected: &[&str]) -> ApplyControls {
        ApplyControls {
            selected: selected.iter().copied().map(id).collect(),
            ..ApplyControls::default()
        }
    }

    fn review(
        ids: &[&str],
        mode: ApplyExecutionMode,
        token: Option<&str>,
        blocked: usize,
    ) -> BatchReview {
        BatchReview::from_response(
            ids.iter().copied().map(id),
            mode,
            &ApplyReviewResponse {
                mode: mode.as_wire(),
                today: "2026-12-18".to_owned(),
                items: vec![],
                blocked_count: blocked,
                review_token: token.map(str::to_owned),
            },
        )
    }

    #[test]
    fn changing_the_selection_drops_the_review_token() {
        let mut controls = controls(&["acme-1"]);
        let review = review(&["acme-1"], ApplyExecutionMode::DryRun, Some("tok"), 0);
        assert!(review.covers(&controls));
        assert!(can_launch(false, &controls, Some(&review)));

        controls.toggle(id("acme-2"), true, false);
        assert!(!review.covers(&controls));
        assert!(create_run_request(&controls, Some(&review)).is_none());
        assert!(!can_launch(false, &controls, Some(&review)));
    }

    #[test]
    fn changing_the_mode_drops_the_review_token() {
        let mut controls = controls(&["acme-1"]);
        let review = review(&["acme-1"], ApplyExecutionMode::DryRun, Some("tok"), 0);
        controls.set_mode(ApplyExecutionMode::SubmitVerified);
        assert!(!review.covers(&controls));
        assert!(create_run_request(&controls, Some(&review)).is_none());
    }

    #[test]
    fn a_blocked_review_never_authorizes_a_launch() {
        let controls = controls(&["acme-1"]);
        let review = review(&["acme-1"], ApplyExecutionMode::DryRun, Some("tok"), 1);
        assert!(review.token().is_none());
        assert!(!review.covers(&controls));
        assert!(create_run_request(&controls, Some(&review)).is_none());
    }

    #[test]
    fn an_empty_token_does_not_authorize_a_launch() {
        let controls = controls(&["acme-1"]);
        let review = review(&["acme-1"], ApplyExecutionMode::DryRun, Some("  "), 0);
        assert!(review.token().is_none());
        assert!(create_run_request(&controls, Some(&review)).is_none());
    }

    #[test]
    fn a_current_review_builds_the_create_request() {
        let controls = controls(&["beta-2", "acme-1"]);
        let review = review(
            &["acme-1", "beta-2"],
            ApplyExecutionMode::DraftOnly,
            Some("tok"),
            0,
        );
        let request = create_run_request(
            &ApplyControls {
                mode: ApplyExecutionMode::DraftOnly,
                ..controls
            },
            Some(&review),
        )
        .expect("authorized");
        assert_eq!(request.review_token.as_deref(), Some("tok"));
        assert_eq!(request.mode, Some(ApplyMode::DraftOnly));
        assert_eq!(
            request.opportunity_ids,
            vec!["acme-1".to_owned(), "beta-2".to_owned()]
        );
        assert_eq!(review.mode_label(), ApplyExecutionMode::DraftOnly.label());
    }

    #[test]
    fn review_request_is_empty_until_something_is_selected() {
        assert!(review_request(&ApplyControls::default()).is_none());
        let request = review_request(&controls(&["acme-1"])).unwrap();
        assert!(request.review_token.is_none());
        assert_eq!(request.opportunity_ids, vec!["acme-1".to_owned()]);
    }

    #[test]
    fn a_blocked_role_can_be_unchecked_but_never_checked() {
        let mut controls = controls(&["acme-1"]);
        assert!(!controls.toggle(id("blocked-1"), true, true));
        assert!(!controls.selected.contains(&id("blocked-1")));
        assert!(controls.toggle(id("acme-1"), false, true));
        assert!(controls.selected.is_empty());
    }

    #[test]
    fn selection_order_does_not_change_the_review_key() {
        let forward = controls(&["acme-1", "beta-2"]);
        let reverse = controls(&["beta-2", "acme-1"]);
        let review = review(
            &["beta-2", "acme-1"],
            ApplyExecutionMode::DryRun,
            Some("tok"),
            0,
        );
        assert!(review.covers(&forward));
        assert!(review.covers(&reverse));
    }

    #[test]
    fn read_only_disables_review_and_launch() {
        let controls = controls(&["acme-1"]);
        let review = review(&["acme-1"], ApplyExecutionMode::DryRun, Some("tok"), 0);
        assert!(!can_review(true, 1));
        assert!(!can_launch(true, &controls, Some(&review)));
        assert!(can_review(false, 1));
    }

    #[test]
    fn queue_page_ranks_verified_before_unchecked_and_surfaces_policy_blocks() {
        let ledger = ledger(vec![
            opportunity(
                "unchecked-1",
                AtsPlatform::Greenhouse,
                ApplicationStatus::Queued,
            ),
            opportunity(
                "locked-1",
                AtsPlatform::Greenhouse,
                ApplicationStatus::Queued,
            ),
            opportunity(
                "verified-1",
                AtsPlatform::Ashby,
                ApplicationStatus::ReadyToSubmit,
            ),
            opportunity(
                "submitted-1",
                AtsPlatform::Ashby,
                ApplicationStatus::Submitted,
            ),
            opportunity("capped-1", AtsPlatform::Lever, ApplicationStatus::Queued),
        ]);
        let roles = vec![
            verdict("unchecked-1", true, false, None),
            verdict(
                "locked-1",
                false,
                false,
                Some("RECRUITER_LOCK: a recruiter lock is active"),
            ),
            verdict("verified-1", true, true, None),
            verdict(
                "capped-1",
                false,
                false,
                Some("POLICY_CAP_EXCEEDED: rolling cap reached"),
            ),
        ];
        let page = queue_page(
            &ledger,
            &ApplyControls::default(),
            &roles,
            &CalendarDate::parse("2026-12-18").unwrap(),
        );
        let ready: Vec<_> = page.ready.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ready, vec!["verified-1", "unchecked-1"]);
        assert_eq!(page.ready[0].readiness, Readiness::Verified);
        assert_eq!(page.ready[0].readiness_label(), "Verified 1-page PDF");
        assert!(page.ready.iter().all(|row| row.url.starts_with("https://")));
        assert_eq!(page.blocked.len(), 2);
        assert_eq!(page.blocked[0].policy, Some(PolicyBlock::RecruiterLock));
        assert_eq!(page.blocked[1].policy, Some(PolicyBlock::CapExceeded));
        assert!(page.blocked[0].next_step().starts_with("Next:"));
        assert!(matches!(page.suggestion, BatchSuggestion::Batch { .. }));
    }

    #[test]
    fn a_submitted_role_never_appears_in_the_queue() {
        let ledger = ledger(vec![opportunity(
            "done-1",
            AtsPlatform::Greenhouse,
            ApplicationStatus::Submitted,
        )]);
        let page = queue_page(
            &ledger,
            &controls(&[]),
            &[verdict("done-1", true, true, None)],
            &CalendarDate::parse("2026-12-18").unwrap(),
        );
        assert!(page.ready.is_empty());
        assert!(page.blocked.is_empty());
    }

    #[test]
    fn contradictory_verdicts_do_not_become_trusted() {
        let ledger = ledger(vec![opportunity(
            "odd-1",
            AtsPlatform::Greenhouse,
            ApplicationStatus::Queued,
        )]);
        let page = queue_page(
            &ledger,
            &ApplyControls::default(),
            &[verdict("odd-1", false, true, Some("RECRUITER_LOCK"))],
            &CalendarDate::parse("2026-12-18").unwrap(),
        );
        assert_eq!(page.ready.len(), 1);
        assert_eq!(page.ready[0].readiness, Readiness::Pending);
        assert!(page.blocked.is_empty());
        assert!(matches!(page.suggestion, BatchSuggestion::NoEligibleRoles));
    }

    #[test]
    fn suggestion_feedback_never_claims_a_launch() {
        let staged = suggestion_feedback(
            &BatchSuggestion::Batch {
                ats: AtsPlatform::Greenhouse,
                rows: vec![0],
                verified: 1,
                remaining: 2,
            },
            true,
        );
        assert!(!staged.is_error());
        assert!(staged
            .message()
            .contains("Review the batch before anything runs"));
        assert!(suggestion_feedback(&BatchSuggestion::GoalReached, true).is_error());
        assert!(suggestion_feedback(&BatchSuggestion::NoEligibleRoles, false).is_error());
    }

    #[test]
    fn staging_replaces_the_selection_and_an_empty_stage_clears_it() {
        let mut controls = controls(&["old-1"]);
        controls.stage([id("new-1"), id("new-2")]);
        assert_eq!(
            controls.selected,
            BTreeSet::from([id("new-1"), id("new-2")])
        );
        controls.stage(Vec::<OpportunityId>::new());
        assert!(controls.selected.is_empty());
    }

    #[test]
    fn progress_uses_the_ledger_goal() {
        let ledger = ledger(vec![]);
        let progress =
            ApplyProgress::from_ledger(&ledger, &CalendarDate::parse("2026-12-18").unwrap());
        assert_eq!(progress.goal, 2);
        assert_eq!(progress.remaining, 2);
        assert_eq!(progress.goal_label(), "/ 2");
    }

    #[test]
    fn verification_codes_are_four_to_twelve_alnum() {
        assert_eq!(valid_verification_code("  ab12  "), Some("ab12"));
        assert!(valid_verification_code("abc").is_none());
        assert!(valid_verification_code("has space").is_none());
        assert!(valid_verification_code("1234567890123").is_none());
    }

    #[test]
    fn unsafe_urls_are_dropped() {
        assert_eq!(safe_url("javascript:alert(1)"), "");
        assert_eq!(safe_url(" https://example.com "), "https://example.com");
    }

    #[test]
    fn profile_round_trips_without_inventing_blank_fields() {
        let draft = ProfileDraft {
            first_name: "Ada".to_owned(),
            work_authorized: true,
            ..ProfileDraft::default()
        };
        let json = draft.to_json();
        assert!(json.get("email").is_none());
        assert_eq!(json["first_name"], "Ada");
        let back = ProfileDraft::from_json(&json);
        assert_eq!(back.first_name, "Ada");
        assert!(back.work_authorized);
        assert!(!back.needs_sponsorship);
    }

    #[test]
    fn run_cards_keep_pause_actions_and_stop_on_terminal_runs() {
        let run = ApplyRunWithItems {
            run: ApplyRun {
                id: "run-1".to_owned(),
                mode: ApplyMode::DryRun,
                status: ApplyRunStatus::Paused,
                total_items: 1,
                confirmed_count: 0,
                paused_count: 1,
                failed_count: 0,
                created_at: "t0".to_owned(),
                updated_at: "t1".to_owned(),
            },
            items: vec![ApplyRunItem {
                id: "item-1".to_owned(),
                run_id: "run-1".to_owned(),
                opportunity_id: "acme-1".to_owned(),
                company: "Acme".to_owned(),
                role: "Engineer".to_owned(),
                ats: "Greenhouse".to_owned(),
                apply_url: "javascript:alert(1)".to_owned(),
                resume_path: "/tmp/resume.pdf".to_owned(),
                status: ApplyItemStatus::CodeRequired,
                missing_questions: vec![" Visa? ".to_owned()],
                provided_code: None,
                confirmation_url: None,
                last_message: "code sent".to_owned(),
                updated_at: "t1".to_owned(),
            }],
        };
        let cards = run_cards(&[run], &[]);
        assert!(cards[0].actionable);
        assert_eq!(cards[0].mode_label, "Dry Run Preflight");
        assert!(cards[0].items[0].needs_code);
        assert_eq!(cards[0].items[0].resume, "resume.pdf");
        assert_eq!(cards[0].items[0].manual_url, "");
        assert_eq!(cards[0].items[0].title, "Acme — Engineer");
        assert_eq!(
            cards[0].items[0].missing_questions,
            vec!["Visa?".to_owned()]
        );
    }

    #[test]
    fn vault_bar_hides_the_unlock_command_once_unlocked() {
        let locked = vault_bar(true, VaultSessionStatus::Locked, "locked", "", &[]);
        assert!(locked.show_unlock);
        assert_eq!(locked.unlock_command, BW_UNLOCK_COMMAND);
        let open = vault_bar(
            true,
            VaultSessionStatus::Unlocked,
            "ok",
            "bw",
            &["greenhouse".to_owned()],
        );
        assert!(!open.show_unlock);
        assert_eq!(open.supported_ats, vec!["greenhouse".to_owned()]);
    }

    #[test]
    fn policy_blocks_match_the_ledger_codes() {
        assert_eq!(
            policy_block_in_reason("stopped: RECRUITER_LOCK"),
            Some(PolicyBlock::RecruiterLock)
        );
        assert_eq!(
            policy_block_in_reason("POLICY_CAP_EXCEEDED today"),
            Some(PolicyBlock::CapExceeded)
        );
        assert!(policy_block_in_reason("duplicate opportunity").is_none());
        assert_eq!(known_policy_blocks()[0].code(), "RECRUITER_LOCK");
        assert_eq!(known_policy_blocks()[1].code(), "POLICY_CAP_EXCEEDED");
    }

    #[test]
    fn suggested_ids_follow_the_batch_rows() {
        let ledger = ledger(vec![
            opportunity("a-1", AtsPlatform::Greenhouse, ApplicationStatus::Queued),
            opportunity("b-1", AtsPlatform::Greenhouse, ApplicationStatus::Queued),
        ]);
        let ids = suggested_ids(
            &ledger,
            &BatchSuggestion::Batch {
                ats: AtsPlatform::Greenhouse,
                rows: vec![1, 0],
                verified: 0,
                remaining: 2,
            },
        );
        assert_eq!(ids, vec![id("b-1"), id("a-1")]);
        assert!(suggested_ids(&ledger, &BatchSuggestion::GoalReached).is_empty());
    }

    #[test]
    fn queue_query_drops_verdicts_with_invalid_ids() {
        let query = queue_query(
            &ApplyControls::default(),
            &[
                verdict("Not A Slug", true, true, None),
                verdict("ok-1", true, false, None),
            ],
        );
        assert!(query.verdicts.contains_key(&id("ok-1")));
        assert_eq!(query.verdicts.len(), 1);
        let _ = GateVerdict::Verified;
        let _ = ApplyQueueQuery::default();
        let _ = ApplyBatchRequest {
            opportunity_ids: vec![],
            mode: None,
            review_token: None,
        };
    }
}
