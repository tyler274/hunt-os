#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use hunt_domain::{
    slugify_company, validate_iso_date, ApplicationStatus, AtsPlatform, CalendarDate, DomainError,
    EngagementModel, Opportunity, OpportunityId, OpportunityKind, RoleTrack, SowStage,
    SubmittedVia,
};
use serde::{Deserialize, Serialize};

/// Campaign start date used to preserve daily submission history across later declines.
pub const CAMPAIGN_START_DATE: &str = "2026-12-13";

/// Wire format compatible with `job-search-tracker/data/applications.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackerLedgerFile {
    pub schema_version: u32,
    pub updated_at: String,
    pub daily_goal: u16,
    pub campaign_name: String,
    pub applications: Vec<TrackerApplicationRow>,
}

impl TrackerLedgerFile {
    /// Converts every row into a typed `Opportunity`, failing on the first invalid row.
    pub fn into_opportunities(self) -> Result<Vec<Opportunity>, DomainError> {
        self.applications
            .into_iter()
            .map(TrackerApplicationRow::into_opportunity)
            .collect()
    }
}

/// One application row in `job-search-tracker/data/applications.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackerApplicationRow {
    pub id: String,
    pub company: String,
    pub role: String,
    pub req_id: String,
    pub ats: String,
    pub track: String,
    pub location: String,
    pub remote_eligible: bool,
    pub compensation: String,
    pub resume: String,
    pub url: String,
    pub wave: String,
    pub status: String,
    #[serde(default)]
    pub applied_date: Option<String>,
    pub submitted_via: String,
    pub notes: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<OpportunityKind>,
}

impl TrackerApplicationRow {
    /// Converts a lossless tracker row into a typed `Opportunity`.
    pub fn into_opportunity(self) -> Result<Opportunity, DomainError> {
        let id = OpportunityId::parse(&self.id)?;
        let company_slug = slugify_company(&self.company)?;
        let ats = AtsPlatform::parse(&self.ats)?;
        let track = RoleTrack::parse(&self.track)?;
        let status = ApplicationStatus::parse_tracker_str(&self.status)?;
        let submitted_via = SubmittedVia::parse(&self.submitted_via)?;

        let applied_date = match self.applied_date {
            Some(raw) if !raw.trim().is_empty() => Some(validate_iso_date(raw.trim())?),
            _ => None,
        };

        let kind = match self.kind {
            Some(explicit) => explicit,
            None => infer_legacy_opportunity_kind(
                &self.wave,
                &self.role,
                &self.compensation,
                &self.notes,
            ),
        };

        Ok(Opportunity {
            id,
            company_slug,
            company_name: self.company.trim().to_owned(),
            role: self.role.trim().to_owned(),
            req_id: self.req_id.trim().to_owned(),
            ats,
            track,
            kind,
            location: self.location.trim().to_owned(),
            remote_eligible: self.remote_eligible,
            resume: self.resume.trim().to_owned(),
            url: self.url.trim().to_owned(),
            wave: self.wave.trim().to_owned(),
            status,
            applied_date,
            submitted_via,
            notes: self.notes.trim().to_owned(),
        })
    }

    /// Converts a typed `Opportunity` back into a GitHub Pages–compatible tracker row.
    pub fn from_opportunity(opp: &Opportunity) -> Self {
        Self {
            id: opp.id.as_str().to_owned(),
            company: opp.company_name.clone(),
            role: opp.role.clone(),
            req_id: opp.req_id.clone(),
            ats: opp.ats.as_str().to_owned(),
            track: opp.track.as_str().to_owned(),
            location: opp.location.clone(),
            remote_eligible: opp.remote_eligible,
            compensation: opp.kind.compensation_display().to_owned(),
            resume: opp.resume.clone(),
            url: opp.url.clone(),
            wave: opp.wave.clone(),
            status: opp.status.as_tracker_str().to_owned(),
            applied_date: opp.applied_date.clone(),
            submitted_via: opp.submitted_via.as_str().to_owned(),
            notes: opp.notes.clone(),
            kind: Some(opp.kind.clone()),
        }
    }
}

