#![forbid(unsafe_code)]

pub mod charts;
pub mod client;

use std::fmt::Write as _;

use hunt_domain::{ApplicationStatus, AtsPlatform, RoleTrack};

pub use charts::{
    escape_html, render_ats_friction_svg, render_daily_velocity_svg, render_funnel_svg,
    render_track_distribution_svg, AtsFrictionMetric, DailyVelocityPoint, FunnelTotals,
    TrackMetric,
};
pub use client::{UiClient, Wire};

/// Active top-level navigation surface in the HuntOS UI shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DashboardView {
    Overview,
    Ledger,
    ContractsB2B,
    Threads,
    InterviewPrep,
    Agents,
    ResumeGate,
    EncryptedVault,
}

impl DashboardView {
    pub const ALL: [Self; 8] = [
        Self::Overview,
        Self::Ledger,
        Self::ContractsB2B,
        Self::Threads,
        Self::InterviewPrep,
        Self::Agents,
        Self::ResumeGate,
        Self::EncryptedVault,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Ledger => "Ledger",
            Self::ContractsB2B => "B2B Contracts",
            Self::Threads => "Recruiter Threads",
            Self::InterviewPrep => "Interview Prep",
            Self::Agents => "Agents",
            Self::ResumeGate => "Resume Gate",
            Self::EncryptedVault => "Encrypted Vault",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Ledger => "ledger",
            Self::ContractsB2B => "contracts-b2b",
            Self::Threads => "threads",
            Self::InterviewPrep => "interview-prep",
            Self::Agents => "agents",
            Self::ResumeGate => "resume-gate",
            Self::EncryptedVault => "encrypted-vault",
        }
    }
}

/// Client-side state for the optional WebCrypto AES-256-GCM encrypted sync vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VaultSessionState {
    Locked,
    Unlocked,
}

/// Read-only view snapshot rendered by `render_dashboard_shell_html`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardSnapshot {
    pub campaign_name: String,
    pub submitted_today: u16,
    pub total_opportunities: u32,
    pub full_time_count: u32,
    pub contract_b2b_count: u32,
    pub daily_velocity: Vec<DailyVelocityPoint>,
    pub funnel: FunnelTotals,
    pub tracks: Vec<TrackMetric>,
    pub ats_friction: Vec<AtsFrictionMetric>,
}

/// Pure, WASM-compilable UI state model (holds no second authoritative store).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiShellState {
    active_view: DashboardView,
    selected_status: Option<ApplicationStatus>,
    selected_track: Option<RoleTrack>,
    selected_ats: Option<AtsPlatform>,
    search_query: String,
    daily_goal: u16,
    vault_state: VaultSessionState,
}

impl UiShellState {
    pub fn new(daily_goal: u16) -> Self {
        Self {
            active_view: DashboardView::Overview,
            selected_status: None,
            selected_track: None,
            selected_ats: None,
            search_query: String::new(),
            daily_goal: daily_goal.max(1),
            vault_state: VaultSessionState::Locked,
        }
    }

    pub fn active_view(&self) -> DashboardView {
        self.active_view
    }

    pub fn selected_status(&self) -> Option<ApplicationStatus> {
        self.selected_status
    }

    pub fn selected_track(&self) -> Option<RoleTrack> {
        self.selected_track
    }

    pub fn selected_ats(&self) -> Option<AtsPlatform> {
        self.selected_ats
    }

    pub fn search_query(&self) -> &str {
        &self.search_query
    }

    pub fn daily_goal(&self) -> u16 {
        self.daily_goal
    }

    pub fn vault_state(&self) -> VaultSessionState {
        self.vault_state
    }

    pub fn select_view(&mut self, view: DashboardView) {
        self.active_view = view;
    }

    pub fn filter_status(&mut self, status: Option<ApplicationStatus>) {
        self.selected_status = status;
    }

    pub fn filter_track(&mut self, track: Option<RoleTrack>) {
        self.selected_track = track;
    }

    pub fn filter_ats(&mut self, ats: Option<AtsPlatform>) {
        self.selected_ats = ats;
    }

    pub fn set_search_query(&mut self, query: impl Into<String>) {
        self.search_query = query.into();
    }

