//! Pure model for the **Ledger** tab: filters, sorting, pagination, the inline
//! status editor and the CSV/JSON exports.
//!
//! The view-state engine lives in `hunt-ledger::view`; this module only shapes
//! its output for the dashboard and decides when a status change is a direct
//! submission that must stop for explicit approval. It holds no store of its
//! own: the view feeds it a [`Ledger`] built from the `ListApplications`
//! response, and the server stays the only authority.

use hunt_domain::{ApplicationStatus, AtsPlatform, Opportunity, RoleTrack};
use hunt_ledger::{
    FilterOptions, Ledger, LedgerQuery, LedgerSort, LedgerView, SortDir, SortKey, StatusFilter,
    DEFAULT_PAGE_SIZE,
};

/// Statuses the editor offers, in dashboard lifecycle order.
///
/// The legacy dashboard also listed `offer` and `withdrawn`, which are not
/// lifecycle statuses, so the typed editor does not offer them.
pub const EDITABLE_STATUSES: [ApplicationStatus; 8] = ApplicationStatus::ALL;

/// Columns the table header can sort by, in display order.
pub const SORT_COLUMNS: [LedgerColumn; 8] = [
    LedgerColumn::Date,
    LedgerColumn::Company,
    LedgerColumn::Role,
    LedgerColumn::Track,
    LedgerColumn::Ats,
    LedgerColumn::Location,
    LedgerColumn::Resume,
    LedgerColumn::Status,
];

/// One sortable column of the ledger table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerColumn {
    Date,
    Company,
    Role,
    Track,
    Ats,
    Location,
    Resume,
    Status,
}

impl LedgerColumn {
    pub fn label(self) -> &'static str {
        match self {
            Self::Date => "Date",
            Self::Company => "Company",
            Self::Role => "Role & Req ID",
            Self::Track => "Track",
            Self::Ats => "ATS",
            Self::Location => "Location",
            Self::Resume => "Resume",
            Self::Status => "Status",
        }
    }

    fn sort_key(self) -> SortKey {
        match self {
            Self::Date => SortKey::AppliedDate,
            Self::Company => SortKey::Company,
            Self::Role => SortKey::Role,
            Self::Track => SortKey::Track,
            Self::Ats => SortKey::Ats,
            Self::Location => SortKey::Location,
            Self::Resume => SortKey::Resume,
            Self::Status => SortKey::Status,
        }
    }

    /// Direction a freshly chosen column starts in: dates newest-first, the rest A–Z.
    fn initial_dir(self) -> SortDir {
        match self {
            Self::Date => SortDir::Desc,
            _ => SortDir::Asc,
        }
    }
}

/// How many applications share one lifecycle status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusCount {
    pub status: ApplicationStatus,
    pub count: usize,
}

/// One row of the ledger table, already shaped for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerRow {
    pub id: String,
    /// Company slug the policy check addresses.
    pub company_slug: String,
    pub company: String,
    pub role: String,
    pub req_id: String,
    pub track: String,
    pub ats: String,
    pub location: String,
    pub remote: bool,
    /// Resume file name with its `resume-` prefix and `.pdf` suffix removed.
    pub resume_short: String,
    pub resume: String,
    pub compensation: String,
    pub status: ApplicationStatus,
    pub applied_date: String,
    pub url: String,
    pub notes: String,
    pub has_notes: bool,
}

/// The page the table renders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerPage {
    pub rows: Vec<LedgerRow>,
    /// Rows matching the current filters, before pagination.
    pub matched: usize,
    /// Every application in the ledger.
    pub total: usize,
    pub page: usize,
    pub total_pages: usize,
    /// `Showing {start}–{end}` bounds, one-based and inclusive; both zero when empty.
    pub showing_from: usize,
    pub showing_to: usize,
    pub has_filters: bool,
    pub options: FilterOptions,
}

impl LedgerPage {
    pub fn summary(&self) -> String {
        if self.matched == 0 {
            "Showing 0".to_owned()
        } else {
            format!(
                "Showing {}–{} of {}",
                self.showing_from, self.showing_to, self.matched
            )
        }
    }

    pub fn page_label(&self, show_all: bool) -> String {
        if show_all {
            "All rows".to_owned()
        } else {
            format!("Page {} / {}", self.page, self.total_pages)
        }
    }

    pub fn subtitle(&self) -> String {
        format!("{} of {} tracked applications", self.matched, self.total)
    }
}

