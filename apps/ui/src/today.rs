//! Pure model behind the **Today** view: the daily cap, the queue by status,
//! the `action_needed` inbox grouped by blocker, open deadlines and apply-run
//! status. Built from `hunt-api` responses on every poll; nothing here is a
//! second store, so the server stays authoritative.

use std::collections::BTreeMap;

use hunt_api::{
    ApplyRunListResponse, ApplyRunStatus, Assessment, AssessmentListResponse, AssessmentStatus,
    PipelineStats, TrackerApplicationRow, TrackerLedgerFile,
};
use hunt_domain::{parse_utc_timestamp, ActionNeededReason, ApplicationStatus, CampaignTimeZone};

/// Deadlines further out than this are left to the Deadlines tab.
pub const DEADLINE_WINDOW_DAYS: i64 = 7;
/// Campaign zone used for "today" and deadline times.
pub const CAMPAIGN_ZONE: CampaignTimeZone = CampaignTimeZone::AmericaPhoenix;

const SECS_PER_DAY: i64 = 86_400;

/// Everything the Today view renders, derived from one poll.
#[derive(Debug, Clone, PartialEq)]
pub struct TodayModel {
    pub today: String,
    pub cap: CapProgress,
    pub queue: Vec<QueueCount>,
    pub inbox: Vec<InboxGroup>,
    pub deadlines: Vec<DeadlineRow>,
    pub runs: Vec<RunRow>,
}

/// Submissions today against the daily cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapProgress {
    pub submitted: usize,
    pub goal: u16,
    /// Today's submissions split by who submitted (`submittedVia`), largest first.
    pub by_channel: Vec<(String, usize)>,
}

impl CapProgress {
    /// `37 / 100`.
    pub fn label(&self) -> String {
        format!("{} / {}", self.submitted, self.goal)
    }

    /// Fill fraction in `0.0..=1.0`, for the progress bar.
    pub fn fraction(&self) -> f64 {
        if self.goal == 0 {
            return 1.0;
        }
        (self.submitted as f64 / f64::from(self.goal)).min(1.0)
    }
}

/// One status bucket in the queue panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueCount {
    pub status: ApplicationStatus,
    pub count: usize,
}

/// One inbox card: every `action_needed` application blocked by the same reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxGroup {
    pub reason: ActionNeededReason,
    pub applications: Vec<InboxApplication>,
}

impl InboxGroup {
    /// Stable key for keyed rendering and form state.
    pub fn key(&self) -> String {
        match &self.reason {
            ActionNeededReason::Question(question) => {
                format!("question:{}", question.to_lowercase())
            }
            other => other.kind().to_owned(),
        }
    }
}

/// An application listed on an inbox card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxApplication {
    pub id: String,
    pub company: String,
    pub role: String,
    pub url: String,
    pub notes: String,
}

/// Urgency of an open deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeadlineUrgency {
    /// Due time has passed and the assessment is still open.
    Missed,
    /// Due within 24 hours.
    Soon,
    Upcoming,
}

impl DeadlineUrgency {
    pub fn class(self) -> &'static str {
        match self {
            Self::Missed => "is-missed",
            Self::Soon => "is-urgent",
            Self::Upcoming => "is-upcoming",
        }
    }
}

/// One open deadline in campaign time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadlineRow {
    pub id: String,
    pub company: String,
    pub title: String,
    pub kind: String,
    pub url: String,
    /// `Thu Dec 18 · 11:00 MST`.
    pub when: String,
    /// `in 3h`, `in 2d`, `missed 5h ago`.
    pub relative: String,
    pub urgency: DeadlineUrgency,
}

/// One apply run that is not finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRow {
    pub id: String,
    pub status: ApplyRunStatus,
    pub mode: String,
    pub progress: String,
    pub last_step: String,
    pub updated_at: String,
}

/// Inputs for one poll. `now_secs` is the browser clock in Unix seconds.
#[derive(Debug, Clone, Copy)]
pub struct TodayInputs<'a> {
    pub stats: &'a PipelineStats,
    pub ledger: &'a TrackerLedgerFile,
    pub assessments: &'a AssessmentListResponse,
    pub runs: &'a ApplyRunListResponse,
    pub now_secs: i64,
}