fn infer_legacy_opportunity_kind(
    wave: &str,
    role: &str,
    compensation: &str,
    notes: &str,
) -> OpportunityKind {
    let comp_trimmed = compensation.trim();
    let comp_opt = if comp_trimmed.is_empty() {
        None
    } else {
        Some(comp_trimmed.to_owned())
    };

    let wave_lower = wave.to_ascii_lowercase();
    if wave_lower.contains("b2b") || wave_lower.contains("contract") {
        let combined = format!(
            "{} {} {}",
            role.to_ascii_lowercase(),
            comp_trimmed.to_ascii_lowercase(),
            notes.to_ascii_lowercase()
        );
        let engagement_model = if combined.contains("fractional") {
            EngagementModel::Fractional
        } else if combined.contains("retainer") {
            EngagementModel::Retainer
        } else if combined.contains("task")
            || combined.contains("fixed")
            || combined.contains("sow")
            || combined.contains("3-month")
        {
            EngagementModel::FixedScope
        } else {
            EngagementModel::Hourly
        };

        let billing_entity = if wave_lower.contains("dabney") || combined.contains("dabney.moe") {
            "Dabney.moe".to_owned()
        } else {
            "Independent B2B".to_owned()
        };

        return OpportunityKind::ContractB2B {
            billing_entity,
            rate_range: comp_opt,
            engagement_model,
            sow_stage: SowStage::Lead,
        };
    }

    OpportunityKind::FullTime {
        level: None,
        compensation_range: comp_opt,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TotalsStats {
    pub all: usize,
    pub submitted: usize,
    pub submitted_campaign: usize,
    pub submitted_today: usize,
    pub interviews: usize,
    pub ready_to_submit: usize,
    pub action_needed: usize,
    pub already_applied_prior: usize,
    pub queued: usize,
    pub declined: usize,
    pub closed: usize,
    pub unique_companies_total: usize,
    pub unique_companies_submitted: usize,
    pub daily_goal: u16,
    pub today_date: String,
}

impl TotalsStats {
    /// The daily goal, never below one.
    pub fn effective_daily_goal(&self) -> usize {
        usize::from(self.daily_goal).max(1)
    }

    /// Submissions still needed today to reach the goal.
    pub fn goal_remaining(&self) -> usize {
        self.effective_daily_goal()
            .saturating_sub(self.submitted_today)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KindSplitStats {
    pub full_time_total: usize,
    pub full_time_submitted: usize,
    pub contract_b2b_total: usize,
    pub contract_b2b_submitted: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DateCount {
    pub date: String,
    pub submitted: usize,
    pub cumulative: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanyCount {
    pub company: String,
    pub submitted: usize,
    pub interviews: usize,
    pub ready_to_submit: usize,
    pub action_needed: usize,
    pub prior: usize,
    pub queued: usize,
    pub declined: usize,
    pub closed: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackCount {
    pub track: String,
    pub submitted: usize,
    pub interviews: usize,
    pub ready_to_submit: usize,
    pub action_needed: usize,
    pub prior: usize,
    pub queued: usize,
    pub declined: usize,
    pub closed: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AtsCount {
    pub ats: String,
    pub submitted: usize,
    pub interviews: usize,
    pub agent_auto: usize,
    pub user_submitted: usize,
    pub ready_to_submit: usize,
    pub action_needed: usize,
    pub prior: usize,
    pub queued: usize,
    pub declined: usize,
    pub closed: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeCount {
    pub resume: String,
    pub submitted: usize,
    pub interviews: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusCount {
    pub status: String,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveCount {
    pub wave: String,
    pub submitted: usize,
    pub interviews: usize,
    pub ready_to_submit: usize,
    pub action_needed: usize,
    pub prior: usize,
    pub queued: usize,
    pub declined: usize,
    pub closed: usize,
    pub total: usize,
}

/// Complete aggregate telemetry bundle compatible with GitHub Pages `docs/data/stats.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineStats {
    pub schema_version: u32,
    pub updated_at: String,
    pub campaign_name: String,
    pub totals: TotalsStats,
    pub by_kind: KindSplitStats,
    pub by_date: Vec<DateCount>,
    pub by_company: Vec<CompanyCount>,
    pub by_track: Vec<TrackCount>,
    pub by_ats: Vec<AtsCount>,
    pub by_resume: Vec<ResumeCount>,
    pub by_status: Vec<StatusCount>,
    pub by_wave: Vec<WaveCount>,
}

/// Computes deterministic pipeline statistics over a slice of `Opportunity` records.
pub fn compute_pipeline_stats(
    apps: &[Opportunity],
    daily_goal: u16,
    campaign_name: &str,
    updated_at: &str,
    today: &CalendarDate,
) -> PipelineStats {
    let mut status_counts: BTreeMap<ApplicationStatus, usize> = BTreeMap::new();
    let mut date_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut companies_all: BTreeSet<String> = BTreeSet::new();
    let mut companies_submitted: BTreeSet<String> = BTreeSet::new();

    let mut comp_map: BTreeMap<String, CompanyCount> = BTreeMap::new();
    let mut track_map: BTreeMap<String, TrackCount> = BTreeMap::new();
    let mut ats_map: BTreeMap<String, AtsCount> = BTreeMap::new();
    let mut res_map: BTreeMap<String, ResumeCount> = BTreeMap::new();
    let mut wave_map: BTreeMap<String, WaveCount> = BTreeMap::new();

    let mut kind_split = KindSplitStats {
        full_time_total: 0,
        full_time_submitted: 0,
        contract_b2b_total: 0,
        contract_b2b_submitted: 0,
    };

    for app in apps {
        *status_counts.entry(app.status).or_insert(0) += 1;
        companies_all.insert(app.company_name.clone());

        let is_campaign = app.is_campaign_submission_event(CAMPAIGN_START_DATE);
        if is_campaign {
            companies_submitted.insert(app.company_name.clone());
            if let Some(date) = &app.applied_date {
                *date_counts.entry(date.clone()).or_insert(0) += 1;
            }
        }

        if app.kind.is_contract_b2b() {
            kind_split.contract_b2b_total += 1;
            if is_campaign {
                kind_split.contract_b2b_submitted += 1;
            }
        } else {
            kind_split.full_time_total += 1;
            if is_campaign {
                kind_split.full_time_submitted += 1;
            }
        }

        // byCompany
        let comp = comp_map
            .entry(app.company_name.clone())
            .or_insert_with(|| CompanyCount {
                company: app.company_name.clone(),
                submitted: 0,
                interviews: 0,
                ready_to_submit: 0,
                action_needed: 0,
                prior: 0,
                queued: 0,
                declined: 0,
                closed: 0,
                total: 0,
            });
        comp.total += 1;
        tally_status(
            app.status,
            &mut comp.submitted,
            &mut comp.interviews,
            &mut comp.ready_to_submit,
            &mut comp.action_needed,
            &mut comp.prior,
            &mut comp.queued,
            &mut comp.declined,
            &mut comp.closed,
        );

        // byTrack
        let track_name = app.track.as_str().to_owned();
        let trk = track_map
            .entry(track_name.clone())
            .or_insert_with(|| TrackCount {
                track: track_name,
                submitted: 0,
                interviews: 0,
                ready_to_submit: 0,
                action_needed: 0,
                prior: 0,
                queued: 0,
                declined: 0,
                closed: 0,
                total: 0,
            });
        trk.total += 1;
        tally_status(
            app.status,
            &mut trk.submitted,
            &mut trk.interviews,
            &mut trk.ready_to_submit,
            &mut trk.action_needed,
            &mut trk.prior,
            &mut trk.queued,
            &mut trk.declined,
            &mut trk.closed,
        );

        // byAts
        let ats_name = app.ats.as_str().to_owned();
        let ats = ats_map.entry(ats_name.clone()).or_insert_with(|| AtsCount {
            ats: ats_name,
            submitted: 0,
            interviews: 0,
            agent_auto: 0,
            user_submitted: 0,
            ready_to_submit: 0,
            action_needed: 0,
            prior: 0,
            queued: 0,
            declined: 0,
            closed: 0,
            total: 0,
        });
        ats.total += 1;
        tally_status(
            app.status,
            &mut ats.submitted,
            &mut ats.interviews,
            &mut ats.ready_to_submit,
            &mut ats.action_needed,
            &mut ats.prior,
            &mut ats.queued,
            &mut ats.declined,
            &mut ats.closed,
        );
        if matches!(
            app.status,
            ApplicationStatus::Submitted | ApplicationStatus::Interview
        ) {
            if app.submitted_via == SubmittedVia::AgentAuto {
                ats.agent_auto += 1;
            } else {
                ats.user_submitted += 1;
            }
        }

        // byResume
        if !app.resume.is_empty() {
            let res = res_map
                .entry(app.resume.clone())
                .or_insert_with(|| ResumeCount {
                    resume: app.resume.clone(),
                    submitted: 0,
                    interviews: 0,
                    total: 0,
                });
            res.total += 1;
            if app.status == ApplicationStatus::Interview {
                res.interviews += 1;
                res.submitted += 1;
            } else if is_campaign {
                res.submitted += 1;
            }
        }

        // byWave
        let wave = wave_map
            .entry(app.wave.clone())
            .or_insert_with(|| WaveCount {
                wave: app.wave.clone(),
                submitted: 0,
                interviews: 0,
                ready_to_submit: 0,
                action_needed: 0,
                prior: 0,
                queued: 0,
                declined: 0,
                closed: 0,
                total: 0,
            });
        wave.total += 1;
        tally_status(
            app.status,
            &mut wave.submitted,
            &mut wave.interviews,
            &mut wave.ready_to_submit,
            &mut wave.action_needed,
            &mut wave.prior,
            &mut wave.queued,
            &mut wave.declined,
            &mut wave.closed,
        );
    }

    let today_date = today.to_string();

    let mut by_date = Vec::with_capacity(date_counts.len());
    let mut cumulative = 0usize;
    for (date, submitted) in &date_counts {
        cumulative += *submitted;
        by_date.push(DateCount {
            date: date.clone(),
            submitted: *submitted,
            cumulative,
        });
    }

    let interviews = *status_counts
        .get(&ApplicationStatus::Interview)
        .unwrap_or(&0);
    let submitted_only = *status_counts
        .get(&ApplicationStatus::Submitted)
        .unwrap_or(&0);
    let active_submitted = submitted_only + interviews;
    let submitted_today = *date_counts.get(&today_date).unwrap_or(&0);

    let mut by_company: Vec<CompanyCount> = comp_map.into_values().collect();
    by_company.sort_by(|a, b| {
        b.total
            .cmp(&a.total)
            .then_with(|| b.submitted.cmp(&a.submitted))
            .then_with(|| {
                a.company
                    .to_ascii_lowercase()
                    .cmp(&b.company.to_ascii_lowercase())
            })
    });

    let mut by_track: Vec<TrackCount> = track_map.into_values().collect();
    by_track.sort_by(|a, b| {
        b.total
            .cmp(&a.total)
            .then_with(|| b.submitted.cmp(&a.submitted))
            .then_with(|| a.track.cmp(&b.track))
    });

    let mut by_ats: Vec<AtsCount> = ats_map.into_values().collect();
    by_ats.sort_by(|a, b| {
        b.total
            .cmp(&a.total)
            .then_with(|| b.submitted.cmp(&a.submitted))
            .then_with(|| a.ats.to_ascii_lowercase().cmp(&b.ats.to_ascii_lowercase()))
    });

    let mut by_resume: Vec<ResumeCount> = res_map.into_values().collect();
    by_resume.sort_by(|a, b| {
        b.submitted
            .cmp(&a.submitted)
            .then_with(|| b.total.cmp(&a.total))
            .then_with(|| {
                a.resume
                    .to_ascii_lowercase()
                    .cmp(&b.resume.to_ascii_lowercase())
            })
    });

    let mut by_wave: Vec<WaveCount> = wave_map.into_values().collect();
    by_wave.sort_by(|a, b| {
        b.submitted
            .cmp(&a.submitted)
            .then_with(|| b.total.cmp(&a.total))
            .then_with(|| {
                a.wave
                    .to_ascii_lowercase()
                    .cmp(&b.wave.to_ascii_lowercase())
            })
    });

    let by_status = ApplicationStatus::ALL
        .into_iter()
        .map(|st| StatusCount {
            status: st.as_tracker_str().to_owned(),
            count: *status_counts.get(&st).unwrap_or(&0),
        })
        .collect();

    PipelineStats {
        schema_version: 1,
        updated_at: updated_at.to_owned(),
        campaign_name: campaign_name.to_owned(),
        totals: TotalsStats {
            all: apps.len(),
            submitted: active_submitted,
            submitted_campaign: cumulative,
            submitted_today,
            interviews,
            ready_to_submit: *status_counts
                .get(&ApplicationStatus::ReadyToSubmit)
                .unwrap_or(&0),
            action_needed: *status_counts
                .get(&ApplicationStatus::ActionNeeded)
                .unwrap_or(&0),
            already_applied_prior: *status_counts
                .get(&ApplicationStatus::PriorActive)
                .unwrap_or(&0),
            queued: *status_counts.get(&ApplicationStatus::Queued).unwrap_or(&0),
            declined: *status_counts
                .get(&ApplicationStatus::Declined)
                .unwrap_or(&0),
            closed: *status_counts.get(&ApplicationStatus::Closed).unwrap_or(&0),
            unique_companies_total: companies_all.len(),
            unique_companies_submitted: companies_submitted.len(),
            daily_goal,
            today_date,
        },
        by_kind: kind_split,
        by_date,
        by_company,
        by_track,
        by_ats,
        by_resume,
        by_status,
        by_wave,
    }
}

#[allow(clippy::too_many_arguments)]
fn tally_status(
    status: ApplicationStatus,
    submitted: &mut usize,
    interviews: &mut usize,
    ready_to_submit: &mut usize,
    action_needed: &mut usize,
    prior: &mut usize,
    queued: &mut usize,
    declined: &mut usize,
    closed: &mut usize,
) {
    match status {
        ApplicationStatus::Interview => {
            *interviews += 1;
            *submitted += 1;
        }
        ApplicationStatus::Submitted => *submitted += 1,
        ApplicationStatus::ReadyToSubmit => *ready_to_submit += 1,
        ApplicationStatus::ActionNeeded => *action_needed += 1,
        ApplicationStatus::PriorActive => *prior += 1,
        ApplicationStatus::Queued => *queued += 1,
        ApplicationStatus::Declined => *declined += 1,
        ApplicationStatus::Closed => *closed += 1,
    }
}