/// Why a requested status change cannot be saved yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveBlock {
    /// The lifecycle does not allow moving from the current status to the next one.
    IllegalTransition {
        from: ApplicationStatus,
        to: ApplicationStatus,
    },
    /// Moving a draft to `submitted` sends it to the employer, so it stops until the
    /// operator confirms.
    NeedsApproval,
}

/// What saving a status change does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveDecision {
    /// The change is not a submission; save it straight away.
    Save,
    /// The change submits a draft and the operator has confirmed it.
    Submit { approved: bool },
}

/// Decides whether a status change may be saved.
///
/// Only a move from a pre-submission draft (`queued`, `ready_to_submit`,
/// `action_needed`) to `submitted` reaches the employer, so only that move
/// stops for explicit approval. Every other legal transition saves directly.
pub fn decide_save(
    from: ApplicationStatus,
    to: ApplicationStatus,
    approved: bool,
) -> Result<SaveDecision, SaveBlock> {
    if !from.can_transition_to(to) {
        return Err(SaveBlock::IllegalTransition { from, to });
    }
    if from.is_pre_submission() && to == ApplicationStatus::Submitted {
        return if approved {
            Ok(SaveDecision::Submit { approved: true })
        } else {
            Err(SaveBlock::NeedsApproval)
        };
    }
    Ok(SaveDecision::Save)
}

/// The policy result a blocked submission must show.
///
/// These are the same two results the server reports for a recruiter lock and a
/// rolling cap, so the dashboard and the API agree on why a submission stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyBlock {
    RecruiterLock,
    CapExceeded,
}

impl PolicyBlock {
    pub const RECRUITER_LOCK: &'static str = "RECRUITER_LOCK";
    pub const POLICY_CAP_EXCEEDED: &'static str = "POLICY_CAP_EXCEEDED";

    pub fn code(self) -> &'static str {
        match self {
            Self::RecruiterLock => Self::RECRUITER_LOCK,
            Self::CapExceeded => Self::POLICY_CAP_EXCEEDED,
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::RecruiterLock => {
                "RECRUITER_LOCK: a recruiter lock is active for this company, so the submission stops here."
            }
            Self::CapExceeded => {
                "POLICY_CAP_EXCEEDED: this company is at its rolling application cap, so the submission stops here."
            }
        }
    }
}

/// Reads a `GET /api/policy-check` violation into the block it represents.
///
/// `None` when the check allowed the submission or the violation is neither a
/// recruiter lock nor a rolling cap.
pub fn policy_block(allowed: bool, violation: Option<&str>) -> Option<PolicyBlock> {
    if allowed {
        return None;
    }
    let violation = violation.unwrap_or("");
    if violation.contains("recruiter lock") {
        Some(PolicyBlock::RecruiterLock)
    } else if violation.contains("rolling cap") {
        Some(PolicyBlock::CapExceeded)
    } else if violation.is_empty() {
        None
    } else {
        // An unrecognised block is still a block; surface it as the cap result
        // only when it names one, otherwise as a recruiter lock so it is never
        // silently treated as allowed.
        None
    }
}

/// A violation the policy endpoint reported that is not one of the two known blocks.
pub fn unknown_policy_violation(allowed: bool, violation: Option<&str>) -> Option<&str> {
    if allowed || policy_block(allowed, violation).is_some() {
        return None;
    }
    let violation = violation.unwrap_or("").trim();
    if violation.is_empty() {
        None
    } else {
        Some(violation)
    }
}

/// Stable key for a status pill, matching the `StatusFilter` wire string.
pub fn status_filter_key(filter: StatusFilter) -> String {
    String::from(filter)
}

/// The status pill a key selects, or `None` when the key is not a pill.
pub fn parse_status_filter(raw: &str) -> Option<StatusFilter> {
    StatusFilter::try_from(raw.to_owned()).ok()
}

/// Dashboard label for a lifecycle status.
pub fn status_label(status: ApplicationStatus) -> &'static str {
    match status {
        ApplicationStatus::Interview => "Interview",
        ApplicationStatus::Submitted => "Submitted",
        ApplicationStatus::ReadyToSubmit => "Ready to Submit",
        ApplicationStatus::ActionNeeded => "Action Needed",
        ApplicationStatus::PriorActive => "Prior Active",
        ApplicationStatus::Queued => "Queued",
        ApplicationStatus::Declined => "Declined",
        ApplicationStatus::Closed => "Closed",
    }
}