    pub fn set_vault_state(&mut self, vault_state: VaultSessionState) {
        self.vault_state = vault_state;
    }

    pub fn clear_filters(&mut self) {
        self.selected_status = None;
        self.selected_track = None;
        self.selected_ats = None;
        self.search_query.clear();
    }

    /// Computes whole-percentage progress toward the daily submission target, capped at 100.
    pub fn daily_progress_percent(&self, submitted_today: u16) -> u8 {
        let ratio = (u32::from(submitted_today) * 100) / u32::from(self.daily_goal);
        u8::try_from(ratio.min(100)).unwrap_or(100)
    }
}

/// Renders a deterministic, XSS-escaped HTML shell containing navigation, KPIs, and pure-SVG charts.
pub fn render_dashboard_shell_html(state: &UiShellState, snapshot: &DashboardSnapshot) -> String {
    let mut html = String::new();
    let title = escape_html(&snapshot.campaign_name);
    let progress = state.daily_progress_percent(snapshot.submitted_today);
    let active_slug = state.active_view().slug();
    let vault_badge = match state.vault_state() {
        VaultSessionState::Locked => "Vault Locked",
        VaultSessionState::Unlocked => "Vault Unlocked",
    };

    let _ = write!(
        html,
        r#"<div class="huntos-shell" data-active-view="{active_slug}">"#
    );
    let _ = write!(
        html,
        r#"<header><h1>HuntOS</h1><p class="subtitle">{title}</p><span class="vault-badge">{vault_badge}</span></header>"#
    );

    html.push_str("<nav aria-label=\"Primary\">");
    for view in DashboardView::ALL {
        let is_active = view == state.active_view();
        let _ = write!(
            html,
            r#"<button type="button" data-view="{}" aria-current="{}">{}</button>"#,
            view.slug(),
            if is_active { "page" } else { "false" },
            escape_html(view.label())
        );
    }
    html.push_str("</nav>");

    let _ = write!(
        html,
        r#"<section class="kpis"><span>Total: {}</span><span>Today: {}/{} ({}%)</span><span>W-2: {}</span><span>B2B: {}</span></section>"#,
        snapshot.total_opportunities,
        snapshot.submitted_today,
        state.daily_goal(),
        progress,
        snapshot.full_time_count,
        snapshot.contract_b2b_count
    );

    if !state.search_query().is_empty() {
        let _ = write!(
            html,
            r#"<div class="active-search">Search: {}</div>"#,
            escape_html(state.search_query())
        );
    }

    html.push_str("<section class=\"charts\">");
    html.push_str(&render_daily_velocity_svg(
        &snapshot.daily_velocity,
        state.daily_goal(),
    ));
    html.push_str(&render_funnel_svg(&snapshot.funnel));
    html.push_str(&render_track_distribution_svg(&snapshot.tracks));
    html.push_str(&render_ats_friction_svg(&snapshot.ats_friction));
    html.push_str("</section></div>");

    html
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_snapshot() -> DashboardSnapshot {
        DashboardSnapshot {
            campaign_name: "Systems & <script>alert(\"xss\")</script> Search".to_owned(),
            submitted_today: 42,
            total_opportunities: 386,
            full_time_count: 376,
            contract_b2b_count: 10,
            daily_velocity: vec![
                DailyVelocityPoint {
                    date: "2026-12-13".to_owned(),
                    submitted: 35,
                },
                DailyVelocityPoint {
                    date: "2026-12-14".to_owned(),
                    submitted: 107,
                },
            ],
            funnel: FunnelTotals {
                queued: 200,
                ready: 13,
                submitted: 141,
                interview: 1,
                offer: 0,
            },
            tracks: vec![
                TrackMetric {
                    track: "GPU & Silicon".to_owned(),
                    submitted: 23,
                    total: 103,
                },
                TrackMetric {
                    track: "Rust & Systems".to_owned(),
                    submitted: 27,
                    total: 58,
                },
            ],
            ats_friction: vec![
                AtsFrictionMetric {
                    ats: "Workday".to_owned(),
                    auto_submitted: 32,
                    one_click_or_user: 0,
                    manual_or_queued: 44,
                },
                AtsFrictionMetric {
                    ats: "Greenhouse".to_owned(),
                    auto_submitted: 5,
                    one_click_or_user: 40,
                    manual_or_queued: 68,
                },
            ],
        }
    }

    #[test]
    fn ui_shell_transitions_filters_and_progress_are_deterministic() {
        let mut shell = UiShellState::new(100);
        assert_eq!(shell.active_view(), DashboardView::Overview);
        assert_eq!(shell.selected_status(), None);
        assert_eq!(shell.selected_track(), None);
        assert_eq!(shell.selected_ats(), None);
        assert_eq!(shell.vault_state(), VaultSessionState::Locked);
        assert_eq!(shell.daily_progress_percent(26), 26);
        assert_eq!(shell.daily_progress_percent(140), 100);

        for view in DashboardView::ALL {
            shell.select_view(view);
            assert_eq!(shell.active_view(), view);
            assert!(!view.label().is_empty());
            assert!(!view.slug().is_empty());
        }

        shell.select_view(DashboardView::ContractsB2B);
        shell.filter_status(Some(ApplicationStatus::Interview));
        shell.filter_track(Some(RoleTrack::B2bConsulting));
        shell.filter_ats(Some(AtsPlatform::Ashby));
        shell.set_search_query("Dabney.moe");
        shell.set_vault_state(VaultSessionState::Unlocked);

        assert_eq!(shell.selected_status(), Some(ApplicationStatus::Interview));
        assert_eq!(shell.selected_track(), Some(RoleTrack::B2bConsulting));
        assert_eq!(shell.selected_ats(), Some(AtsPlatform::Ashby));
        assert_eq!(shell.search_query(), "Dabney.moe");
        assert_eq!(shell.vault_state(), VaultSessionState::Unlocked);

        shell.clear_filters();
        assert_eq!(shell.selected_status(), None);
        assert_eq!(shell.selected_track(), None);
        assert_eq!(shell.selected_ats(), None);
        assert_eq!(shell.search_query(), "");
    }

    #[test]
    fn zero_daily_goal_clamps_safely_without_division_by_zero() {
        let shell = UiShellState::new(0);
        assert_eq!(shell.daily_goal(), 1);
        assert_eq!(shell.daily_progress_percent(1), 100);
    }

    #[test]
    fn charts_and_dashboard_html_escape_untrusted_input_and_render_deterministically() {
        let mut shell = UiShellState::new(100);
        shell.select_view(DashboardView::EncryptedVault);
        shell.set_search_query("<img src=x onerror='pwn'>");

        let snap = sample_snapshot();
        let html1 = render_dashboard_shell_html(&shell, &snap);
        let html2 = render_dashboard_shell_html(&shell, &snap);
        assert_eq!(html1, html2);

        // Zero raw XSS tags or attributes permitted in rendered HTML/SVG.
        assert!(!html1.contains("<script>"));
        assert!(!html1.contains("<img src=x"));
        assert!(html1.contains("&lt;script&gt;alert(&quot;xss&quot;)&lt;/script&gt;"));
        assert!(html1.contains("&lt;img src=x onerror=&#39;pwn&#39;&gt;"));
        assert!(html1.contains(r#"data-active-view="encrypted-vault""#));
        assert!(html1.contains("Goal: 100/day"));
        assert!(html1.contains("GPU &amp; Silicon"));
        assert!(html1.contains("Workday"));
        assert!(html1.contains("Offer"));
    }

    #[test]
    fn empty_chart_inputs_render_valid_svg_fallbacks() {
        let vel = render_daily_velocity_svg(&[], 100);
        assert!(vel.starts_with("<svg") && vel.ends_with("</svg>"));
        let trk = render_track_distribution_svg(&[]);
        assert!(trk.starts_with("<svg") && trk.ends_with("</svg>"));
        let ats = render_ats_friction_svg(&[]);
        assert!(ats.starts_with("<svg") && ats.ends_with("</svg>"));
        let funnel = render_funnel_svg(&FunnelTotals::default());
        assert!(funnel.starts_with("<svg") && funnel.ends_with("</svg>"));
    }
}
