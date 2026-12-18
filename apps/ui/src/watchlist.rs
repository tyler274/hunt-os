//! Company Watchlist view state.
//!
//! The browser shell renders this module's state. Loading, adding, removing, and
//! scanning go through `hunt-api`'s typed watchlist routes; this module only
//! decides what a loaded watchlist means: which companies and postings the
//! filters keep, whether a scan stopped on a login, MFA, CAPTCHA, or anti-bot
//! challenge, and whether a posting's company is under a recruiter lock or a
//! rolling cap. A static snapshot has no watchlist export, so the tab stays
//! read-only and never renders the private notes the local server keeps.

use hunt_api::{DiscoveredPosting, WatchedCompany, WatchlistSummary};

/// Company-list filters, matching the Watchlist filter pills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompanyFilter {
    #[default]
    All,
    HasNew,
    High,
    Workday,
    Ashby,
    Greenhouse,
}

impl CompanyFilter {
    pub const ALL: [CompanyFilter; 6] = [
        Self::All,
        Self::HasNew,
        Self::High,
        Self::Workday,
        Self::Ashby,
        Self::Greenhouse,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::HasNew => "Has New",
            Self::High => "High Priority",
            Self::Workday => "Workday",
            Self::Ashby => "Ashby",
            Self::Greenhouse => "Greenhouse",
        }
    }

    pub fn matches(self, company: &WatchedCompany) -> bool {
        match self {
            Self::All => true,
            Self::HasNew => company.new_count > 0,
            Self::High => company.priority == "high",
            Self::Workday => company.ats == "workday",
            Self::Ashby => company.ats == "ashby",
            Self::Greenhouse => company.ats == "greenhouse",
        }
    }

    /// The company-filter `<select>` values.
    pub fn parse(value: &str) -> Self {
        match value {
            "has_new" => Self::HasNew,
            "high" => Self::High,
            "workday" => Self::Workday,
            "ashby" => Self::Ashby,
            "greenhouse" => Self::Greenhouse,
            _ => Self::All,
        }
    }
}

/// ATS filter vocabulary the company toolbar exposes. `CompanyFilter` owns the
/// matching; this names the platforms the select offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtsFilter {
    Workday,
    Ashby,
    Greenhouse,
}

/// Discovered-posting status filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PostingFilter {
    #[default]
    New,
    All,
    Queued,
    Applied,
    Dismissed,
}

impl PostingFilter {
    pub const ALL: [PostingFilter; 5] = [
        Self::New,
        Self::All,
        Self::Queued,
        Self::Applied,
        Self::Dismissed,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::New => "New Postings",
            Self::All => "All Postings",
            Self::Queued => "Queued",
            Self::Applied => "Already Applied",
            Self::Dismissed => "Dismissed",
        }
    }

    /// The posting-filter `<select>` values.
    pub fn parse(value: &str) -> Self {
        match value {
            "all" => Self::All,
            "queued" => Self::Queued,
            "applied" => Self::Applied,
            "dismissed" => Self::Dismissed,
            _ => Self::New,
        }
    }

    pub fn matches(self, posting: &DiscoveredPosting) -> bool {
        match self {
            Self::All => true,
            Self::New => posting.status == "new",
            Self::Queued => posting.status == "queued",
            Self::Applied => posting.status == "applied",
            Self::Dismissed => posting.status == "dismissed",
        }
    }
}

/// Why a scan stopped instead of reading a board.
///
/// A login wall, an MFA prompt, a CAPTCHA, or an anti-bot challenge is a block
/// the operator has to clear by hand. The scan names it and does not continue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanBlock {
    Login,
    Mfa,
    Captcha,
    AntiBot,
}

impl ScanBlock {
    pub const LOGIN: &'static str = "LOGIN";
    pub const MFA: &'static str = "MFA";
    pub const CAPTCHA: &'static str = "CAPTCHA";
    pub const ANTI_BOT: &'static str = "ANTI_BOT";