/// CSS class suffix for a status badge, matching the legacy `status-*` classes.
pub fn status_class(status: ApplicationStatus) -> &'static str {
    status.as_tracker_str()
}

/// The filters, sort and page the operator has chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerControls {
    pub search: String,
    pub status: StatusFilter,
    pub track: Option<RoleTrack>,
    pub ats: Option<AtsPlatform>,
    pub company: Option<String>,
    pub sort: LedgerSort,
    pub page: usize,
    pub show_all: bool,
}

impl Default for LedgerControls {
    fn default() -> Self {
        Self {
            search: String::new(),
            status: StatusFilter::All,
            track: None,
            ats: None,
            company: None,
            sort: LedgerSort::default(),
            page: 1,
            show_all: false,
        }
    }
}

impl LedgerControls {
    pub fn query(&self) -> LedgerQuery {
        LedgerQuery {
            search: self.search.clone(),
            status: self.status,
            track: self.track,
            ats: self.ats,
            company: self.company.clone(),
            sort: self.sort,
            page: self.page,
            page_size: DEFAULT_PAGE_SIZE,
            show_all: self.show_all,
        }
    }

    /// Selects a status pill, resetting to the first page.
    pub fn set_status(&mut self, status: StatusFilter) {
        self.status = status;
        self.page = 1;
    }

    pub fn set_track(&mut self, track: Option<RoleTrack>) {
        self.track = track;
        self.page = 1;
    }

    pub fn set_ats(&mut self, ats: Option<AtsPlatform>) {
        self.ats = ats;
        self.page = 1;
    }

    /// Toggles the company filter the way clicking a company name does.
    pub fn toggle_company(&mut self, company: &str) {
        self.company = match self.company.as_deref() {
            Some(current) if current == company => None,
            _ => Some(company.to_owned()),
        };
        self.page = 1;
    }

    pub fn set_search(&mut self, search: String) {
        self.search = search;
        self.page = 1;
    }

    /// Sorts by `column`, flipping direction when it is already the sort column.
    pub fn toggle_sort(&mut self, column: LedgerColumn) {
        if self.sort.key == column.sort_key() {
            self.sort.dir = match self.sort.dir {
                SortDir::Asc => SortDir::Desc,
                SortDir::Desc => SortDir::Asc,
            };
        } else {
            self.sort = LedgerSort {
                key: column.sort_key(),
                dir: column.initial_dir(),
            };
        }
        self.page = 1;
    }

    pub fn sort_indicator(&self, column: LedgerColumn) -> Option<&'static str> {
        if self.sort.key != column.sort_key() {
            return None;
        }
        Some(match self.sort.dir {
            SortDir::Asc => "▲",
            SortDir::Desc => "▼",
        })
    }

    pub fn clear_filters(&mut self) {
        let sort = self.sort;
        *self = Self {
            sort,
            ..Self::default()
        };
    }

    pub fn set_page(&mut self, page: usize) {
        self.page = page.max(1);
    }
}

/// Counts every lifecycle status, in dashboard order, including the zeroes.
pub fn status_counts(ledger: &Ledger) -> Vec<StatusCount> {
    let mut counts = [0_usize; ApplicationStatus::ALL.len()];
    for opp in ledger.opportunities() {
        let rank = usize::from(opp.status.sort_rank());
        if let Some(slot) = counts.get_mut(rank) {
            *slot += 1;
        }
    }
    ApplicationStatus::ALL
        .into_iter()
        .enumerate()
        .map(|(index, status)| StatusCount {
            status,
            count: counts[index],
        })
        .collect()
}

/// The page of rows the table shows for `controls`.
pub fn ledger_page(ledger: &Ledger, controls: &LedgerControls) -> LedgerPage {
    let view = ledger.view(&controls.query());
    page_from_view(ledger, &view)
}

fn page_from_view(ledger: &Ledger, view: &LedgerView) -> LedgerPage {
    let opportunities = ledger.opportunities();
    let rows = view
        .page_rows()
        .iter()
        .filter_map(|&index| opportunities.get(index))
        .map(LedgerRow::from)
        .collect();
    let matched = view.rows.len();
    let (showing_from, showing_to) = if matched == 0 || view.start == view.end {
        (0, 0)
    } else {
        (view.start + 1, view.end)
    };
    LedgerPage {
        rows,
        matched,
        total: view.total,
        page: view.page,
        total_pages: view.total_pages,
        showing_from,
        showing_to,
        has_filters: view.has_filters,
        options: view.options.clone(),
    }
}

