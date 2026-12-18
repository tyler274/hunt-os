//! Navigation model for the dashboard shell: views, sidebar groups, display
//! modes, themes and the `#tab=<slug>` URL contract.
//!
//! Everything here is pure so the shell's routing rules are tested on the
//! host and shared by every Leptos component.

/// Sidebar group a view belongs to, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavGroup {
    Command,
    Pipeline,
    CandidateKit,
    Workspace,
}

impl NavGroup {
    pub const ALL: [Self; 4] = [
        Self::Command,
        Self::Pipeline,
        Self::CandidateKit,
        Self::Workspace,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Command => "Command",
            Self::Pipeline => "Pipeline",
            Self::CandidateKit => "Candidate Kit",
            Self::Workspace => "Workspace",
        }
    }

    /// Views in this group, in sidebar order.
    pub fn views(self) -> impl Iterator<Item = DashboardView> {
        DashboardView::ALL
            .into_iter()
            .filter(move |view| view.group() == self)
    }
}

/// Top-level dashboard view. Each one owns a tab panel and a URL slug.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DashboardView {
    Overview,
    Swarm,
    Ledger,
    Discover,
    Watchlist,
    Apply,
    Threads,
    Contracts,
    Answers,
    Resumes,
    Prep,
    Practice,
    WorkStyle,
    Fundraising,
    Browser,
    Vault,
}

impl DashboardView {
    /// Every view in sidebar order.
    pub const ALL: [Self; 16] = [
        Self::Overview,
        Self::Swarm,
        Self::Ledger,
        Self::Discover,
        Self::Watchlist,
        Self::Apply,
        Self::Threads,
        Self::Contracts,
        Self::Answers,
        Self::Resumes,
        Self::Prep,
        Self::Practice,
        Self::WorkStyle,
        Self::Fundraising,
        Self::Browser,
        Self::Vault,
    ];

    pub const DEFAULT: Self = Self::Overview;

    pub fn group(self) -> NavGroup {
        match self {
            Self::Overview | Self::Swarm => NavGroup::Command,
            Self::Ledger
            | Self::Discover
            | Self::Watchlist
            | Self::Apply
            | Self::Threads
            | Self::Contracts => NavGroup::Pipeline,
            Self::Answers | Self::Resumes | Self::Prep | Self::Practice | Self::WorkStyle => {
                NavGroup::CandidateKit
            }
            Self::Fundraising | Self::Browser | Self::Vault => NavGroup::Workspace,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Swarm => "Swarm & Chat",
            Self::Ledger => "Ledger",
            Self::Discover => "Discover",
            Self::Watchlist => "Watchlist",
            Self::Apply => "Apply Queue",
            Self::Threads => "Threads",
            Self::Contracts => "Contracts & B2B",
            Self::Answers => "Answer Vault",
            Self::Resumes => "Resumes",
            Self::Prep => "Interview Prep",
            Self::Practice => "Practice Lab",
            Self::WorkStyle => "Work Style",
            Self::Fundraising => "Fundraising",
            Self::Browser => "Browser",
            Self::Vault => "Vault & Sync",
        }
    }

    /// Longer title used in the breadcrumb where the sidebar label is abbreviated.
    pub fn title(self) -> &'static str {
        match self {
            Self::WorkStyle => "Work Style Assessment",
            other => other.label(),
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Self::Overview => "◈",
            Self::Swarm => "✦",
            Self::Ledger => "▤",
            Self::Discover => "◎",
            Self::Watchlist => "◉",
            Self::Apply => "▶",
            Self::Threads => "✉",
            Self::Contracts => "◆",
            Self::Answers => "☑",
            Self::Resumes => "▣",
            Self::Prep => "★",
            Self::Practice => "⌘",
            Self::WorkStyle => "⇄",
            Self::Fundraising => "◇",
            Self::Browser => "◫",
            Self::Vault => "⛨",
        }
    }

    /// URL slug. These match the legacy dashboard so existing bookmarks keep working.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Swarm => "swarm",
            Self::Ledger => "ledger",
            Self::Discover => "discover",
            Self::Watchlist => "watchlist",
            Self::Apply => "apply",
            Self::Threads => "threads",
            Self::Contracts => "contracts",
            Self::Answers => "answers",
            Self::Resumes => "resumes",
            Self::Prep => "prep",
            Self::Practice => "practice",
            Self::WorkStyle => "workstyle",
            Self::Fundraising => "fundraising",
            Self::Browser => "browser",
            Self::Vault => "vault",
        }
    }

    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|view| view.slug() == slug)
    }

    /// `Group / Title` breadcrumb shown in the top bar.
    pub fn breadcrumb(self) -> String {
        format!("{} / {}", self.group().label(), self.title())
    }

    /// URL fragment that selects this view, including the leading `#`.
    pub fn hash(self) -> String {
        format!("#tab={}", self.slug())
    }

    /// Parses `#tab=<slug>[&...]` or `#<slug>`. Unknown or empty fragments are `None`.
    pub fn from_hash(hash: &str) -> Option<Self> {
        let raw = hash.trim().trim_start_matches('#');
        let slug = match raw.strip_prefix("tab=") {
            Some(rest) => rest.split('&').next().unwrap_or_default(),
            None => raw,
        };
        Self::from_slug(slug.trim())
    }
}