    pub fn code(self) -> &'static str {
        match self {
            Self::Login => Self::LOGIN,
            Self::Mfa => Self::MFA,
            Self::Captcha => Self::CAPTCHA,
            Self::AntiBot => Self::ANTI_BOT,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Mfa => "MFA",
            Self::Captcha => "CAPTCHA",
            Self::AntiBot => "anti-bot challenge",
        }
    }
}

/// A scan the server refused to finish because a challenge stood in the way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedScan {
    pub company: String,
    pub block: ScanBlock,
    pub detail: String,
}

impl BlockedScan {
    /// The status line the tab shows, naming the company and the block.
    pub fn message(&self) -> String {
        format!(
            "Scan of {} stopped: the board returned a {} challenge ({}). Clear it by hand; scanning does not continue.",
            self.company,
            self.block.label(),
            self.block.code()
        )
    }
}

/// Classifies a scan's skip reason or error as a challenge block.
///
/// `None` for an ordinary skip (an ATS the scanner does not read, a board with
/// nothing to diff) so the tab reports that as a skip instead of a block.
pub fn scan_block(reason: &str) -> Option<ScanBlock> {
    let lower = reason.to_ascii_lowercase();
    if lower.contains("captcha") {
        Some(ScanBlock::Captcha)
    } else if lower.contains("anti-bot") || lower.contains("antibot") || lower.contains("anti_bot")
    {
        Some(ScanBlock::AntiBot)
    } else if lower.contains("mfa")
        || lower.contains("multi-factor")
        || lower.contains("two-factor")
        || lower.contains("2fa")
    {
        Some(ScanBlock::Mfa)
    } else if lower.contains("login")
        || lower.contains("sign in")
        || lower.contains("sign-in")
        || lower.contains("authenticate")
    {
        Some(ScanBlock::Login)
    } else {
        None
    }
}

/// A scan result reduced to what the tab needs: a block stops everything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanVerdict {
    Scanned,
    Skipped { reason: String },
    Failed { error: String },
    Blocked(BlockedScan),
}

/// Reads one company's scan result.
///
/// A challenge named in either the skip reason or the error is a block, and it
/// wins over the status the server reported.
pub fn scan_verdict(company: &str, status: &str, skipped_reason: &str, error: &str) -> ScanVerdict {
    for detail in [skipped_reason, error] {
        if let Some(block) = scan_block(detail) {
            return ScanVerdict::Blocked(BlockedScan {
                company: company.to_owned(),
                block,
                detail: detail.to_owned(),
            });
        }
    }
    match status {
        "skipped" => ScanVerdict::Skipped {
            reason: skipped_reason.to_owned(),
        },
        "failed" => ScanVerdict::Failed {
            error: error.to_owned(),
        },
        _ => ScanVerdict::Scanned,
    }
}

/// One posting whose company a policy check should look at.
///
/// `company` is the company's slug, which is what `GET /api/policy-check` parses.
/// `opportunity` is the posting's own id, so the check asks about this posting
/// rather than an application that does not exist yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicySubject {
    pub company_id: String,
    pub company: String,
    pub opportunity: String,
}

/// Companies with a new posting, and the posting the policy route can check.
///
/// A company whose slug or postings give no valid identifier is left out: the
/// route would reject the check, and a rejected check is not evidence of a hold.
pub fn policy_subjects(
    companies: &[WatchedCompany],
    postings: &[DiscoveredPosting],
) -> Vec<PolicySubject> {
    companies
        .iter()
        .filter(|company| company.new_count > 0)
        .filter_map(|company| {
            let posting = postings.iter().find(|posting| {
                posting.company_id == company.id && posting.status == "new" && valid_id(&posting.id)
            })?;
            let company_slug =
                policy_company(&company.slug).or_else(|| policy_company(&company.name))?;
            Some(PolicySubject {
                company_id: company.id.clone(),
                company: company_slug,
                opportunity: posting.id.clone(),
            })
        })
        .collect()
}

