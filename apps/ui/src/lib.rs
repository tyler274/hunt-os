#![forbid(unsafe_code)]

use hunt_domain::ApplicationStatus;

/// Active top-level navigation surface in the HuntOS UI shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DashboardView {
    Overview,
    Ledger,
    Companies,
    ResumeGate,
}

/// Pure, WASM-compilable UI state model (holds no second authoritative store).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiShellState {
    active_view: DashboardView,
    selected_status: Option<ApplicationStatus>,
    daily_goal: u16,
}

impl UiShellState {
    pub fn new(daily_goal: u16) -> Self {
        Self {
            active_view: DashboardView::Overview,
            selected_status: None,
            daily_goal: daily_goal.max(1),
        }
    }

    pub fn active_view(&self) -> DashboardView {
        self.active_view
    }

    pub fn selected_status(&self) -> Option<ApplicationStatus> {
        self.selected_status
    }

    pub fn daily_goal(&self) -> u16 {
        self.daily_goal
    }

    pub fn select_view(&mut self, view: DashboardView) {
        self.active_view = view;
    }

    pub fn filter_status(&mut self, status: Option<ApplicationStatus>) {
        self.selected_status = status;
    }

    /// Computes whole-percentage progress toward the daily submission target, capped at 100.
    pub fn daily_progress_percent(&self, submitted_today: u16) -> u8 {
        let ratio = (u32::from(submitted_today) * 100) / u32::from(self.daily_goal);
        u8::try_from(ratio.min(100)).unwrap_or(100)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_shell_transitions_and_progress_are_deterministic() {
        let mut shell = UiShellState::new(100);
        assert_eq!(shell.active_view(), DashboardView::Overview);
        assert_eq!(shell.selected_status(), None);
        assert_eq!(shell.daily_progress_percent(26), 26);
        assert_eq!(shell.daily_progress_percent(140), 100);

        shell.select_view(DashboardView::Ledger);
        shell.filter_status(Some(ApplicationStatus::Interview));
        assert_eq!(shell.active_view(), DashboardView::Ledger);
        assert_eq!(shell.selected_status(), Some(ApplicationStatus::Interview));
    }

    #[test]
    fn zero_daily_goal_clamps_safely_without_division_by_zero() {
        let shell = UiShellState::new(0);
        assert_eq!(shell.daily_goal(), 1);
        assert_eq!(shell.daily_progress_percent(1), 100);
    }
}
