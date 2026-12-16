#![forbid(unsafe_code)]

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::num::NonZeroUsize;

use hunt_domain::{ApplicationStatus, AtsPlatform, DomainError, Opportunity, RoleTrack};
use serde::{Deserialize, Serialize};

use crate::Ledger;

/// Ledger rows per page when the dashboard paginates.
pub const DEFAULT_PAGE_SIZE: NonZeroUsize = match NonZeroUsize::new(30) {
    Some(size) => size,
    None => unreachable!(),
};

/// Which lifecycle statuses the ledger table shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum StatusFilter {
    #[default]
    All,
    /// `ready_to_submit` and `action_needed` together, the dashboard's "Ready/Action" group.
    ActionGroup,
    Only(ApplicationStatus),
}

impl StatusFilter {
    pub fn matches(self, status: ApplicationStatus) -> bool {
        match self {
            Self::All => true,
            Self::ActionGroup => matches!(
                status,
                ApplicationStatus::ReadyToSubmit | ApplicationStatus::ActionNeeded
            ),
            Self::Only(only) => status == only,
        }
    }
}

impl TryFrom<String> for StatusFilter {
    type Error = DomainError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        match raw.as_str() {
            "all" => Ok(Self::All),
            "action_group" => Ok(Self::ActionGroup),
            other => ApplicationStatus::parse_tracker_str(other).map(Self::Only),
        }
    }
}

impl From<StatusFilter> for String {
    fn from(filter: StatusFilter) -> Self {
        match filter {
            StatusFilter::All => "all".to_owned(),
            StatusFilter::ActionGroup => "action_group".to_owned(),
            StatusFilter::Only(status) => status.as_tracker_str().to_owned(),
        }
    }
}

/// Ledger table column the rows are ordered by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SortKey {
    #[default]
    AppliedDate,
    Company,
    Role,
    Track,
    Ats,
    Location,
    Resume,
    Status,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SortDir {
    Asc,
    #[default]
    Desc,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerSort {
    pub key: SortKey,
    pub dir: SortDir,
}

/// The dashboard's ledger filters, sort order and page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LedgerQuery {
    /// Case-insensitive substring over company, role, req ID, location, resume, notes, wave,
    /// ATS and track.
    #[serde(default)]
    pub search: String,
    pub status: StatusFilter,
    #[serde(default)]
    pub track: Option<RoleTrack>,
    #[serde(default)]
    pub ats: Option<AtsPlatform>,
    #[serde(default)]
    pub company: Option<String>,
    pub sort: LedgerSort,
    /// One-based page number; out-of-range pages clamp to the nearest page.
    pub page: usize,
    pub page_size: NonZeroUsize,
    pub show_all: bool,
}

impl Default for LedgerQuery {
    fn default() -> Self {
        Self {
            search: String::new(),
            status: StatusFilter::All,
            track: None,
            ats: None,
            company: None,
            sort: LedgerSort::default(),
            page: 1,
            page_size: DEFAULT_PAGE_SIZE,
            show_all: false,
        }
    }
}

impl LedgerQuery {
    /// Whether any filter narrows the ledger, so the dashboard offers "clear filters".
    pub fn has_filters(&self) -> bool {
        !self.search.trim().is_empty()
            || self.status != StatusFilter::All
            || self.track.is_some()
            || self.ats.is_some()
            || self.company.is_some()
    }

    fn matches(&self, opp: &Opportunity, needle: &str) -> bool {
        self.status.matches(opp.status)
            && self.track.is_none_or(|track| opp.track == track)
            && self.ats.is_none_or(|ats| opp.ats == ats)
            && self
                .company
                .as_deref()
                .is_none_or(|company| opp.company_name == company)
            && (needle.is_empty() || search_blob(opp).contains(needle))
    }
}

/// Distinct values offered by the track, ATS and company dropdowns, sorted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FilterOptions {
    pub tracks: Vec<String>,
    pub ats: Vec<String>,
    pub companies: Vec<String>,
}