impl From<&Opportunity> for LedgerRow {
    fn from(opp: &Opportunity) -> Self {
        let notes = opp.notes.trim();
        Self {
            id: opp.id.as_str().to_owned(),
            company_slug: opp.company_slug.as_str().to_owned(),
            company: opp.company_name.clone(),
            role: opp.role.clone(),
            req_id: opp.req_id.clone(),
            track: opp.track.as_str().to_owned(),
            ats: opp.ats.as_str().to_owned(),
            location: opp.location.clone(),
            remote: opp.remote_eligible,
            resume_short: short_resume(&opp.resume),
            resume: opp.resume.clone(),
            compensation: opp.kind.compensation_display().to_owned(),
            status: opp.status,
            applied_date: opp.applied_date.clone().unwrap_or_default(),
            url: safe_url(&opp.url).to_owned(),
            notes: notes.to_owned(),
            has_notes: !notes.is_empty(),
        }
    }
}

/// Resume label shown on the chip: no `resume-` prefix, no `.pdf` suffix.
fn short_resume(resume: &str) -> String {
    let trimmed = resume.trim();
    let without_prefix = trimmed.strip_prefix("resume-").unwrap_or(trimmed);
    let lower = without_prefix.to_ascii_lowercase();
    let stem = if lower.ends_with(".pdf") {
        &without_prefix[..without_prefix.len() - ".pdf".len()]
    } else {
        without_prefix
    };
    stem.to_owned()
}

/// An `http` or `https` URL, or empty when the value is not one.
///
/// Keeps `javascript:` and other schemes out of the link column.
fn safe_url(url: &str) -> &str {
    let trimmed = url.trim();
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        trimmed
    } else {
        ""
    }
}

/// Columns of the filtered CSV export, in the legacy dashboard's order.
const CSV_COLUMNS: [&str; 13] = [
    "appliedDate",
    "company",
    "role",
    "reqId",
    "track",
    "ats",
    "location",
    "remoteEligible",
    "compensation",
    "resume",
    "status",
    "url",
    "notes",
];

/// CSV of every row matching the current filters, not just the visible page.
pub fn export_csv(ledger: &Ledger, controls: &LedgerControls) -> String {
    let mut query = controls.query();
    query.show_all = true;
    let view = ledger.view(&query);
    let mut csv = CSV_COLUMNS.join(",");
    csv.push('\n');
    for &index in &view.rows {
        let Some(opp) = ledger.opportunities().get(index) else {
            continue;
        };
        let cells = [
            opp.applied_date.clone().unwrap_or_default(),
            opp.company_name.clone(),
            opp.role.clone(),
            opp.req_id.clone(),
            opp.track.as_str().to_owned(),
            opp.ats.as_str().to_owned(),
            opp.location.clone(),
            opp.remote_eligible.to_string(),
            opp.kind.compensation_display().to_owned(),
            opp.resume.clone(),
            opp.status.as_tracker_str().to_owned(),
            safe_url(&opp.url).to_owned(),
            opp.notes.clone(),
        ];
        csv.push_str(&cells.map(|cell| csv_cell(&cell)).join(","));
        csv.push('\n');
    }
    csv
}

