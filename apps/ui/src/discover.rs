//! Discover tab view state.
//!
//! The browser shell renders this module. Scanning and queueing go through the
//! existing `POST /api/discover` and `POST /api/opportunities/queue` routes.
//! This module decides what a scan result means: which policy guard a row
//! shows, whether a host error is a login, MFA, CAPTCHA, or anti-bot block,
//! and how a 409 queue refusal maps to `RECRUITER_LOCK` or
//! `POLICY_CAP_EXCEEDED`. A static snapshot has no discovery export, so the
//! tab stays read-only and never retries a live scan.

use serde_json::{json, Value};

/// ATS platforms the Discover form offers, in the static tab's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoverAts {
    Greenhouse,
    Ashby,
    Lever,
    SmartRecruiters,
    Workday,
    Usajobs,
}

impl DiscoverAts {
    pub const ALL: [Self; 6] = [
        Self::Greenhouse,
        Self::Ashby,
        Self::Lever,
        Self::SmartRecruiters,
        Self::Workday,
        Self::Usajobs,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Greenhouse => "greenhouse",
            Self::Ashby => "ashby",
            Self::Lever => "lever",
            Self::SmartRecruiters => "smartrecruiters",
            Self::Workday => "workday",
            Self::Usajobs => "usajobs",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Greenhouse => "Greenhouse",
            Self::Ashby => "Ashby",
            Self::Lever => "Lever",
            Self::SmartRecruiters => "SmartRecruiters",
            Self::Workday => "Workday",
            Self::Usajobs => "USAJOBS",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ashby" => Self::Ashby,
            "lever" => Self::Lever,
            "smartrecruiters" => Self::SmartRecruiters,
            "workday" => Self::Workday,
            "usajobs" => Self::Usajobs,
            _ => Self::Greenhouse,
        }
    }
}

/// Where the Discover tab is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiscoverMode {
    #[default]
    Static,
    Live,
    Demo,
}

impl DiscoverMode {
    pub fn pill(self) -> &'static str {
        match self {
            Self::Static => "Static Mode",
            Self::Live => "Live Local ATS",
            Self::Demo => "Demo Discovery Catalog",
        }
    }

    pub fn pill_class(self) -> &'static str {
        match self {
            Self::Static => "pill tabular",
            Self::Live | Self::Demo => "pill pill-vault-unlocked tabular",
        }
    }

    pub fn board_placeholder(self) -> &'static str {
        match self {
            Self::Demo => "helios-silicon",
            Self::Static | Self::Live => "anduril",
        }
    }

    pub fn read_only(self) -> bool {
        matches!(self, Self::Static)
    }
}

/// Engagement kind shown on a discovered role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngagementKind {
    W2FullTime,
    ContractB2b,
}

impl EngagementKind {
    pub fn parse(raw: &str) -> Self {
        if raw.trim() == "contract_b2b" {
            Self::ContractB2b
        } else {
            Self::W2FullTime
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::W2FullTime => "w2_full_time",
            Self::ContractB2b => "contract_b2b",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::W2FullTime => "W-2 Full-Time",
            Self::ContractB2b => "Contract B2B",
        }
    }

    pub fn badge_class(self) -> &'static str {
        match self {
            Self::W2FullTime => "kind-badge kind-w2",
            Self::ContractB2b => "kind-badge kind-b2b",
        }
    }
}

/// Policy guard the host attached to a discovered role, or returned on queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyGuard {
    Allowed,
    RecruiterLock,
    RollingCap,
    AlreadyTracked,
}

impl PolicyGuard {
    pub fn parse(decision: &str, allowed: bool) -> Self {
        match decision.trim() {
            "allowed" => Self::Allowed,
            "blocked_recruiter_lock" => Self::RecruiterLock,
            "blocked_rolling_cap" => Self::RollingCap,
            "already_tracked" => Self::AlreadyTracked,
            _ if allowed => Self::Allowed,
            _ => Self::RollingCap,
        }
    }