/// Information density of the dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DisplayMode {
    #[default]
    Auto,
    Compact,
    Tv,
}

impl DisplayMode {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Compact, Self::Tv];

    /// Stored value under the `huntos-display-mode` key and the `data-display-mode` attribute.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Compact => "compact",
            Self::Tv => "tv",
        }
    }

    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.slug() == slug)
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Compact => "Compact",
            Self::Tv => "TV 10ft",
        }
    }

    pub fn full_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Compact => "Compact",
            Self::Tv => "TV Big Picture",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Auto => "◱",
            Self::Compact => "▤",
            Self::Tv => "▣",
        }
    }

    /// Class set on `<body>` for this mode, if any.
    pub fn body_class(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Compact => Some("compact-mode"),
            Self::Tv => Some("tv-mode"),
        }
    }

    /// Auto → Compact → TV → Auto.
    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::Compact,
            Self::Compact => Self::Tv,
            Self::Tv => Self::Auto,
        }
    }
}

/// Colour theme, stored under `huntos-theme` and applied as `data-theme`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

impl Theme {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn from_slug(slug: &str) -> Option<Self> {
        match slug {
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            _ => None,
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    /// Icon of the toggle button: it shows the theme you would switch to.
    pub fn toggle_icon(self) -> &'static str {
        match self {
            Self::Dark => "☀",
            Self::Light => "☾",
        }
    }

    /// `<meta name="theme-color">` value.
    pub fn chrome_color(self) -> &'static str {
        match self {
            Self::Dark => "#070b14",
            Self::Light => "#f5f7fc",
        }
    }
}

/// Browser storage keys shared with the legacy dashboard so preferences carry over.
pub mod storage_keys {
    pub const THEME: &str = "huntos-theme";
    pub const DISPLAY_MODE: &str = "huntos-display-mode";
    pub const SIDEBAR_COLLAPSED: &str = "huntos-sidebar-collapsed";
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn every_view_has_a_unique_slug_that_round_trips_through_the_hash() {
        let mut slugs = HashSet::new();
        for view in DashboardView::ALL {
            assert!(slugs.insert(view.slug()), "duplicate slug {}", view.slug());
            assert_eq!(DashboardView::from_hash(&view.hash()), Some(view));
            assert_eq!(DashboardView::from_hash(view.slug()), Some(view));
        }
    }

    #[test]
    fn hash_parsing_accepts_legacy_forms_and_rejects_unknown_views() {
        assert_eq!(
            DashboardView::from_hash("#tab=answers&q=1"),
            Some(DashboardView::Answers)
        );
        assert_eq!(
            DashboardView::from_hash("#workstyle"),
            Some(DashboardView::WorkStyle)
        );
        assert_eq!(DashboardView::from_hash(""), None);
        assert_eq!(DashboardView::from_hash("#"), None);
        assert_eq!(DashboardView::from_hash("#tab=nope"), None);
    }

    #[test]
    fn groups_cover_every_view_once_in_sidebar_order() {
        let ordered: Vec<_> = NavGroup::ALL
            .into_iter()
            .flat_map(NavGroup::views)
            .collect();
        assert_eq!(ordered, DashboardView::ALL);
        assert_eq!(
            DashboardView::WorkStyle.breadcrumb(),
            "Candidate Kit / Work Style Assessment"
        );
        assert_eq!(DashboardView::Overview.breadcrumb(), "Command / Overview");
    }

    #[test]
    fn display_mode_cycles_and_round_trips() {
        let mut mode = DisplayMode::default();
        for expected in [DisplayMode::Compact, DisplayMode::Tv, DisplayMode::Auto] {
            mode = mode.next();
            assert_eq!(mode, expected);
            assert_eq!(DisplayMode::from_slug(mode.slug()), Some(mode));
        }
        assert_eq!(DisplayMode::from_slug("huge"), None);
        assert_eq!(DisplayMode::Tv.body_class(), Some("tv-mode"));
    }

    #[test]
    fn theme_toggles_and_round_trips() {
        assert_eq!(Theme::Dark.toggled(), Theme::Light);
        assert_eq!(Theme::from_slug(Theme::Light.slug()), Some(Theme::Light));
        assert_eq!(Theme::from_slug("sepia"), None);
    }
}