impl TodayModel {
    pub fn build(inputs: TodayInputs<'_>) -> Self {
        let today = inputs.stats.totals.today_date.clone();
        Self {
            cap: cap_progress(inputs.stats, inputs.ledger, &today),
            queue: queue_counts(inputs.stats),
            inbox: inbox_groups(&inputs.ledger.applications),
            deadlines: open_deadlines(&inputs.assessments.assessments, inputs.now_secs),
            runs: active_runs(inputs.runs),
            today,
        }
    }
}

fn cap_progress(stats: &PipelineStats, ledger: &TrackerLedgerFile, today: &str) -> CapProgress {
    let mut by_channel: BTreeMap<String, usize> = BTreeMap::new();
    for row in &ledger.applications {
        let submitted = matches!(row.status.as_str(), "submitted" | "interview");
        if submitted && row.applied_date.as_deref() == Some(today) {
            *by_channel
                .entry(channel_label(&row.submitted_via))
                .or_default() += 1;
        }
    }
    let mut by_channel: Vec<_> = by_channel.into_iter().collect();
    by_channel.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    CapProgress {
        submitted: stats.totals.submitted_today,
        goal: stats.totals.daily_goal,
        by_channel,
    }
}

fn channel_label(submitted_via: &str) -> String {
    match submitted_via {
        "agent_auto" => "Agents".to_owned(),
        "user_1click" => "You (1-click)".to_owned(),
        "user_submitted" => "You".to_owned(),
        other => other.replace('_', " "),
    }
}

fn queue_counts(stats: &PipelineStats) -> Vec<QueueCount> {
    let mut counts: Vec<QueueCount> = stats
        .by_status
        .iter()
        .filter_map(|row| {
            ApplicationStatus::parse_tracker_str(&row.status)
                .ok()
                .map(|status| QueueCount {
                    status,
                    count: row.count,
                })
        })
        .collect();
    counts.sort_by_key(|row| queue_order(row.status));
    counts
}

/// Status label and CSS status hook for the queue panel.
pub fn status_label(status: ApplicationStatus) -> &'static str {
    match status {
        ApplicationStatus::ActionNeeded => "Action needed",
        ApplicationStatus::ReadyToSubmit => "Ready to submit",
        ApplicationStatus::Queued => "Queued",
        ApplicationStatus::Submitted => "Submitted",
        ApplicationStatus::Interview => "Interview",
        ApplicationStatus::PriorActive => "Applied before",
        ApplicationStatus::Declined => "Declined",
        ApplicationStatus::Closed => "Closed",
    }
}

/// Pipeline order: work waiting on someone first, outcomes last.
fn queue_order(status: ApplicationStatus) -> u8 {
    match status {
        ApplicationStatus::ActionNeeded => 0,
        ApplicationStatus::ReadyToSubmit => 1,
        ApplicationStatus::Queued => 2,
        ApplicationStatus::Submitted => 3,
        ApplicationStatus::Interview => 4,
        ApplicationStatus::PriorActive => 5,
        ApplicationStatus::Declined => 6,
        ApplicationStatus::Closed => 7,
    }
}

fn inbox_groups(rows: &[TrackerApplicationRow]) -> Vec<InboxGroup> {
    // Questions group case-insensitively; the first spelling seen is shown.
    let mut groups: Vec<InboxGroup> = Vec::new();
    let mut index: BTreeMap<String, usize> = BTreeMap::new();
    for row in rows.iter().filter(|row| row.status == "action_needed") {
        let group = InboxGroup {
            reason: ActionNeededReason::classify(&row.notes),
            applications: Vec::new(),
        };
        let key = group.key();
        let slot = *index.entry(key).or_insert_with(|| {
            groups.push(group);
            groups.len() - 1
        });
        groups[slot].applications.push(InboxApplication {
            id: row.id.clone(),
            company: row.company.clone(),
            role: row.role.clone(),
            url: row.url.clone(),
            notes: row.notes.clone(),
        });
    }
    // Answerable questions first (largest unblock first), then hand-offs.
    groups.sort_by(|a, b| {
        inbox_rank(&a.reason)
            .cmp(&inbox_rank(&b.reason))
            .then_with(|| b.applications.len().cmp(&a.applications.len()))
            .then_with(|| a.reason.cmp(&b.reason))
    });
    groups
}