    pub fn decision(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::RecruiterLock => "blocked_recruiter_lock",
            Self::RollingCap => "blocked_rolling_cap",
            Self::AlreadyTracked => "already_tracked",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Allowed => "Allowed",
            Self::RecruiterLock => "RecruiterLock",
            Self::RollingCap => "RollingCap",
            Self::AlreadyTracked => "Already Tracked",
        }
    }

    pub fn badge_class(self) -> &'static str {
        match self {
            Self::Allowed => "policy-badge policy-allowed",
            Self::RecruiterLock => "policy-badge policy-blocked_recruiter_lock",
            Self::RollingCap => "policy-badge policy-blocked_rolling_cap",
            Self::AlreadyTracked => "policy-badge policy-already_tracked",
        }
    }

    /// Stable code the queue refusal surfaces. `None` when the row may queue.
    pub fn code(self) -> Option<&'static str> {
        match self {
            Self::Allowed => None,
            Self::RecruiterLock => Some("RECRUITER_LOCK"),
            Self::RollingCap => Some("POLICY_CAP_EXCEEDED"),
            Self::AlreadyTracked => Some("ALREADY_TRACKED"),
        }
    }

    pub fn allowed(self) -> bool {
        matches!(self, Self::Allowed)
    }
}

/// One discovered role, already reduced to what the table renders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoverItem {
    pub id: String,
    pub company: String,
    pub company_slug: String,
    pub role: String,
    pub req_id: String,
    pub ats: String,
    pub location: String,
    pub url: String,
    pub track: String,
    pub engagement: EngagementKind,
    pub policy: PolicyGuard,
    pub policy_reason: String,
}

impl DiscoverItem {
    pub fn key(&self) -> String {
        item_key(&self.company_slug, &self.company, &self.req_id, &self.id)
    }

    pub fn posting_url(&self) -> Option<String> {
        http_url(&self.url)
    }

    pub fn queueable(&self) -> bool {
        self.policy.allowed()
    }
}

/// A successful `POST /api/discover` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoverScan {
    pub mode: String,
    pub ats: String,
    pub board: String,
    pub results: Vec<DiscoverItem>,
}

impl DiscoverScan {
    pub fn allowed_count(&self) -> usize {
        self.results.iter().filter(|item| item.queueable()).count()
    }

    pub fn guarded_count(&self) -> usize {
        self.results.len().saturating_sub(self.allowed_count())
    }

    pub fn status_line(&self) -> String {
        format!(
            "Scanned {} / {} ({} mode): {} role(s) found — {} allowed, {} policy-guarded.",
            self.ats,
            self.board,
            self.mode,
            self.results.len(),
            self.allowed_count(),
            self.guarded_count()
        )
    }
}

/// A challenge that stopped a scan. The view names it and does not retry.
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
            Self::Login => "login gate",
            Self::Mfa => "MFA challenge",
            Self::Captcha => "CAPTCHA",
            Self::AntiBot => "anti-bot challenge",
        }
    }
}

/// Classifies a host scan error as a challenge block.
///
/// `None` for an ordinary failure (a bad board slug, a transport error) so the
/// tab reports that as a failed scan instead of a block.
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

/// Status line for a scan the host refused because a challenge stood in the way.
pub fn scan_blocked_message(ats: &str, board: &str, block: ScanBlock) -> String {
    format!(
        "Scan of {ats} board \"{board}\" stopped: the host returned a {} ({}). Clear it by hand; scanning does not continue.",
        block.label(),
        block.code()
    )
}

/// How a scan attempt ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanOutcome {
    Scanned(DiscoverScan),
    Blocked { message: String },
    Failed { message: String },
}

/// Turns a host scan error into a blocked or failed outcome. Never retries.
pub fn scan_outcome(ats: &str, board: &str, error: &str) -> ScanOutcome {
    if let Some(block) = scan_block(error) {
        ScanOutcome::Blocked {
            message: scan_blocked_message(ats, board, block),
        }
    } else {
        ScanOutcome::Failed {
            message: format!("Discovery scan failed: {error}"),
        }
    }
}

/// A queue attempt's result. A lock or cap leaves the row unqueued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueOutcome {
    Queued {
        company: String,
        role: String,
        req_id: String,
    },
    Blocked {
        guard: PolicyGuard,
        reason: String,
    },
    Failed {
        message: String,
    },
}

impl QueueOutcome {
    pub fn status_line(&self) -> String {
        match self {
            Self::Queued {
                company,
                role,
                req_id,
            } => format!("Queued {company} — {role} ({req_id}) into local SQLite ledger."),
            Self::Blocked { guard, reason } => {
                let code = guard.code().unwrap_or("POLICY_BLOCKED");
                format!("Queue blocked ({code}): {reason}")
            }
            Self::Failed { message } => format!("Queue request failed: {message}"),
        }
    }

    pub fn queued(&self) -> bool {
        matches!(self, Self::Queued { .. })
    }
}