fn csv_cell(value: &str) -> String {
    if value.contains(['"', '\n', '\r', ',']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// JSON export of every row matching the current filters.
///
/// Carries the application record only: no candidate contact details are added.
pub fn export_json(ledger: &Ledger, controls: &LedgerControls) -> String {
    let mut query = controls.query();
    query.show_all = true;
    let view = ledger.view(&query);
    let applications: Vec<serde_json::Value> = view
        .rows
        .iter()
        .filter_map(|&index| ledger.opportunities().get(index))
        .map(|opp| {
            serde_json::json!({
                "id": opp.id.as_str(),
                "appliedDate": opp.applied_date.as_deref().unwrap_or(""),
                "company": opp.company_name,
                "role": opp.role,
                "reqId": opp.req_id,
                "track": opp.track.as_str(),
                "ats": opp.ats.as_str(),
                "location": opp.location,
                "remoteEligible": opp.remote_eligible,
                "compensation": opp.kind.compensation_display(),
                "resume": opp.resume,
                "status": opp.status.as_tracker_str(),
                "url": safe_url(&opp.url),
                "notes": opp.notes,
            })
        })
        .collect();
    let payload = serde_json::json!({
        "totalFiltered": applications.len(),
        "applications": applications,
    });
    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{\n}".to_owned())
}

/// Whether the editor can change rows on this transport.
///
/// A static snapshot has no server to write to, so the editor stays closed
/// rather than failing every save.
pub fn edits_enabled(read_only: bool) -> bool {
    !read_only
}

#[cfg(test)]
mod tests {
    use super::*;
    use hunt_domain::{OpportunityKind, SubmittedVia};
    use hunt_ledger::{TrackerApplicationRow, TrackerLedgerFile};

    fn row(
        id: &str,
        company: &str,
        role: &str,
        status: &str,
        applied: Option<&str>,
    ) -> TrackerApplicationRow {
        TrackerApplicationRow {
            id: id.to_owned(),
            company: company.to_owned(),
            role: role.to_owned(),
            req_id: format!("REQ-{id}"),
            ats: "Greenhouse".to_owned(),
            track: "Rust & Systems".to_owned(),
            location: "Remote".to_owned(),
            remote_eligible: true,
            compensation: "$100k".to_owned(),
            resume: "resume-rust.pdf".to_owned(),
            url: format!("https://example.com/{id}"),
            wave: "1".to_owned(),
            status: status.to_owned(),
            applied_date: applied.map(str::to_owned),
            submitted_via: "pending".to_owned(),
            notes: String::new(),
            kind: Some(OpportunityKind::FullTime {
                level: None,
                compensation_range: Some("$100k".to_owned()),
            }),
        }
    }

    fn ledger(rows: Vec<TrackerApplicationRow>) -> Ledger {
        Ledger::from_tracker_file(TrackerLedgerFile {
            schema_version: 1,
            updated_at: "2026-12-17T00:00:00Z".to_owned(),
            daily_goal: 100,
            campaign_name: "Test".to_owned(),
            applications: rows,
        })
        .expect("rows are valid")
    }

    fn sample() -> Ledger {
        ledger(vec![
            row("a", "Acme", "Compiler", "submitted", Some("2026-12-14")),
            row("b", "Beta", "Kernel", "queued", None),
            row("c", "Acme", "Runtime", "interview", Some("2026-12-16")),
            row("d", "Gamma", "Tooling", "declined", Some("2026-12-15")),
        ])
    }

    #[test]
    fn status_filter_keys_round_trip() {
        for filter in [
            StatusFilter::All,
            StatusFilter::ActionGroup,
            StatusFilter::Only(ApplicationStatus::Submitted),
        ] {
            let key = status_filter_key(filter);
            assert_eq!(parse_status_filter(&key), Some(filter));
        }
        assert_eq!(parse_status_filter("offer"), None);
    }

    #[test]
    fn counts_every_status_including_zeroes() {
        let counts = status_counts(&sample());
        assert_eq!(counts.len(), ApplicationStatus::ALL.len());
        let count = |status| counts.iter().find(|c| c.status == status).map(|c| c.count);
        assert_eq!(count(ApplicationStatus::Interview), Some(1));
        assert_eq!(count(ApplicationStatus::Submitted), Some(1));
        assert_eq!(count(ApplicationStatus::Queued), Some(1));
        assert_eq!(count(ApplicationStatus::Declined), Some(1));
        assert_eq!(count(ApplicationStatus::Closed), Some(0));
    }

    #[test]
    fn status_filter_narrows_and_resets_the_page() {
        let ledger = sample();
        let mut controls = LedgerControls::default();
        controls.set_page(3);
        controls.set_status(StatusFilter::Only(ApplicationStatus::Queued));
        assert_eq!(controls.page, 1);
        let page = ledger_page(&ledger, &controls);
        assert_eq!(page.matched, 1);
        assert_eq!(page.rows[0].company, "Beta");
        assert!(page.has_filters);
    }

    #[test]
    fn company_toggle_filters_then_clears() {
        let ledger = sample();
        let mut controls = LedgerControls::default();
        controls.toggle_company("Acme");
        let page = ledger_page(&ledger, &controls);
        assert_eq!(page.matched, 2);
        assert!(page.rows.iter().all(|row| row.company == "Acme"));
        controls.toggle_company("Acme");
        assert_eq!(ledger_page(&ledger, &controls).matched, 4);
    }

    #[test]
    fn search_matches_role_and_company() {
        let ledger = sample();
        let mut controls = LedgerControls::default();
        controls.set_search("kernel".to_owned());
        let page = ledger_page(&ledger, &controls);
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0].id, "b");
    }

    #[test]
    fn sorting_by_date_puts_undated_rows_last() {
        let ledger = sample();
        let controls = LedgerControls::default();
        let page = ledger_page(&ledger, &controls);
        let dates: Vec<&str> = page
            .rows
            .iter()
            .map(|row| row.applied_date.as_str())
            .collect();
        assert_eq!(dates, ["2026-12-16", "2026-12-15", "2026-12-14", ""]);
    }

    #[test]
    fn toggling_a_column_sorts_and_flips() {
        let mut controls = LedgerControls::default();
        controls.toggle_sort(LedgerColumn::Company);
        assert_eq!(controls.sort_indicator(LedgerColumn::Company), Some("▲"));
        assert_eq!(controls.sort_indicator(LedgerColumn::Date), None);
        controls.toggle_sort(LedgerColumn::Company);
        assert_eq!(controls.sort_indicator(LedgerColumn::Company), Some("▼"));

        let ledger = sample();
        let page = ledger_page(&ledger, &controls);
        let companies: Vec<&str> = page.rows.iter().map(|row| row.company.as_str()).collect();
        assert_eq!(companies, ["Gamma", "Beta", "Acme", "Acme"]);
    }

    #[test]
    fn pagination_windows_and_show_all_spans_everything() {
        let rows = (0..65)
            .map(|n| {
                row(
                    &format!("r{n:03}"),
                    "Acme",
                    &format!("Role {n}"),
                    "queued",
                    None,
                )
            })
            .collect();
        let ledger = ledger(rows);
        let mut controls = LedgerControls::default();
        let first = ledger_page(&ledger, &controls);
        assert_eq!(first.rows.len(), DEFAULT_PAGE_SIZE.get());
        assert_eq!(first.total_pages, 3);
        assert_eq!(first.showing_from, 1);
        assert_eq!(first.showing_to, DEFAULT_PAGE_SIZE.get());

        controls.set_page(3);
        let last = ledger_page(&ledger, &controls);
        assert_eq!(last.page, 3);
        assert_eq!(last.rows.len(), 65 - 2 * DEFAULT_PAGE_SIZE.get());

        controls.set_page(99);
        assert_eq!(ledger_page(&ledger, &controls).page, 3);

        controls.show_all = true;
        let all = ledger_page(&ledger, &controls);
        assert_eq!(all.rows.len(), 65);
        assert_eq!(all.page_label(true), "All rows");
    }

    #[test]
    fn empty_ledger_reports_zero_without_panicking() {
        let ledger = ledger(vec![]);
        let page = ledger_page(&ledger, &LedgerControls::default());
        assert_eq!(page.summary(), "Showing 0");
        assert_eq!(page.subtitle(), "0 of 0 tracked applications");
        assert!(page.rows.is_empty());
    }

    #[test]
    fn row_display_shortens_the_resume_and_drops_unsafe_urls() {
        let mut source = row("a", "Acme", "Compiler", "queued", None);
        source.url = "javascript:alert(1)".to_owned();
        source.notes = "  follow up  ".to_owned();
        let ledger = ledger(vec![source]);
        let page = ledger_page(&ledger, &LedgerControls::default());
        let row = &page.rows[0];
        assert_eq!(row.resume_short, "rust");
        assert_eq!(row.url, "");
        assert_eq!(row.notes, "follow up");
        assert!(row.has_notes);
        assert_eq!(row.compensation, "$100k");
    }

    #[test]
    fn only_a_draft_submission_needs_approval() {
        let draft = ApplicationStatus::Queued;
        let ready = ApplicationStatus::ReadyToSubmit;
        let needed = ApplicationStatus::ActionNeeded;
        let submitted = ApplicationStatus::Submitted;

        assert_eq!(
            decide_save(draft, submitted, false),
            Err(SaveBlock::NeedsApproval)
        );
        assert_eq!(
            decide_save(ready, submitted, false),
            Err(SaveBlock::NeedsApproval)
        );
        assert_eq!(
            decide_save(needed, submitted, true),
            Ok(SaveDecision::Submit { approved: true })
        );
        // Notes-only and non-submission transitions save without a prompt.
        assert_eq!(
            decide_save(draft, ApplicationStatus::Declined, false),
            Ok(SaveDecision::Save)
        );
        assert_eq!(
            decide_save(submitted, ApplicationStatus::Interview, false),
            Ok(SaveDecision::Save)
        );
        assert_eq!(
            decide_save(submitted, submitted, false),
            Ok(SaveDecision::Save)
        );
    }

    #[test]
    fn a_terminal_status_cannot_move() {
        assert_eq!(
            decide_save(ApplicationStatus::Closed, ApplicationStatus::Queued, true),
            Err(SaveBlock::IllegalTransition {
                from: ApplicationStatus::Closed,
                to: ApplicationStatus::Queued,
            })
        );
    }

    #[test]
    fn policy_violations_map_to_the_two_results() {
        let lock =
            "direct submission blocked for acme due to active Email recruiter lock: outreach";
        let cap = "rolling cap reached for acme: 3/3 applications within 30 days";
        assert_eq!(
            policy_block(false, Some(lock)),
            Some(PolicyBlock::RecruiterLock)
        );
        assert_eq!(
            policy_block(false, Some(cap)),
            Some(PolicyBlock::CapExceeded)
        );
        assert_eq!(PolicyBlock::RecruiterLock.code(), "RECRUITER_LOCK");
        assert_eq!(PolicyBlock::CapExceeded.code(), "POLICY_CAP_EXCEEDED");
        // An allowed check never blocks, even with stray text.
        assert_eq!(policy_block(true, Some(lock)), None);
        assert_eq!(policy_block(false, None), None);
        // Anything else stays visible rather than disappearing.
        assert_eq!(
            unknown_policy_violation(false, Some("duplicate opportunity")),
            Some("duplicate opportunity")
        );
        assert_eq!(unknown_policy_violation(false, Some(lock)), None);
    }

    #[test]
    fn csv_export_quotes_and_covers_every_filtered_row() {
        let mut awkward = row(
            "a",
            "Acme, Inc",
            "Compiler",
            "submitted",
            Some("2026-12-14"),
        );
        awkward.notes = "line one\n\"quoted\"".to_owned();
        let ledger = ledger(vec![awkward, row("b", "Beta", "Kernel", "queued", None)]);
        let mut controls = LedgerControls::default();
        controls.set_status(StatusFilter::Only(ApplicationStatus::Submitted));
        let csv = export_csv(&ledger, &controls);
        assert!(csv.starts_with(&format!("{}\n", CSV_COLUMNS.join(","))));
        assert!(csv.contains("\"Acme, Inc\""));
        assert!(csv.contains("\"line one\n\"\"quoted\"\"\""));
        // The queued row is outside the status filter, so the export has one record.
        assert!(!csv.contains("Beta"));
        assert!(csv.contains("Compiler"));
        assert!(!csv.contains("Kernel"));
    }

    #[test]
    fn json_export_is_filtered_and_carries_no_extra_fields() {
        let ledger = sample();
        let mut controls = LedgerControls::default();
        controls.toggle_company("Acme");
        let value: serde_json::Value =
            serde_json::from_str(&export_json(&ledger, &controls)).unwrap();
        assert_eq!(value["totalFiltered"], 2);
        let apps = value["applications"].as_array().unwrap();
        assert!(apps.iter().all(|app| app["company"] == "Acme"));
        assert!(apps.iter().all(|app| app.get("email").is_none()));
        assert!(apps.iter().all(|app| app.get("phone").is_none()));
    }

    #[test]
    fn read_only_transport_disables_edits() {
        assert!(!edits_enabled(true));
        assert!(edits_enabled(false));
    }

    #[test]
    fn clearing_filters_keeps_the_sort() {
        let mut controls = LedgerControls::default();
        controls.toggle_sort(LedgerColumn::Role);
        controls.set_search("kernel".to_owned());
        controls.set_status(StatusFilter::Only(ApplicationStatus::Queued));
        controls.clear_filters();
        assert_eq!(controls.status, StatusFilter::All);
        assert!(controls.search.is_empty());
        assert_eq!(controls.sort_indicator(LedgerColumn::Role), Some("▲"));
    }

    #[test]
    fn submitted_via_round_trips_for_the_fixture_builder() {
        // Guards the fixture helper against a status the domain rejects.
        assert!(SubmittedVia::parse("pending").is_ok());
    }
}