fn inbox_rank(reason: &ActionNeededReason) -> u8 {
    match reason {
        ActionNeededReason::Question(_) => 0,
        ActionNeededReason::LegalAgreement => 1,
        ActionNeededReason::AccountLogin => 2,
        ActionNeededReason::Unspecified => 3,
    }
}

fn open_deadlines(assessments: &[Assessment], now_secs: i64) -> Vec<DeadlineRow> {
    let horizon = now_secs + DEADLINE_WINDOW_DAYS * SECS_PER_DAY;
    let mut rows: Vec<(i64, DeadlineRow)> = assessments
        .iter()
        .filter(|a| {
            matches!(
                a.status,
                AssessmentStatus::Upcoming | AssessmentStatus::InProgress
            )
        })
        .filter_map(|a| {
            let due = parse_utc_timestamp(&a.due_at).ok()?;
            if due > horizon {
                return None;
            }
            let urgency = if due < now_secs {
                DeadlineUrgency::Missed
            } else if due - now_secs <= SECS_PER_DAY {
                DeadlineUrgency::Soon
            } else {
                DeadlineUrgency::Upcoming
            };
            Some((
                due,
                DeadlineRow {
                    id: a.id.clone(),
                    company: a.company.clone(),
                    title: a.title.clone(),
                    kind: a.kind.as_str().replace('_', " "),
                    url: a.url.clone(),
                    when: campaign_time_label(due),
                    relative: relative_label(due - now_secs),
                    urgency,
                },
            ))
        })
        .collect();
    rows.sort_by_key(|(due, _)| *due);
    rows.into_iter().map(|(_, row)| row).collect()
}

const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `Thu Dec 18 · 11:00 MST` in campaign time.
pub fn campaign_time_label(unix_secs: i64) -> String {
    let (date, hour, minute) = CAMPAIGN_ZONE.local_clock(unix_secs);
    let weekday = WEEKDAYS[usize::try_from(date.days_since_epoch().rem_euclid(7)).unwrap_or(0)];
    let iso = date.to_string();
    let month = iso[5..7]
        .parse::<usize>()
        .ok()
        .and_then(|m| MONTHS.get(m.wrapping_sub(1)))
        .copied()
        .unwrap_or("");
    let day = iso[8..10].trim_start_matches('0');
    format!("{weekday} {month} {day} · {hour:02}:{minute:02} MST")
}

/// `in 45m`, `in 3h`, `in 2d`, `missed 5h ago`.
pub fn relative_label(delta_secs: i64) -> String {
    let span = delta_secs.unsigned_abs();
    let amount = if span < 3_600 {
        format!("{}m", span / 60)
    } else if span < 86_400 {
        format!("{}h", span / 3_600)
    } else {
        format!("{}d", span / 86_400)
    };
    if delta_secs < 0 {
        format!("missed {amount} ago")
    } else {
        format!("in {amount}")
    }
}

fn active_runs(list: &ApplyRunListResponse) -> Vec<RunRow> {
    let mut runs: Vec<RunRow> = list
        .runs
        .iter()
        .filter(|run| {
            matches!(
                run.run.status,
                ApplyRunStatus::Queued | ApplyRunStatus::Running | ApplyRunStatus::Paused
            )
        })
        .map(|run| {
            let last = run
                .items
                .iter()
                .max_by(|a, b| a.updated_at.cmp(&b.updated_at));
            RunRow {
                id: run.run.id.clone(),
                status: run.run.status,
                mode: run.run.mode.as_str().replace('_', " "),
                progress: format!(
                    "{} confirmed · {} paused · {} failed of {}",
                    run.run.confirmed_count,
                    run.run.paused_count,
                    run.run.failed_count,
                    run.run.total_items
                ),
                last_step: last
                    .map(|item| format!("{}: {}", item.company, item.last_message))
                    .unwrap_or_default(),
                updated_at: run.run.updated_at.clone(),
            }
        })
        .collect();
    runs.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    runs
}

#[cfg(test)]
mod tests {
    use hunt_api::{AssessmentListResponse, PipelineStats};
    use serde_json::json;