/// A company slug `GET /api/policy-check` will accept, or `None`.
fn policy_company(raw: &str) -> Option<String> {
    let slug = raw.trim().to_ascii_lowercase();
    if slug.is_empty() || !slug.chars().all(valid_slug_char) {
        None
    } else {
        Some(slug)
    }
}

fn valid_id(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty() && trimmed.chars().all(valid_slug_char)
}

fn valid_slug_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')
}

/// Why a discovered posting is listed but not offered for the apply queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostingHold {
    RecruiterLock,
    CapExceeded,
}

impl PostingHold {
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
                "RECRUITER_LOCK: a recruiter lock is active for this company, so this posting is not queued."
            }
            Self::CapExceeded => {
                "POLICY_CAP_EXCEEDED: this company is at its rolling application cap, so this posting is not queued."
            }
        }
    }

    /// Short badge text for a held posting.
    pub fn label(self) -> &'static str {
        match self {
            Self::RecruiterLock => Self::RECRUITER_LOCK,
            Self::CapExceeded => Self::POLICY_CAP_EXCEEDED,
        }
    }

    /// Reads a `GET /api/policy-check` violation into the hold it places.
    ///
    /// `None` when the check allowed the company or the violation is neither a
    /// recruiter lock nor a rolling cap. An `allowed: false` result with no
    /// recognized violation is not a hold either.
    pub fn from_violation(violation: Option<&str>) -> Option<Self> {
        posting_hold(false, violation)
    }
}

/// Reads a `GET /api/policy-check` result into the hold it places on a posting.
///
/// `None` when the check allowed the company or the violation is neither a
/// recruiter lock nor a rolling cap.
pub fn posting_hold(allowed: bool, violation: Option<&str>) -> Option<PostingHold> {
    if allowed {
        return None;
    }
    let violation = violation.unwrap_or("");
    if violation.contains("recruiter lock") {
        Some(PostingHold::RecruiterLock)
    } else if violation.contains("rolling cap") {
        Some(PostingHold::CapExceeded)
    } else {
        None
    }
}

/// One watched company as the list renders it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanyRow {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub ats: String,
    pub ats_label: String,
    pub priority: String,
    pub watch_enabled: bool,
    pub new_count: usize,
    pub open_count: usize,
    pub applied_count: usize,
    pub last_scanned_at: String,
    /// Private notes. Empty in a static snapshot, which never receives them.
    pub notes: String,
}

/// One discovered posting as the list renders it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostingRow {
    pub id: String,
    pub company_id: String,
    pub company_name: String,
    pub title: String,
    pub location: String,
    pub req_id: String,
    pub url: String,
    pub ats: String,
    pub status: String,
    pub is_new: bool,
    pub queueable: bool,
    pub hold: Option<PostingHold>,
}

/// Summary figures for the strip above the lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WatchlistStats {
    pub companies: usize,
    pub enabled: usize,
    pub new_postings: usize,
    pub open_tracked: usize,
}

impl WatchlistStats {
    pub fn from_summary(summary: &WatchlistSummary) -> Self {
        Self {
            companies: summary.total_companies,
            enabled: summary.enabled_companies,
            new_postings: summary.total_new,
            open_tracked: summary.total_open,
        }
    }
}

/// The watchlist tab's whole view state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchlistView {
    pub read_only: bool,
    pub stats: WatchlistStats,
    pub companies: Vec<CompanyRow>,
    pub postings: Vec<PostingRow>,
    /// Set when the latest scan stopped on a challenge. Scanning does not continue.
    pub blocked: Option<BlockedScan>,
}

impl WatchlistView {
    pub fn empty(read_only: bool) -> Self {
        Self {
            read_only,
            stats: WatchlistStats::default(),
            companies: Vec::new(),
            postings: Vec::new(),
            blocked: None,
        }
    }
}