/// The filtered, sorted and paginated ledger table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerView {
    /// Every matching row as an index into [`Ledger::opportunities`], in display order.
    pub rows: Vec<usize>,
    /// Number of opportunities before filtering.
    pub total: usize,
    /// The requested page clamped to `1..=total_pages`.
    pub page: usize,
    pub total_pages: usize,
    /// The visible window is `rows[start..end]`.
    pub start: usize,
    pub end: usize,
    pub has_filters: bool,
    pub options: FilterOptions,
}

impl LedgerView {
    /// Indices of the rows on the current page.
    pub fn page_rows(&self) -> &[usize] {
        &self.rows[self.start..self.end]
    }
}

impl Ledger {
    /// Applies the dashboard filters, sort order and pagination to the ledger.
    pub fn view(&self, query: &LedgerQuery) -> LedgerView {
        let opportunities = self.opportunities();
        let needle = query.search.trim().to_lowercase();
        let mut rows: Vec<usize> = opportunities
            .iter()
            .enumerate()
            .filter(|(_, opp)| query.matches(opp, &needle))
            .map(|(index, _)| index)
            .collect();
        rows.sort_by(|&a, &b| compare(&opportunities[a], &opportunities[b], query.sort));

        let page_size = query.page_size.get();
        let total_pages = rows.len().div_ceil(page_size).max(1);
        let page = query.page.clamp(1, total_pages);
        let (start, end) = if query.show_all {
            (0, rows.len())
        } else {
            let start = (page - 1) * page_size;
            (start, rows.len().min(start + page_size))
        };

        LedgerView {
            total: opportunities.len(),
            page,
            total_pages,
            start,
            end,
            has_filters: query.has_filters(),
            options: filter_options(opportunities),
            rows,
        }
    }
}

fn search_blob(opp: &Opportunity) -> String {
    [
        opp.company_name.as_str(),
        &opp.role,
        &opp.req_id,
        &opp.location,
        &opp.resume,
        &opp.notes,
        &opp.wave,
        opp.ats.as_str(),
        opp.track.as_str(),
    ]
    .join(" ")
    .to_lowercase()
}

fn compare(a: &Opportunity, b: &Opportunity, sort: LedgerSort) -> Ordering {
    let directed = |ordering: Ordering| match sort.dir {
        SortDir::Asc => ordering,
        SortDir::Desc => ordering.reverse(),
    };
    let text = |pick: fn(&Opportunity) -> &str| {
        directed(pick(a).to_lowercase().cmp(&pick(b).to_lowercase()))
    };
    match sort.key {
        SortKey::Status => directed(a.status.sort_rank().cmp(&b.status.sort_rank())),
        // Undated rows sort last in both directions; same-day rows fall back to lifecycle order.
        SortKey::AppliedDate => match (a.applied_date.as_deref(), b.applied_date.as_deref()) {
            (da, db) if da == db => a.status.sort_rank().cmp(&b.status.sort_rank()),
            (None, _) => Ordering::Greater,
            (_, None) => Ordering::Less,
            (Some(da), Some(db)) => directed(da.cmp(db)),
        },
        SortKey::Company => text(|o| &o.company_name),
        SortKey::Role => text(|o| &o.role),
        SortKey::Track => text(|o| o.track.as_str()),
        SortKey::Ats => text(|o| o.ats.as_str()),
        SortKey::Location => text(|o| &o.location),
        SortKey::Resume => text(|o| &o.resume),
    }
}

fn filter_options(opportunities: &[Opportunity]) -> FilterOptions {
    let distinct = |pick: fn(&Opportunity) -> &str| -> Vec<String> {
        opportunities
            .iter()
            .map(pick)
            .filter(|value| !value.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    FilterOptions {
        tracks: distinct(|o| o.track.as_str()),
        ats: distinct(|o| o.ats.as_str()),
        companies: distinct(|o| &o.company_name),
    }
}