    use super::*;

    const NOW: &str = "2026-12-17T20:00:00Z"; // 13:00 MST

    fn now() -> i64 {
        parse_utc_timestamp(NOW).expect("now")
    }

    fn row(
        id: &str,
        status: &str,
        applied: Option<&str>,
        via: &str,
        notes: &str,
    ) -> serde_json::Value {
        json!({
            "id": id, "company": format!("Co {id}"), "role": "Engineer", "reqId": "",
            "ats": "greenhouse", "track": "backend", "location": "Remote", "remoteEligible": true,
            "compensation": "", "resume": "", "url": format!("https://example.test/{id}"),
            "wave": "1", "status": status, "appliedDate": applied, "submittedVia": via,
            "notes": notes
        })
    }

    fn ledger(rows: Vec<serde_json::Value>) -> TrackerLedgerFile {
        serde_json::from_value(json!({
            "schemaVersion": 1, "updatedAt": NOW, "dailyGoal": 100, "campaignName": "Test",
            "applications": rows
        }))
        .expect("ledger fixture")
    }

    fn stats(submitted_today: usize, by_status: &[(&str, usize)]) -> PipelineStats {
        serde_json::from_value(json!({
            "schemaVersion": 1, "updatedAt": NOW, "campaignName": "Test",
            "totals": {
                "all": 0, "submitted": 0, "submittedCampaign": 0, "submittedToday": submitted_today,
                "interviews": 0, "readyToSubmit": 0, "actionNeeded": 0, "alreadyAppliedPrior": 0,
                "queued": 0, "declined": 0, "closed": 0, "uniqueCompaniesTotal": 0, "uniqueCompaniesSubmitted": 0,
                "dailyGoal": 100, "todayDate": "2026-12-17"
            },
            "byKind": {"fullTimeTotal":0,"fullTimeSubmitted":0,"contractB2bTotal":0,"contractB2bSubmitted":0},
            "byDate": [], "byCompany": [], "byTrack": [], "byAts": [], "byResume": [], "byWave": [],
            "byStatus": by_status.iter().map(|(s, c)| json!({"status": s, "count": c})).collect::<Vec<_>>()
        }))
        .expect("stats fixture")
    }

    fn assessments(rows: Vec<serde_json::Value>) -> AssessmentListResponse {
        serde_json::from_value(json!({
            "assessments": rows,
            "summary": {"total":0,"upcoming":0,"in_progress":0,"completed":0,"skipped":0}
        }))
        .expect("assessment fixture")
    }

    fn assessment(id: &str, due: &str, status: &str) -> serde_json::Value {
        json!({
            "id": id, "company": "Acme", "title": "OA", "kind": "coding_oa", "due_at": due,
            "duration_minutes": 60, "status": status, "prep_notes": "", "url": "", "updated_at": NOW
        })
    }

    fn no_runs() -> ApplyRunListResponse {
        serde_json::from_value(json!({
            "runs": [],
            "capabilities": {"playwright_available":false,"python_available":false,
                "profile_configured":false,"verified_answers_count":0,"resume_dir":"",
                "supported_ats":[]},
            "storage_notice": ""
        }))
        .expect("runs fixture")
    }

    fn build(
        stats: &PipelineStats,
        ledger: &TrackerLedgerFile,
        assessments: &AssessmentListResponse,
    ) -> TodayModel {
        TodayModel::build(TodayInputs {
            stats,
            ledger,
            assessments,
            runs: &no_runs(),
            now_secs: now(),
        })
    }

    #[test]
    fn cap_shows_submitted_today_with_a_split_by_submitter() {
        let mut rows = Vec::new();
        for i in 0..30 {
            rows.push(row(
                &format!("a{i}"),
                "submitted",
                Some("2026-12-17"),
                "agent_auto",
                "",
            ));
        }
        for i in 0..7 {
            rows.push(row(
                &format!("u{i}"),
                "submitted",
                Some("2026-12-17"),
                "user_1click",
                "",
            ));
        }
        rows.push(row(
            "old",
            "submitted",
            Some("2026-12-16"),
            "agent_auto",
            "",
        ));
        let model = build(&stats(37, &[]), &ledger(rows), &assessments(vec![]));
        assert_eq!(model.cap.label(), "37 / 100");
        assert_eq!(
            model.cap.by_channel,
            vec![("Agents".to_owned(), 30), ("You (1-click)".to_owned(), 7)]
        );
        assert!((model.cap.fraction() - 0.37).abs() < 1e-9);
    }