/// Stable row key matching the static tab: `slug::req`.
pub fn item_key(company_slug: &str, company: &str, req_id: &str, id: &str) -> String {
    let slug = {
        let slug = company_slug.trim();
        if slug.is_empty() {
            company.trim()
        } else {
            slug
        }
    };
    let req = {
        let req = req_id.trim();
        if req.is_empty() {
            id.trim()
        } else {
            req
        }
    };
    format!(
        "{}::{}",
        slug.to_ascii_lowercase(),
        req.to_ascii_lowercase()
    )
}

/// `Some` when `raw` is an `http` or `https` URL.
pub fn http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

/// Body for `POST /api/discover`. An empty keyword is omitted.
pub fn discover_payload(ats: DiscoverAts, board: &str, query: &str) -> Value {
    let mut body = json!({
        "ats": ats.as_str(),
        "board": board.trim(),
        "limit": 20,
    });
    let query = query.trim();
    if !query.is_empty() {
        body["query"] = json!(query);
    }
    body
}

/// Body for `POST /api/opportunities/queue`.
pub fn queue_payload(item: &DiscoverItem) -> Value {
    let mut body = json!({
        "company": item.company,
        "company_slug": item.company_slug,
        "role": item.role,
        "req_id": item.req_id,
        "ats": item.ats,
        "location": item.location,
        "url": item.url,
        "engagement_kind": item.engagement.as_str(),
    });
    if !item.id.trim().is_empty() {
        body["id"] = json!(item.id);
    }
    if !item.track.trim().is_empty() {
        body["track"] = json!(item.track);
    }
    body
}

/// Reads a `POST /api/discover` success body.
pub fn catalog_from_json(value: &Value) -> Result<DiscoverScan, String> {
    let results = value
        .get("results")
        .and_then(Value::as_array)
        .ok_or_else(|| "discover response missing results".to_owned())?;
    let mut items = Vec::with_capacity(results.len());
    for entry in results {
        if let Some(item) = item_from_json(entry) {
            items.push(item);
        }
    }
    Ok(DiscoverScan {
        mode: string_field(value, "mode").unwrap_or_else(|| "live".to_owned()),
        ats: string_field(value, "ats").unwrap_or_default(),
        board: string_field(value, "board").unwrap_or_default(),
        results: items,
    })
}