/// Display label for an ATS slug.
pub fn ats_label(ats: &str) -> String {
    match ats {
        "greenhouse" => "Greenhouse".to_owned(),
        "ashby" => "Ashby".to_owned(),
        "lever" => "Lever".to_owned(),
        "workday" => "Workday CXS".to_owned(),
        "icims" => "iCIMS".to_owned(),
        "oracle" => "Oracle / Taleo".to_owned(),
        "custom" => "Custom".to_owned(),
        _ => "Unknown".to_owned(),
    }
}

/// Companies the active filter and search keep, in server order.
pub fn visible_companies<'a>(
    companies: &'a [WatchedCompany],
    filter: CompanyFilter,
    query: &str,
) -> Vec<&'a WatchedCompany> {
    let query = query.trim().to_ascii_lowercase();
    companies
        .iter()
        .filter(|company| filter.matches(company))
        .filter(|company| company_matches(company, &query))
        .collect()
}

fn company_matches(company: &WatchedCompany, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    company.name.to_ascii_lowercase().contains(query)
        || company.slug.to_ascii_lowercase().contains(query)
        || company.ats.to_ascii_lowercase().contains(query)
        || company.keyword_filter.to_ascii_lowercase().contains(query)
        || company.board_token.to_ascii_lowercase().contains(query)
}

/// Postings the status filter and search keep.
///
/// `holds` names the companies a policy check placed a hold on. A held company's
/// posting stays in the list and is marked not queueable.
pub fn visible_postings(
    postings: &[DiscoveredPosting],
    filter: PostingFilter,
    query: &str,
    holds: &[(String, PostingHold)],
) -> Vec<PostingRow> {
    let query = query.trim().to_ascii_lowercase();
    postings
        .iter()
        .filter(|posting| filter.matches(posting))
        .filter(|posting| posting_matches(posting, &query))
        .map(|posting| posting_row(posting, hold_for(&posting.company_id, holds)))
        .collect()
}

fn posting_matches(posting: &DiscoveredPosting, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    posting.company_name.to_ascii_lowercase().contains(query)
        || posting.title.to_ascii_lowercase().contains(query)
        || posting.req_id.to_ascii_lowercase().contains(query)
        || posting.location.to_ascii_lowercase().contains(query)
}

fn hold_for(company_id: &str, holds: &[(String, PostingHold)]) -> Option<PostingHold> {
    holds
        .iter()
        .find(|(id, _)| id == company_id)
        .map(|(_, hold)| *hold)
}

pub fn company_row(company: &WatchedCompany, read_only: bool) -> CompanyRow {
    CompanyRow {
        id: company.id.clone(),
        name: company.name.clone(),
        slug: company.slug.clone(),
        ats: company.ats.clone(),
        ats_label: ats_label(&company.ats),
        priority: company.priority.clone(),
        watch_enabled: company.watch_enabled,
        new_count: company.new_count,
        open_count: company.open_count,
        applied_count: company.applied_count,
        last_scanned_at: company.last_scanned_at.clone().unwrap_or_default(),
        // A static snapshot never carries private notes, and the read-only tab
        // does not render them even if a payload included some.
        notes: if read_only {
            String::new()
        } else {
            company.notes.clone()
        },
    }
}