    #[test]
    fn inbox_groups_one_question_and_keeps_legal_agreements_separate() {
        let rows = vec![
            row(
                "g1",
                "action_needed",
                None,
                "pending",
                "Batch 1 (NEEDS_INPUT: What is your GPA?).",
            ),
            row(
                "g2",
                "action_needed",
                None,
                "pending",
                "Batch 2 (NEEDS_INPUT: what is your GPA?)",
            ),
            row(
                "g3",
                "action_needed",
                None,
                "pending",
                "NEEDS_INPUT: What is your GPA?",
            ),
            row(
                "l1",
                "action_needed",
                None,
                "pending",
                "awaiting JAMS arbitration agreement",
            ),
            row(
                "q1",
                "queued",
                None,
                "pending",
                "NEEDS_INPUT: ignored, not blocked",
            ),
        ];
        let model = build(&stats(0, &[]), &ledger(rows), &assessments(vec![]));
        assert_eq!(model.inbox.len(), 2);
        let gpa = &model.inbox[0];
        assert_eq!(
            gpa.reason,
            ActionNeededReason::Question("What is your GPA?".to_owned())
        );
        assert_eq!(
            gpa.applications
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            ["g1", "g2", "g3"]
        );
        assert!(gpa.reason.accepts_answer());
        let legal = &model.inbox[1];
        assert_eq!(legal.reason.kind(), "legal_agreement");
        assert!(!legal.reason.accepts_answer());
    }

    #[test]
    fn deadlines_cover_the_next_seven_days_and_flag_missed_ones() {
        let list = assessments(vec![
            assessment("missed", "2026-12-17T15:00:00Z", "upcoming"),
            assessment("soon", "2026-12-18T18:00:00Z", "upcoming"),
            assessment("later", "2026-12-23T18:00:00Z", "in_progress"),
            assessment("too-far", "2026-12-26T18:00:00Z", "upcoming"),
            assessment("done", "2026-12-18T18:00:00Z", "completed"),
        ]);
        let model = build(&stats(0, &[]), &ledger(vec![]), &list);
        let ids: Vec<_> = model.deadlines.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, ["missed", "soon", "later"]);
        assert_eq!(model.deadlines[0].urgency, DeadlineUrgency::Missed);
        assert_eq!(model.deadlines[0].relative, "missed 5h ago");
        assert_eq!(model.deadlines[1].urgency, DeadlineUrgency::Soon);
        assert_eq!(model.deadlines[1].when, "Fri Dec 18 · 11:00 MST");
        assert_eq!(model.deadlines[2].urgency, DeadlineUrgency::Upcoming);
    }

    #[test]
    fn queue_lists_known_statuses_in_pipeline_order() {
        let model = build(
            &stats(
                0,
                &[
                    ("closed", 3),
                    ("submitted", 40),
                    ("declined", 2),
                    ("queued", 9),
                    ("action_needed", 4),
                    ("bogus", 1),
                ],
            ),
            &ledger(vec![]),
            &assessments(vec![]),
        );
        let order: Vec<_> = model.queue.iter().map(|q| (q.status, q.count)).collect();
        assert_eq!(
            order,
            [
                (ApplicationStatus::ActionNeeded, 4),
                (ApplicationStatus::Queued, 9),
                (ApplicationStatus::Submitted, 40),
                (ApplicationStatus::Declined, 2),
                (ApplicationStatus::Closed, 3),
            ]
        );
        assert_eq!(status_label(ApplicationStatus::Closed), "Closed");
    }

    #[test]
    fn relative_labels() {
        assert_eq!(relative_label(45 * 60), "in 45m");
        assert_eq!(relative_label(3 * 3_600 + 5), "in 3h");
        assert_eq!(relative_label(2 * 86_400), "in 2d");
        assert_eq!(relative_label(-5 * 3_600), "missed 5h ago");
    }
}