fn item_from_json(value: &Value) -> Option<DiscoverItem> {
    if !value.is_object() {
        return None;
    }
    let policy = value.get("policy").unwrap_or(&Value::Null);
    let allowed = policy
        .get("allowed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let decision = policy
        .get("decision")
        .and_then(Value::as_str)
        .unwrap_or(if allowed {
            "allowed"
        } else {
            "blocked_rolling_cap"
        });
    let reason = policy
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or(if allowed {
            ""
        } else {
            "Policy status unavailable"
        })
        .to_owned();
    Some(DiscoverItem {
        id: string_field(value, "id").unwrap_or_default(),
        company: string_field(value, "company").unwrap_or_else(|| "Unknown".to_owned()),
        company_slug: string_field(value, "company_slug").unwrap_or_default(),
        role: string_field(value, "role").unwrap_or_else(|| "—".to_owned()),
        req_id: string_field(value, "req_id").unwrap_or_default(),
        ats: string_field(value, "ats").unwrap_or_default(),
        location: string_field(value, "location").unwrap_or_else(|| "—".to_owned()),
        url: string_field(value, "url").unwrap_or_default(),
        track: string_field(value, "track").unwrap_or_default(),
        engagement: EngagementKind::parse(
            &string_field(value, "engagement_kind").unwrap_or_default(),
        ),
        policy: PolicyGuard::parse(decision, allowed),
        policy_reason: reason,
    })
}

/// Reads a queue reply. HTTP 409 with a policy decision stays unqueued.
pub fn queue_outcome(status: u16, body: &Value) -> QueueOutcome {
    if (200..300).contains(&status) {
        return QueueOutcome::Queued {
            company: string_field(body, "company").unwrap_or_default(),
            role: string_field(body, "role").unwrap_or_default(),
            req_id: string_field(body, "req_id")
                .or_else(|| string_field(body, "id"))
                .unwrap_or_else(|| "queued".to_owned()),
        };
    }
    let reason = string_field(body, "error")
        .or_else(|| string_field(body, "message"))
        .unwrap_or_else(|| format!("HTTP {status}"));
    if status == 409 {
        if let Some(decision) = string_field(body, "decision") {
            let guard = PolicyGuard::parse(&decision, false);
            if !guard.allowed() {
                return QueueOutcome::Blocked { guard, reason };
            }
        }
        if let Some(block) = policy_from_reason(&reason) {
            return QueueOutcome::Blocked {
                guard: block,
                reason,
            };
        }
    }
    QueueOutcome::Failed { message: reason }
}

fn policy_from_reason(reason: &str) -> Option<PolicyGuard> {
    let lower = reason.to_ascii_lowercase();
    if lower.contains("recruiter lock") || lower.contains("recruiter_lock") {
        Some(PolicyGuard::RecruiterLock)
    } else if lower.contains("rolling cap") || lower.contains("rolling_cap") {
        Some(PolicyGuard::RollingCap)
    } else if lower.contains("already tracked") || lower.contains("duplicate") {
        Some(PolicyGuard::AlreadyTracked)
    } else {
        None
    }
}

/// Host error text from a non-2xx discover reply.
pub fn api_error_message(status: u16, body: &Value) -> String {
    string_field(body, "error")
        .or_else(|| string_field(body, "message"))
        .unwrap_or_else(|| format!("HTTP {status}"))
}

/// Applies a queue refusal to the matching row so the badge updates and the
/// row stays unqueued.
pub fn apply_queue_block(items: &mut [DiscoverItem], key: &str, guard: PolicyGuard, reason: &str) {
    if let Some(item) = items.iter_mut().find(|item| item.key() == key) {
        item.policy = guard;
        item.policy_reason = reason.to_owned();
    }
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// Empty-table copy before the first scan, or after a scan with no matches.
pub fn empty_results_copy(scanned: bool) -> &'static str {
    if scanned {
        "No roles matched that ATS board and keyword filter."
    } else {
        "Choose an ATS platform and board slug, then click Scan ATS Board."
    }
}

pub const STATIC_NOTICE_TITLE: &str = "Live ATS Discovery Requires Local Server";
pub const STATIC_NOTICE: &str = "This dashboard is running in read-only Static GitHub Pages mode. Start hunt serve or hunt demo locally to scan live ATS boards, evaluate fail-closed policy guards, and queue verified roles directly into SQLite.";
pub const STATIC_REFUSAL: &str =
    "Live scan and queue actions need a local hunt serve or hunt demo. This snapshot stays read-only.";

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_item(decision: &str, allowed: bool) -> Value {
        json!({
            "id": "apex-quant-labs-direct-99",
            "company": "Apex Quant Labs",
            "company_slug": "apex-quant-labs",
            "role": "Principal Ultra-Low-Latency Rust Engine SWE",
            "req_id": "AQ-999",
            "ats": "greenhouse",
            "location": "New York, NY",
            "url": "https://boards.example.test/apex/AQ-999",
            "track": "Finance & Fintech",
            "engagement_kind": "w2_full_time",
            "policy": {
                "allowed": allowed,
                "decision": decision,
                "reason": "synthetic policy"
            }
        })
    }

    #[test]
    fn scan_block_names_login_mfa_captcha_and_anti_bot() {
        assert_eq!(scan_block("board requires login"), Some(ScanBlock::Login));
        assert_eq!(scan_block("MFA challenge"), Some(ScanBlock::Mfa));
        assert_eq!(scan_block("solve the CAPTCHA"), Some(ScanBlock::Captcha));
        assert_eq!(
            scan_block("anti-bot challenge from the ATS"),
            Some(ScanBlock::AntiBot)
        );
        assert_eq!(scan_block("board slug is empty"), None);
    }

    #[test]
    fn blocked_scan_names_the_ats_and_does_not_look_like_success() {
        let outcome = scan_outcome("greenhouse", "anduril", "CAPTCHA required");
        match outcome {
            ScanOutcome::Blocked { message } => {
                assert!(message.contains("greenhouse"));
                assert!(message.contains("anduril"));
                assert!(message.contains("CAPTCHA"));
                assert!(message.contains("does not continue"));
            }
            other => panic!("expected a blocked scan, got {other:?}"),
        }
        let login = scan_blocked_message("lever", "acme", ScanBlock::Login);
        assert!(login.contains("lever"));
        assert!(login.contains("login gate"));
        assert!(login.contains("LOGIN"));
    }

    #[test]
    fn recruiter_lock_and_rolling_cap_decode_from_scan_and_queue() {
        let scan = catalog_from_json(&json!({
            "mode": "demo",
            "ats": "greenhouse",
            "board": "helios-silicon",
            "results": [
                sample_item("blocked_recruiter_lock", false),
                {
                    "id": "nimbus-cloud-4th-role",
                    "company": "Nimbus Cloud",
                    "company_slug": "nimbus-cloud",
                    "role": "Principal Multi-Cluster Scheduler Engineer",
                    "req_id": "NC-1004",
                    "ats": "greenhouse",
                    "location": "Seattle, WA (Remote)",
                    "url": "https://boards.example.test/nimbus/NC-1004",
                    "engagement_kind": "contract_b2b",
                    "policy": {
                        "allowed": false,
                        "decision": "blocked_rolling_cap",
                        "reason": "rolling cap of 3 reached"
                    }
                },
                sample_item("allowed", true)
            ]
        }))
        .expect("catalog parses");
        assert_eq!(scan.results.len(), 3);
        assert_eq!(scan.results[0].policy, PolicyGuard::RecruiterLock);
        assert_eq!(scan.results[0].policy.code(), Some("RECRUITER_LOCK"));
        assert!(!scan.results[0].queueable());
        assert_eq!(scan.results[1].policy, PolicyGuard::RollingCap);
        assert_eq!(scan.results[1].policy.code(), Some("POLICY_CAP_EXCEEDED"));
        assert_eq!(scan.results[1].engagement, EngagementKind::ContractB2b);
        assert_eq!(scan.results[1].engagement.label(), "Contract B2B");
        assert!(scan.results[2].queueable());
        assert_eq!(scan.allowed_count(), 1);
        assert_eq!(scan.guarded_count(), 2);

        let lock = queue_outcome(
            409,
            &json!({
                "error": "recruiter lock active for apex-quant-labs",
                "decision": "blocked_recruiter_lock"
            }),
        );
        match lock {
            QueueOutcome::Blocked { guard, reason } => {
                assert_eq!(guard, PolicyGuard::RecruiterLock);
                assert_eq!(guard.code(), Some("RECRUITER_LOCK"));
                assert!(reason.contains("recruiter lock"));
            }
            other => panic!("expected a lock block, got {other:?}"),
        }

        let cap = queue_outcome(
            409,
            &json!({
                "error": "rolling cap of 3 reached for nimbus-cloud",
                "decision": "blocked_rolling_cap"
            }),
        );
        match &cap {
            QueueOutcome::Blocked { guard, .. } => {
                assert_eq!(*guard, PolicyGuard::RollingCap);
                assert_eq!(guard.code(), Some("POLICY_CAP_EXCEEDED"));
            }
            other => panic!("expected a cap block, got {other:?}"),
        }
        assert!(!cap.queued());
        assert!(cap.status_line().contains("POLICY_CAP_EXCEEDED"));
    }

    #[test]
    fn queue_success_and_item_key_match_the_static_tab() {
        let queued = queue_outcome(
            201,
            &json!({
                "queued": true,
                "id": "helios-silicon-mlir-02",
                "company": "Helios Silicon",
                "role": "Staff MLIR & GPU Runtime Engineer",
                "req_id": "JR88242",
                "status": "queued"
            }),
        );
        assert!(queued.queued());
        assert_eq!(
            item_key("Helios-Silicon", "Helios Silicon", "JR88242", "id"),
            "helios-silicon::jr88242"
        );
        assert_eq!(
            http_url("https://boards.example.test/role"),
            Some("https://boards.example.test/role".to_owned())
        );
        assert_eq!(http_url("javascript:alert(1)"), None);
    }

    #[test]
    fn discover_payload_omits_an_empty_keyword() {
        let body = discover_payload(DiscoverAts::Greenhouse, " anduril ", "  ");
        assert_eq!(body["ats"], "greenhouse");
        assert_eq!(body["board"], "anduril");
        assert_eq!(body["limit"], 20);
        assert!(body.get("query").is_none());
        let with_query = discover_payload(DiscoverAts::Ashby, "helios-silicon", " rust ");
        assert_eq!(with_query["query"], "rust");
    }

    #[test]
    fn static_mode_refuses_live_actions() {
        assert!(DiscoverMode::Static.read_only());
        assert!(!DiscoverMode::Live.read_only());
        assert_eq!(DiscoverMode::Static.pill(), "Static Mode");
        assert_eq!(DiscoverMode::Demo.board_placeholder(), "helios-silicon");
        assert!(STATIC_NOTICE_TITLE.contains("Local Server"));
    }
}