fn posting_row(posting: &DiscoveredPosting, hold: Option<PostingHold>) -> PostingRow {
    PostingRow {
        id: posting.id.clone(),
        company_id: posting.company_id.clone(),
        company_name: posting.company_name.clone(),
        title: posting.title.clone(),
        location: posting.location.clone(),
        req_id: posting.req_id.clone(),
        url: posting.url.clone(),
        ats: posting.ats.clone(),
        status: posting.status.clone(),
        is_new: posting.status == "new",
        queueable: hold.is_none() && posting.status == "new",
        hold,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn company(
        name: &str,
        ats: &str,
        priority: &str,
        new_count: usize,
        notes: &str,
    ) -> WatchedCompany {
        WatchedCompany {
            id: format!("wc-{name}"),
            name: name.to_owned(),
            slug: name.to_ascii_lowercase(),
            ats: ats.to_owned(),
            board_token: String::new(),
            careers_url: String::new(),
            priority: priority.to_owned(),
            watch_enabled: true,
            keyword_filter: "rust, systems".to_owned(),
            notes: notes.to_owned(),
            applied_count: 1,
            open_count: 3,
            new_count,
            last_scanned_at: Some("2026-12-01".to_owned()),
            created_at: "2026-11-01".to_owned(),
            updated_at: "2026-12-01".to_owned(),
        }
    }

    fn posting(company_id: &str, title: &str, status: &str) -> DiscoveredPosting {
        DiscoveredPosting {
            id: format!("dp-{title}"),
            company_id: company_id.to_owned(),
            company_name: "Acme".to_owned(),
            company_slug: "acme".to_owned(),
            req_id: "R-1".to_owned(),
            title: title.to_owned(),
            location: "Remote".to_owned(),
            remote_eligible: true,
            url: "https://boards.example/r-1".to_owned(),
            ats: "greenhouse".to_owned(),
            status: status.to_owned(),
            first_seen_at: "2026-12-01".to_owned(),
            last_seen_at: "2026-12-02".to_owned(),
        }
    }

    #[test]
    fn company_filter_keeps_new_high_and_ats() {
        let companies = vec![
            company("Acme", "greenhouse", "high", 2, ""),
            company("Globex", "ashby", "normal", 0, ""),
            company("Initech", "workday", "low", 1, ""),
        ];
        assert_eq!(
            visible_companies(&companies, CompanyFilter::All, "").len(),
            3
        );
        assert_eq!(
            visible_companies(&companies, CompanyFilter::HasNew, "")
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Acme", "Initech"]
        );
        assert_eq!(
            visible_companies(&companies, CompanyFilter::High, "")[0].name,
            "Acme"
        );
        assert_eq!(
            visible_companies(&companies, CompanyFilter::Workday, "")[0].name,
            "Initech"
        );
        assert!(visible_companies(&companies, CompanyFilter::All, "glob").len() == 1);
        assert!(visible_companies(&companies, CompanyFilter::All, "rust").len() == 3);
    }

    #[test]
    fn scan_blocked_by_captcha_names_the_block_and_stops() {
        let verdict = scan_verdict("Acme", "skipped", "board returned a CAPTCHA challenge", "");
        let ScanVerdict::Blocked(blocked) = verdict else {
            panic!("expected a block, got {verdict:?}");
        };
        assert_eq!(blocked.block, ScanBlock::Captcha);
        assert_eq!(blocked.block.code(), "CAPTCHA");
        assert!(blocked.message().contains("Acme"));
        assert!(blocked.message().contains("CAPTCHA"));
        assert!(blocked.message().contains("does not continue"));

        assert_eq!(
            scan_block("anti-bot interstitial"),
            Some(ScanBlock::AntiBot)
        );
        assert_eq!(scan_block("MFA prompt required"), Some(ScanBlock::Mfa));
        assert_eq!(
            scan_block("redirected to a login wall"),
            Some(ScanBlock::Login)
        );
        // A challenge named in the error of a failed scan is still a block.
        assert!(matches!(
            scan_verdict("Acme", "failed", "", "403 anti_bot"),
            ScanVerdict::Blocked(_)
        ));
        // An ordinary skip is not a block.
        assert!(matches!(
            scan_verdict("Acme", "skipped", "ATS is not scannable", ""),
            ScanVerdict::Skipped { .. }
        ));
    }

    #[test]
    fn locked_company_posting_is_listed_but_not_queued() {
        let postings = vec![
            posting("wc-acme", "Systems Engineer", "new"),
            posting("wc-globex", "Compiler Engineer", "new"),
        ];
        let holds = vec![("wc-acme".to_owned(), PostingHold::RecruiterLock)];
        let rows = visible_postings(&postings, PostingFilter::New, "", &holds);

        assert_eq!(rows.len(), 2, "a held company's posting stays listed");
        let locked = &rows[0];
        assert_eq!(locked.hold, Some(PostingHold::RecruiterLock));
        assert_eq!(locked.hold.unwrap().code(), "RECRUITER_LOCK");
        assert!(!locked.queueable);
        assert!(rows[1].queueable);

        let capped = vec![("wc-globex".to_owned(), PostingHold::CapExceeded)];
        let rows = visible_postings(&postings, PostingFilter::All, "compiler", &capped);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].hold.unwrap().code(), "POLICY_CAP_EXCEEDED");
        assert!(!rows[0].queueable);
    }

    #[test]
    fn posting_hold_reads_policy_violations() {
        assert_eq!(
            posting_hold(false, Some("recruiter lock active for acme")),
            Some(PostingHold::RecruiterLock)
        );
        assert_eq!(
            posting_hold(false, Some("rolling cap of 3 reached")),
            Some(PostingHold::CapExceeded)
        );
        assert_eq!(posting_hold(true, Some("recruiter lock active")), None);
        assert_eq!(posting_hold(false, Some("something else")), None);
        assert_eq!(posting_hold(false, None), None);
    }

    #[test]
    fn read_only_view_drops_private_notes() {
        let company = company("Acme", "greenhouse", "high", 1, "referral via Sam");
        let live = company_row(&company, false);
        assert_eq!(live.notes, "referral via Sam");
        assert_eq!(live.ats_label, "Greenhouse");
        assert_eq!(live.last_scanned_at, "2026-12-01");

        let snapshot = company_row(&company, true);
        assert!(
            snapshot.notes.is_empty(),
            "a static snapshot must not expose private notes"
        );

        let stats = WatchlistStats::from_summary(&WatchlistSummary {
            total_companies: 4,
            enabled_companies: 3,
            total_new: 2,
            total_open: 9,
            ..WatchlistSummary::default()
        });
        assert_eq!(stats.new_postings, 2);
        assert!(WatchlistView::empty(true).read_only);
    }

    #[test]
    fn posting_filter_splits_statuses() {
        let postings = vec![
            posting("wc-acme", "One", "new"),
            posting("wc-acme", "Two", "queued"),
            posting("wc-acme", "Three", "dismissed"),
        ];
        assert_eq!(
            visible_postings(&postings, PostingFilter::Queued, "", &[]).len(),
            1
        );
        assert_eq!(
            visible_postings(&postings, PostingFilter::All, "", &[]).len(),
            3
        );
        assert!(visible_postings(&postings, PostingFilter::Applied, "", &[]).is_empty());
    }

    #[test]
    fn policy_subject_uses_the_company_slug_and_the_posting_id() {
        let mut locked = company("Acme", "greenhouse", "high", 2, "");
        locked.slug = "acme".to_owned();
        let mut quiet = company("Globex", "ashby", "normal", 0, "");
        quiet.slug = "globex".to_owned();
        let mut acme_posting = posting("wc-Acme", "Systems Engineer", "new");
        acme_posting.id = "dp-acme-systems".to_owned();
        let mut globex_posting = posting("wc-Globex", "Compiler Engineer", "new");
        globex_posting.id = "dp-globex-compiler".to_owned();

        let subjects = policy_subjects(&[locked, quiet], &[acme_posting, globex_posting]);
        assert_eq!(
            subjects.len(),
            1,
            "only a company with a new posting is checked"
        );
        assert_eq!(subjects[0].company_id, "wc-Acme");
        assert_eq!(subjects[0].company, "acme");
        assert_eq!(subjects[0].opportunity, "dp-acme-systems");
    }

    #[test]
    fn policy_subject_skips_a_company_the_route_cannot_check() {
        let mut unnamed = company("Acme", "greenhouse", "high", 1, "");
        unnamed.slug.clear();
        unnamed.name = "!!!".to_owned();
        let postings = vec![posting("wc-Acme", "Systems Engineer", "new")];
        assert!(policy_subjects(&[unnamed], &postings).is_empty());
    }
}
