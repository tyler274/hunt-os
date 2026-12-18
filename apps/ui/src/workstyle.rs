//! Work Style Assessment view model.
//!
//! The tab is a forced-choice practice runner. The session plan and per-answer coaching come
//! from [`hunt_domain::assessment`]. This module walks the plan, records one choice per item,
//! and shapes the host's [`AssessmentReport`] for the screen. It does not score a finished
//! session. Saved history arrives through `GET /api/work-style/sessions` and a finished
//! session is posted to `POST /api/work-style/sessions`; the report on that response is the
//! only score the results screen shows. A static snapshot publishes neither, so the runner
//! stays readable and refuses a new submission.
//!
//! Trait bars, the radar, Leadership Principle alignment, the consistency audit and role fit
//! are projections of the report the host returned.

use std::f64::consts::PI;

use hunt_domain::assessment::{
    item_feedback, AssessmentError, AssessmentReport, ChoiceStrength, CoachingRecommendation,
    Corpus, CorpusStats, GapStatus, ItemFeedback, ItemId, ItemResponse, Polarity, Provenance,
    RecommendationPriority, ResponseSet, RoleFit, RolePreset, SessionMode, SessionPlan,
    SessionPreset, TraitScore, WorkTrait, LEADERSHIP_PRINCIPLES_URL, PROVENANCE_STATEMENT,
    THURSTONIAN_IRT_CITATION,
};
use serde::Deserialize;
use serde_json::{json, Value};

/// Shown when the host is a static snapshot or is missing. Practice history stays in local
/// SQLite and is not part of a public export; the runner itself does not need the host.
pub const LOCAL_ONLY_NOTE: &str = "Practice history is stored by the local host in SQLite and \
     is never part of a public snapshot. You can still run a session here; it stays in this \
     tab until the host is available.";

/// Shown while history is loading from a live host, and when the host has no sessions yet.
pub const HISTORY_EMPTY_NOTE: &str =
    "No saved sessions yet. Completed sessions are stored only in your local database.";

/// Shown once history has loaded.
pub const HISTORY_READY_NOTE: &str = "Most recent sessions, stored only in your local database.";

/// Weak-trait focus has no prior scores to aim at.
pub const WEAK_FOCUS_LOCKED: &str = "Weak-Trait Focus unlocks after you complete a session.";

/// Weak-trait focus will use the latest completed session's lowest traits.
pub const WEAK_FOCUS_READY: &str =
    "Weak-Trait Focus targets the lowest traits from your most recent completed session.";

/// A snapshot or a missing host cannot store a session, and this view will not score one itself.
pub const SAVE_UNAVAILABLE: &str =
    "Not saved: start the local host to score this session and keep it in SQLite. A public snapshot does not accept a new submission.";

const RADAR_SIZE: f64 = 320.0;
const RADAR_RADIUS: f64 = 110.0;
const RADAR_LABEL_RADIUS: f64 = 124.0;

/// One saved session, decoded from `GET /api/work-style/sessions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRow {
    pub when: String,
    pub preset: String,
    pub mode: String,
    pub progress: String,
    pub consistency: String,
    pub fit: String,
}

/// `latest_trait_scores` from the history response, used only to seed weak-trait focus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryLoad {
    pub rows: Vec<HistoryRow>,
    pub latest_scores: Vec<TraitScore>,
    pub note: String,
}

/// Setup controls. The seed is caller-supplied so a session is reproducible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setup {
    pub mode: SessionMode,
    pub preset: String,
    pub role: RolePreset,
    pub seed: String,
}

impl Setup {
    pub fn exam_quick(role: RolePreset, seed: impl Into<String>) -> Self {
        Self {
            mode: SessionMode::ExamSimulation,
            preset: "quick_drill".to_owned(),
            role,
            seed: seed.into(),
        }
    }
}

/// The four answer buttons, in the order the keys 1–4 select them.
pub fn choices() -> [ChoiceStrength; 4] {
    ChoiceStrength::ALL
}

/// Short label printed on a choice pill. The side is shown by which column the pill sits in.
pub fn choice_caption(choice: ChoiceStrength) -> &'static str {
    match choice {
        ChoiceStrength::MostLikeLeft | ChoiceStrength::MostLikeRight => "Most like me",
        ChoiceStrength::MoreLikeLeft | ChoiceStrength::MoreLikeRight => "More like me",
    }
}

/// Keyboard shortcut for a choice, matching the static runner (`1` through `4`).
pub fn choice_key(choice: ChoiceStrength) -> &'static str {
    match choice {
        ChoiceStrength::MostLikeLeft => "1",
        ChoiceStrength::MoreLikeLeft => "2",
        ChoiceStrength::MoreLikeRight => "3",
        ChoiceStrength::MostLikeRight => "4",
    }
}

/// Preset names offered in the setup menu, in display order.
pub fn preset_options() -> [(&'static str, &'static str, usize); 4] {
    [
        (
            "quick_drill",
            SessionPreset::QuickDrill.label(),
            SessionPreset::QUICK_DRILL_ITEMS,
        ),
        (
            "full_simulation",
            SessionPreset::FullSimulation.label(),
            SessionPreset::FULL_SIMULATION_ITEMS,
        ),
        (
            "weak_trait_focus",
            "Weak-Trait Focus",
            SessionPreset::WEAK_TRAIT_FOCUS_ITEMS,
        ),
        (
            "tricky_pairs_only",
            SessionPreset::TrickyPairsOnly.label(),
            SessionPreset::TRICKY_PAIRS_ITEMS,
        ),
    ]
}

/// Roles offered in the setup menu.
pub fn role_options() -> [RolePreset; 3] {
    RolePreset::ALL
}

/// Corpus coverage shown under the start button.
pub fn corpus_summary(stats: &CorpusStats) -> String {
    format!(
        "{} original items · {} statements · {} trait pairs, each repeated with flipped sides",
        stats.items, stats.statements, stats.trait_pairs_covered
    )
}

/// Built-in corpus coverage. The corpus is validated once and shared.
pub fn builtin_corpus_summary() -> String {
    corpus_summary(&Corpus::builtin().stats())
}

/// Parses a decimal seed. Blank and non-numeric input is rejected before a session starts.
pub fn parse_seed(raw: &str) -> Result<u64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a numeric seed. The same seed always draws the same items.".to_owned());
    }
    trimmed.parse::<u64>().map_err(|err| {
        format!(
            "Seed must be a whole number from 0 to {}; got {trimmed:?} ({err}).",
            u64::MAX
        )
    })
}

/// One statement of the item currently on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptSide {
    pub text: String,
    pub trait_label: String,
}

/// The question card: position, both statements, and the choice recorded so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptCard {
    pub index: usize,
    pub total: usize,
    pub answered: usize,
    pub position_label: String,
    pub progress_percent: u8,
    pub left: PromptSide,
    pub right: PromptSide,
    pub selected: Option<ChoiceStrength>,
    pub can_go_back: bool,
    pub can_advance: bool,
    pub advance_label: &'static str,
    pub mode_label: &'static str,
    pub training: bool,
}

/// A session in progress. Answers stay aligned with the plan; `None` is an unanswered item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runner {
    plan: SessionPlan,
    role: RolePreset,
    answers: Vec<Option<ChoiceStrength>>,
    index: usize,
}

impl Runner {
    /// Draws a session from the built-in corpus. Weak-trait focus uses `prior` when the preset
    /// name asks for it and returns [`AssessmentError::MissingFocusTraits`] when `prior` is empty.
    pub fn start(setup: &Setup, prior: Option<&[TraitScore]>) -> Result<Self, String> {
        let seed = parse_seed(&setup.seed)?;
        let preset = SessionPreset::parse(&setup.preset, &[], prior).map_err(preset_error)?;
        let plan = generate_plan(preset, setup.mode, seed)?;
        let count = plan.item_ids.len();
        Ok(Self {
            plan,
            role: setup.role,
            answers: vec![None; count],
            index: 0,
        })
    }

    pub fn plan(&self) -> &SessionPlan {
        &self.plan
    }

    pub fn role(&self) -> RolePreset {
        self.role
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn len(&self) -> usize {
        self.answers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.answers.is_empty()
    }

    pub fn answered(&self) -> usize {
        self.answers
            .iter()
            .filter(|choice| choice.is_some())
            .count()
    }

    /// Records the choice for the item on screen. An item keeps one answer; choosing again
    /// replaces it.
    pub fn choose(&mut self, choice: ChoiceStrength) {
        if let Some(slot) = self.answers.get_mut(self.index) {
            *slot = Some(choice);
        }
    }

    /// Moves to the previous item. The first item stays put.
    pub fn back(&mut self) {
        self.index = self.index.saturating_sub(1);
    }

    /// Moves to the next item once the current one has an answer.
    ///
    /// Returns `Ok(true)` when the session is complete and ready to score, `Ok(false)` when
    /// another item remains, and `Err` when the current item has no answer yet.
    pub fn advance(&mut self) -> Result<bool, String> {
        if self.answers.get(self.index).copied().flatten().is_none() {
            return Err("Choose an answer before continuing.".to_owned());
        }
        if self.index + 1 >= self.answers.len() {
            return Ok(true);
        }
        self.index += 1;
        Ok(false)
    }

    /// Answers given through `index`, in plan order. Training feedback only sees these, so a
    /// later answer cannot leak into an earlier coach card.
    pub fn responses_through(&self, index: usize) -> Result<Vec<ItemResponse>, String> {
        self.answers
            .iter()
            .zip(self.plan.item_ids.iter())
            .take(index + 1)
            .map(|(choice, item_id)| {
                choice
                    .map(|choice| ItemResponse {
                        item_id: item_id.clone(),
                        choice,
                    })
                    .ok_or_else(|| "Choose an answer before continuing.".to_owned())
            })
            .collect()
    }

    /// Every answer, in plan order. Finishing requires each item to have one.
    pub fn responses(&self) -> Result<Vec<ItemResponse>, String> {
        if self.answers.iter().any(Option::is_none) {
            return Err("Answer every item before finishing the session.".to_owned());
        }
        self.responses_through(self.answers.len().saturating_sub(1))
    }

    /// The question card for the item on screen.
    pub fn card(&self) -> Result<PromptCard, String> {
        let corpus = Corpus::builtin();
        let item_id = self
            .plan
            .item_ids
            .get(self.index)
            .ok_or_else(|| "This session has no item at the current position.".to_owned())?;
        let item = corpus
            .get(item_id)
            .map_err(|err| format!("session item: {err}"))?;
        let total = self.answers.len().max(1);
        let answered = self.answered();
        let last = self.index + 1 == self.answers.len();
        Ok(PromptCard {
            index: self.index,
            total: self.answers.len(),
            answered,
            position_label: format!("Question {} of {}", self.index + 1, self.answers.len()),
            progress_percent: percent(answered, total),
            left: PromptSide {
                text: item.left().text.clone(),
                trait_label: item.left().trait_id.label().to_owned(),
            },
            right: PromptSide {
                text: item.right().text.clone(),
                trait_label: item.right().trait_id.label().to_owned(),
            },
            selected: self.answers[self.index],
            can_go_back: self.index > 0,
            can_advance: self.answers[self.index].is_some(),
            advance_label: if last { "Finish" } else { "Next" },
            mode_label: mode_label(self.plan.mode),
            training: self.plan.mode == SessionMode::Training,
        })
    }

    /// Coach card for the item on screen. Exam mode and an unanswered item return `None`:
    /// the real assessment shows nothing until the end.
    pub fn coach(&self) -> Result<Option<CoachCard>, String> {
        if self.plan.mode != SessionMode::Training || self.answers[self.index].is_none() {
            return Ok(None);
        }
        let responses = self.responses_through(self.index)?;
        let set = ResponseSet::new(Corpus::builtin(), &responses)
            .map_err(|err| format!("coach: {err}"))?;
        Ok(item_feedback(&set, self.index).map(CoachCard::from_feedback))
    }

    /// Body for `POST /api/work-style/sessions`. The host scores the answers and returns the
    /// report; this runner does not. The host regenerates the plan from the preset, mode and
    /// seed, so only a plan this runner started will store.
    pub fn save_body(&self) -> Result<Value, String> {
        Ok(json!({
            "plan": self.plan,
            "role": self.role,
            "responses": self.responses()?,
        }))
    }
}

fn generate_plan(
    preset: SessionPreset,
    mode: SessionMode,
    seed: u64,
) -> Result<SessionPlan, String> {
    hunt_domain::assessment::generate_session(Corpus::builtin(), preset, mode, seed)
        .map_err(|err| format!("Could not start the session: {err}"))
}

fn preset_error(err: AssessmentError) -> String {
    match err {
        AssessmentError::MissingFocusTraits => WEAK_FOCUS_LOCKED.to_owned(),
        other => format!("Could not start the session: {other}"),
    }
}

fn mode_label(mode: SessionMode) -> &'static str {
    match mode {
        SessionMode::ExamSimulation => "Exam Simulation",
        SessionMode::Training => "Training / Coach",
    }
}

fn percent(part: usize, total: usize) -> u8 {
    let total = u32::try_from(total).unwrap_or(1).max(1);
    let part = u32::try_from(part).unwrap_or(0).min(total);
    u8::try_from((part * 100) / total).unwrap_or(100)
}

/// One side of a coach or debrief card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoachSide {
    pub which: &'static str,
    pub text: String,
    pub trait_label: String,
    pub polarity: &'static str,
    pub polarity_class: &'static str,
    pub delta: String,
    pub negative: bool,
    pub chosen: bool,
}

/// Training feedback for the item just answered, projected from [`ItemFeedback`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoachCard {
    pub heading: String,
    pub choice: String,
    pub left: CoachSide,
    pub right: CoachSide,
    pub strength_note: String,
    pub pair_explanation: String,
    pub conflicts: Vec<String>,
    pub consistent: bool,
    pub negative_warning: Option<String>,
    pub rationale: String,
    pub coaching_tip: String,
    pub principles: Vec<(String, String)>,
}

impl CoachCard {
    fn from_feedback(feedback: ItemFeedback) -> Self {
        Self {
            heading: format!("Q{} · {}", feedback.position, feedback.pair_kind_label),
            choice: format!("You chose: {}", feedback.choice_label),
            left: coach_side("Left", &feedback.left),
            right: coach_side("Right", &feedback.right),
            strength_note: feedback.strength_note,
            pair_explanation: feedback.pair_kind_explanation,
            consistent: feedback.conflicts.is_empty(),
            conflicts: feedback
                .conflicts
                .iter()
                .map(|note| note.explanation.clone())
                .collect(),
            negative_warning: feedback.negative_most_warning,
            rationale: feedback.rationale,
            coaching_tip: format!("Tip: {}", feedback.coaching_tip),
            principles: feedback
                .principles
                .iter()
                .map(|note| (note.label.clone(), note.summary.clone()))
                .collect(),
        }
    }
}

fn coach_side(which: &'static str, side: &hunt_domain::assessment::SideBreakdown) -> CoachSide {
    CoachSide {
        which,
        text: side.text.clone(),
        trait_label: side.trait_label.clone(),
        polarity: side.polarity.label(),
        polarity_class: polarity_class(side.polarity),
        delta: signed(side.delta),
        negative: side.delta < 0,
        chosen: side.chosen,
    }
}

fn polarity_class(polarity: Polarity) -> &'static str {
    match polarity {
        Polarity::Positive => "wsa-polarity-positive",
        Polarity::NeutralHedged => "wsa-polarity-neutral_hedged",
        Polarity::Negative => "wsa-polarity-negative",
    }
}

fn signed(delta: i32) -> String {
    if delta > 0 {
        format!("+{delta}")
    } else {
        delta.to_string()
    }
}

/// A trait bar. `fill` is the normalized score; `band` is the role target, when measured.
#[derive(Debug, Clone, PartialEq)]
pub struct TraitBar {
    pub label: String,
    pub score: String,
    pub fill_percent: u8,
    pub band_left: u8,
    pub band_width: u8,
    pub show_band: bool,
    pub band_title: String,
    pub status_class: &'static str,
    pub meta: String,
}

/// One vertex of the radar, in SVG user space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RadarPoint {
    pub x: f64,
    pub y: f64,
}

impl RadarPoint {
    fn pair(self) -> String {
        format!("{:.2},{:.2}", self.x, self.y)
    }
}

/// A radar polygon. Points are space-separated `x,y` pairs, ready for an SVG `points` attribute.
#[derive(Debug, Clone, PartialEq)]
pub struct RadarShape {
    pub points: String,
    pub class_name: &'static str,
}

/// Axis label placed outside the radar.
#[derive(Debug, Clone, PartialEq)]
pub struct RadarLabel {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub anchor: &'static str,
}

/// The trait radar: concentric rings, the role-band minimum, the score shape, and axis labels.
#[derive(Debug, Clone, PartialEq)]
pub struct RadarChart {
    pub size: f64,
    pub center: f64,
    pub label: String,
    pub rings: Vec<RadarShape>,
    pub axes: Vec<(f64, f64)>,
    pub band: RadarShape,
    pub score: RadarShape,
    pub labels: Vec<RadarLabel>,
}

/// One Leadership Principle row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrincipleRow {
    pub label: String,
    pub summary: String,
    pub score: u8,
    pub traits: String,
}

/// One consistency finding, with the debrief positions it cites.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindingRow {
    pub title: &'static str,
    pub severity: String,
    pub severity_class: &'static str,
    pub explanation: String,
    pub citations: Vec<usize>,
}

/// One coaching recommendation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecommendationRow {
    pub priority: &'static str,
    pub priority_class: &'static str,
    pub title: String,
    pub detail: String,
}

/// One debrief entry. `position` is the zero-based index into the report debrief.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebriefRow {
    pub position: usize,
    pub label: String,
    pub detail: String,
}

/// The results dashboard. Every number comes from the domain report.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportView {
    pub consistency: u8,
    pub fit: u8,
    pub fit_label: String,
    pub answered: usize,
    pub answered_label: String,
    pub traits: Vec<TraitBar>,
    pub radar: RadarChart,
    pub principles: Vec<PrincipleRow>,
    pub audit_summary: String,
    pub findings: Vec<FindingRow>,
    pub role_summary: String,
    pub recommendations: Vec<RecommendationRow>,
    pub debrief: Vec<DebriefRow>,
    pub provenance: String,
    pub scores: Vec<TraitScore>,
}

impl ReportView {
    /// The report the host scored. `POST /api/work-style/sessions` and
    /// `GET /api/work-style/sessions/{id}/report` both return this object under `report`.
    /// A body without that object is not a host score.
    pub fn from_host(body: &Value, plan: &[ItemId]) -> Result<Self, String> {
        let report = body
            .get("report")
            .ok_or_else(|| "host report: missing report".to_owned())?;
        let report: AssessmentReport =
            serde_json::from_value(report.clone()).map_err(|err| format!("host report: {err}"))?;
        Ok(Self::from_report(&report, plan))
    }

    pub fn from_report(report: &AssessmentReport, plan: &[ItemId]) -> Self {
        let fit = &report.role_fit;
        Self {
            consistency: report.consistency.score.value(),
            fit: fit.fit.value(),
            fit_label: fit.label.clone(),
            answered: report.answered,
            answered_label: format!("{} answered", report.answered),
            traits: trait_bars(&report.traits, fit),
            radar: radar(&report.traits, fit),
            principles: report
                .principles
                .iter()
                .map(|score| PrincipleRow {
                    label: score.label.clone(),
                    summary: score.summary.clone(),
                    score: score.score.value(),
                    traits: score
                        .traits
                        .iter()
                        .map(|trait_id| trait_id.label())
                        .collect::<Vec<_>>()
                        .join(", "),
                })
                .collect(),
            audit_summary: report.consistency.summary.clone(),
            findings: report
                .consistency
                .findings
                .iter()
                .map(|finding| finding_row(finding, plan))
                .collect(),
            role_summary: role_summary(fit),
            recommendations: fit.recommendations.iter().map(recommendation_row).collect(),
            debrief: report
                .debrief
                .iter()
                .enumerate()
                .map(|(position, feedback)| DebriefRow {
                    position,
                    label: format!("Q{}", feedback.position),
                    detail: format!("{} · {}", feedback.pair_kind_label, feedback.choice_label),
                })
                .collect(),
            provenance: provenance_line(&report.provenance),
            scores: report.traits.clone(),
        }
    }

    /// Coach card for a debrief entry. The position is the zero-based debrief index.
    pub fn debrief_card(&self, responses: &[ItemResponse], position: usize) -> Option<CoachCard> {
        let set = ResponseSet::new(Corpus::builtin(), responses).ok()?;
        item_feedback(&set, position).map(CoachCard::from_feedback)
    }
}

fn trait_bars(traits: &[TraitScore], fit: &RoleFit) -> Vec<TraitBar> {
    traits
        .iter()
        .map(|score| {
            let gap = fit.gaps.iter().find(|gap| gap.trait_id == score.trait_id);
            let measured = score.appearances > 0;
            let (status_class, meta) = match gap {
                Some(gap) => {
                    let status = gap_label(gap.status);
                    let range = format!("{}–{}", gap.band.min().value(), gap.band.max().value());
                    (
                        gap_class(gap.status),
                        format!("{status} target {range} · {} items", score.appearances),
                    )
                }
                None => (
                    "wsa-status-unmeasured",
                    format!("{} items", score.appearances),
                ),
            };
            TraitBar {
                label: score.label.clone(),
                score: if measured {
                    score.score.value().to_string()
                } else {
                    "—".to_owned()
                },
                fill_percent: if measured { score.score.value() } else { 0 },
                band_left: gap.map(|gap| gap.band.min().value()).unwrap_or(0),
                band_width: gap
                    .map(|gap| {
                        gap.band
                            .max()
                            .value()
                            .saturating_sub(gap.band.min().value())
                    })
                    .unwrap_or(0),
                show_band: gap.is_some() && measured,
                band_title: gap
                    .map(|gap| {
                        format!(
                            "Target {}–{}",
                            gap.band.min().value(),
                            gap.band.max().value()
                        )
                    })
                    .unwrap_or_default(),
                status_class,
                meta,
            }
        })
        .collect()
}

fn gap_label(status: GapStatus) -> &'static str {
    match status {
        GapStatus::Within => "Within",
        GapStatus::Below => "Below",
        GapStatus::Above => "Above",
        GapStatus::Unmeasured => "Not measured",
    }
}

fn gap_class(status: GapStatus) -> &'static str {
    match status {
        GapStatus::Within => "wsa-status-within",
        GapStatus::Below => "wsa-status-below",
        GapStatus::Above => "wsa-status-above",
        GapStatus::Unmeasured => "wsa-status-unmeasured",
    }
}

fn radar(traits: &[TraitScore], fit: &RoleFit) -> RadarChart {
    let n = traits.len().max(1);
    let center = RADAR_SIZE / 2.0;
    let point = |index: usize, value: f64| -> RadarPoint {
        let angle = -PI / 2.0 + (2.0 * PI * index as f64) / n as f64;
        let distance = (RADAR_RADIUS * value) / 100.0;
        RadarPoint {
            x: center + distance * angle.cos(),
            y: center + distance * angle.sin(),
        }
    };
    let shape = |values: &[f64], class_name| RadarShape {
        points: values
            .iter()
            .enumerate()
            .map(|(index, value)| point(index, *value).pair())
            .collect::<Vec<_>>()
            .join(" "),
        class_name,
    };
    let rings = [25.0, 50.0, 75.0, 100.0]
        .into_iter()
        .map(|ring| {
            let values = vec![ring; n];
            shape(&values, "wsa-radar-ring")
        })
        .collect();
    let band_values: Vec<f64> = traits
        .iter()
        .map(|score| {
            fit.gaps
                .iter()
                .find(|gap| gap.trait_id == score.trait_id)
                .map(|gap| f64::from(gap.band.min().value()))
                .unwrap_or(0.0)
        })
        .collect();
    let score_values: Vec<f64> = traits
        .iter()
        .map(|score| {
            if score.appearances == 0 {
                0.0
            } else {
                f64::from(score.score.value())
            }
        })
        .collect();
    let labels = traits
        .iter()
        .enumerate()
        .map(|(index, score)| {
            let at = point(index, RADAR_LABEL_RADIUS / RADAR_RADIUS * 100.0);
            let anchor = if (at.x - center).abs() < 8.0 {
                "middle"
            } else if at.x > center {
                "start"
            } else {
                "end"
            };
            RadarLabel {
                text: score
                    .label
                    .split_once(' ')
                    .map(|(first, _)| first.to_owned())
                    .unwrap_or_else(|| score.label.clone()),
                x: at.x,
                y: at.y,
                anchor,
            }
        })
        .collect();
    let axes = (0..n)
        .map(|index| {
            let at = point(index, 100.0);
            (at.x, at.y)
        })
        .collect();
    let label = traits
        .iter()
        .map(|score| format!("{} {}", score.label, score.score.value()))
        .collect::<Vec<_>>()
        .join(", ");
    RadarChart {
        size: RADAR_SIZE,
        center,
        label: format!("Trait radar: {label}"),
        rings,
        axes,
        band: shape(&band_values, "wsa-radar-band"),
        score: shape(&score_values, "wsa-radar-score"),
        labels,
    }
}

fn finding_row(
    finding: &hunt_domain::assessment::ConsistencyFinding,
    plan: &[ItemId],
) -> FindingRow {
    use hunt_domain::assessment::ConsistencyFinding;
    match finding {
        ConsistencyFinding::DirectReversal {
            severity,
            earlier,
            later,
            explanation,
            ..
        } => FindingRow {
            title: "Direct reversal",
            severity: severity_label(*severity).to_owned(),
            severity_class: severity_class(*severity),
            explanation: explanation.clone(),
            citations: unique_positions(&[earlier.position, later.position]),
        },
        ConsistencyFinding::TransitivityCycle { edges, explanation } => FindingRow {
            title: "Transitivity cycle",
            severity: String::new(),
            severity_class: "",
            explanation: explanation.clone(),
            citations: unique_positions(
                &edges
                    .iter()
                    .flat_map(|edge| {
                        edge.items.iter().filter_map(|id| {
                            plan.iter()
                                .position(|planned| planned == id)
                                .map(|index| index + 1)
                        })
                    })
                    .collect::<Vec<_>>(),
            ),
        },
        ConsistencyFinding::NegativeMostLikeMe {
            citation,
            explanation,
            ..
        } => FindingRow {
            title: "Negative \"Most like me\"",
            severity: String::new(),
            severity_class: "",
            explanation: explanation.clone(),
            citations: unique_positions(&[citation.position]),
        },
    }
}

fn unique_positions(positions: &[usize]) -> Vec<usize> {
    let mut out: Vec<usize> = positions
        .iter()
        .copied()
        .filter(|position| *position > 0)
        .map(|position| position - 1)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn severity_label(severity: hunt_domain::assessment::FindingSeverity) -> &'static str {
    match severity {
        hunt_domain::assessment::FindingSeverity::Major => "major",
        hunt_domain::assessment::FindingSeverity::Minor => "minor",
    }
}

fn severity_class(severity: hunt_domain::assessment::FindingSeverity) -> &'static str {
    match severity {
        hunt_domain::assessment::FindingSeverity::Major => "wsa-finding-major",
        hunt_domain::assessment::FindingSeverity::Minor => "wsa-finding-minor",
    }
}

fn role_summary(fit: &RoleFit) -> String {
    format!(
        "{}: fit {}/100, {} of {} measured traits inside the target band.",
        fit.label,
        fit.fit.value(),
        fit.within,
        fit.measured
    )
}

fn recommendation_row(recommendation: &CoachingRecommendation) -> RecommendationRow {
    RecommendationRow {
        priority: match recommendation.priority {
            RecommendationPriority::High => "High",
            RecommendationPriority::Medium => "Medium",
            RecommendationPriority::Low => "Low",
        },
        priority_class: match recommendation.priority {
            RecommendationPriority::High => "wsa-rec-high",
            RecommendationPriority::Medium => "wsa-rec-medium",
            RecommendationPriority::Low => "wsa-rec-low",
        },
        title: recommendation.title.clone(),
        detail: recommendation.detail.clone(),
    }
}

fn provenance_line(provenance: &Provenance) -> String {
    format!(
        "{} Methodology: {}",
        provenance.statement, provenance.methodology_citation
    )
}

/// Candidate guide content. All of it is public methodology; none of it is a candidate answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuideContent {
    pub provenance: String,
    pub principles_url: &'static str,
    pub citation: &'static str,
    pub pair_kinds: Vec<(&'static str, &'static str)>,
    pub traits: Vec<GuideTrait>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuideTrait {
    pub label: &'static str,
    pub description: &'static str,
    pub principles: String,
}

pub fn guide() -> GuideContent {
    use hunt_domain::assessment::PairKind;
    GuideContent {
        provenance: PROVENANCE_STATEMENT.to_owned(),
        principles_url: LEADERSHIP_PRINCIPLES_URL,
        citation: THURSTONIAN_IRT_CITATION,
        pair_kinds: PairKind::ALL
            .into_iter()
            .map(|kind| (kind.label(), kind.explanation()))
            .collect(),
        traits: WorkTrait::ALL
            .into_iter()
            .map(|trait_id| GuideTrait {
                label: trait_id.label(),
                description: trait_id.description(),
                principles: trait_id
                    .principles()
                    .iter()
                    .map(|principle| principle.label())
                    .collect::<Vec<_>>()
                    .join(", "),
            })
            .collect(),
    }
}

/// Decodes `GET /api/work-style/sessions`. Unknown rows are skipped; a body that is not the
/// history document is an error the view can show without discarding the runner.
pub fn history_from_json(body: &Value) -> Result<HistoryLoad, String> {
    let parsed: HistoryBody =
        serde_json::from_value(body.clone()).map_err(|err| format!("history: {err}"))?;
    let rows = parsed
        .sessions
        .into_iter()
        .map(|session| HistoryRow {
            when: session_when(&session.completed_at, &session.created_at),
            preset: session.preset.replace('_', " "),
            mode: match session.mode.as_deref() {
                Some("training") => "training".to_owned(),
                _ => "exam".to_owned(),
            },
            progress: format!("{}/{} answered", session.answered, session.total),
            consistency: session
                .consistency_score
                .map(|score| format!("consistency {score}"))
                .unwrap_or_else(|| "in progress".to_owned()),
            fit: session
                .role_fit_score
                .map(|score| format!("fit {score}"))
                .unwrap_or_default(),
        })
        .collect::<Vec<_>>();
    let note = if rows.is_empty() {
        HISTORY_EMPTY_NOTE.to_owned()
    } else {
        HISTORY_READY_NOTE.to_owned()
    };
    Ok(HistoryLoad {
        rows,
        latest_scores: parsed.latest_trait_scores.unwrap_or_default(),
        note,
    })
}

fn session_when(completed: &Option<String>, created: &str) -> String {
    let raw = completed
        .as_deref()
        .filter(|value| !value.is_empty())
        .unwrap_or(created);
    let mut shown = raw.chars().take(16).collect::<String>();
    if let Some(split) = shown.find('T') {
        shown.replace_range(split..=split, " ");
    }
    shown
}

#[derive(Debug, Deserialize)]
struct HistoryBody {
    #[serde(default)]
    sessions: Vec<HistorySession>,
    #[serde(default)]
    latest_trait_scores: Option<Vec<TraitScore>>,
}

#[derive(Debug, Deserialize)]
struct HistorySession {
    #[serde(default)]
    preset: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    answered: usize,
    #[serde(default)]
    total: usize,
    #[serde(default)]
    consistency_score: Option<u8>,
    #[serde(default)]
    role_fit_score: Option<u8>,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    completed_at: Option<String>,
}

/// Reads the saved session id out of `POST /api/work-style/sessions`.
pub fn saved_session_id(body: &Value) -> Option<String> {
    body.get("session")?.get("id")?.as_str().map(str::to_owned)
}

/// The report the host scored. `POST /api/work-style/sessions` and
/// `GET /api/work-style/sessions/{id}/report` both return this object under `report`.
/// A body without that object is not a host score.
pub fn report_from_host(body: &Value, plan: &[ItemId]) -> Result<ReportView, String> {
    let report = body
        .get("report")
        .ok_or_else(|| "host report: missing report".to_owned())?;
    let report: AssessmentReport =
        serde_json::from_value(report.clone()).map_err(|err| format!("host report: {err}"))?;
    Ok(ReportView::from_report(&report, plan))
}

/// Note under the setup controls once history has loaded.
pub fn weak_focus_note(has_prior: bool) -> &'static str {
    if has_prior {
        WEAK_FOCUS_READY
    } else {
        WEAK_FOCUS_LOCKED
    }
}

/// Whether the results screen should offer to persist. A snapshot or a missing host cannot.
pub fn can_persist(read_only: bool) -> bool {
    !read_only
}

#[cfg(test)]
mod tests {
    use super::*;
    use hunt_domain::assessment::{
        build_report, generate_session, ChoiceStrength, Corpus, ResponseSet, SessionMode,
    };

    fn setup(mode: SessionMode, preset: &str, seed: &str) -> Setup {
        Setup {
            mode,
            preset: preset.to_owned(),
            role: RolePreset::AmazonSde,
            seed: seed.to_owned(),
        }
    }

    fn answer_all(runner: &mut Runner, choice: ChoiceStrength) {
        for _ in 0..runner.len() {
            runner.choose(choice);
            if runner.advance().expect("advance") {
                break;
            }
        }
    }

    #[test]
    fn quick_drill_is_deterministic_and_walks_every_item() {
        let first = Runner::start(
            &setup(SessionMode::ExamSimulation, "quick_drill", "42"),
            None,
        )
        .expect("start");
        let second = Runner::start(
            &setup(SessionMode::ExamSimulation, "quick_drill", "42"),
            None,
        )
        .expect("start again");
        assert_eq!(first.plan(), second.plan());
        assert_eq!(first.len(), SessionPreset::QUICK_DRILL_ITEMS);
        assert_eq!(
            first.card().expect("card").position_label,
            "Question 1 of 15"
        );
        assert!(!first.card().expect("card").can_advance);
        assert!(first.coach().expect("coach").is_none());

        let mut runner = first;
        assert!(runner.advance().is_err());
        runner.choose(ChoiceStrength::MostLikeLeft);
        assert!(runner.card().expect("card").can_advance);
        assert!(!runner.advance().expect("not done"));
        assert_eq!(runner.index(), 1);
        runner.back();
        assert_eq!(runner.index(), 0);
        assert_eq!(
            runner.card().expect("card").selected,
            Some(ChoiceStrength::MostLikeLeft)
        );
        answer_all(&mut runner, ChoiceStrength::MoreLikeRight);
        let body = runner.save_body().expect("every item answered");
        assert_eq!(
            body.get("responses")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(15)
        );
    }

    #[test]
    fn an_in_progress_run_counts_answered_prompts() {
        let mut runner = Runner::start(
            &setup(SessionMode::ExamSimulation, "quick_drill", "42"),
            None,
        )
        .expect("start");
        let before = runner.card().expect("card");
        assert_eq!(before.answered, 0);
        assert_eq!(before.progress_percent, 0);
        assert_eq!(before.total, 15);
        runner.choose(ChoiceStrength::MostLikeLeft);
        let after = runner.card().expect("card");
        assert_eq!(after.answered, 1);
        assert_eq!(after.progress_percent, percent(1, 15));
        assert!(after.can_advance);
        assert!(
            runner.save_body().is_err(),
            "an unfinished run is not submitted"
        );
        assert!(!can_persist(true), "a snapshot refuses a new submission");
        assert!(can_persist(false));
    }

    #[test]
    fn training_coach_uses_only_the_domain_feedback() {
        let mut runner =
            Runner::start(&setup(SessionMode::Training, "quick_drill", "7"), None).expect("start");
        assert!(runner.coach().expect("unanswered").is_none());
        runner.choose(ChoiceStrength::MostLikeLeft);
        let coach = runner.coach().expect("coach").expect("shown");
        assert!(coach.heading.starts_with("Q1 ·"));
        assert!(coach.choice.contains("Most like me"));
        assert!(coach.left.chosen ^ coach.right.chosen);
        let responses = runner.responses_through(0).expect("responses");
        let set = ResponseSet::new(Corpus::builtin(), &responses).expect("set");
        let feedback = item_feedback(&set, 0).expect("feedback");
        assert_eq!(coach.rationale, feedback.rationale);
        assert_eq!(coach.strength_note, feedback.strength_note);
    }

    #[test]
    fn the_finished_report_is_the_one_the_host_returned() {
        let mut runner = Runner::start(
            &setup(SessionMode::ExamSimulation, "tricky_pairs_only", "99"),
            None,
        )
        .expect("start");
        answer_all(&mut runner, ChoiceStrength::MostLikeLeft);
        let responses = runner.responses().expect("responses");
        let set = ResponseSet::new(Corpus::builtin(), &responses).expect("set");
        // The fixture is what `POST /api/work-style/sessions` returns. The view only decodes it.
        let host_report = build_report(&set, RolePreset::AmazonSde);
        let body = json!({
            "session": { "id": "wsa-host" },
            "report": host_report,
        });
        let view = report_from_host(&body, runner.plan().item_ids.as_slice()).expect("host report");
        assert_eq!(view.answered, host_report.answered);
        assert_eq!(view.consistency, host_report.consistency.score.value());
        assert_eq!(view.fit, host_report.role_fit.fit.value());
        assert_eq!(view.scores, host_report.traits);
        assert_eq!(view.principles.len(), host_report.principles.len());
        assert_eq!(view.findings.len(), host_report.consistency.findings.len());
        assert_eq!(view.debrief.len(), host_report.debrief.len());
        assert_eq!(view.radar.rings.len(), 4);
        assert!(view.radar.score.points.contains(','));
        assert!(!view.provenance.contains("style="));
        assert_eq!(saved_session_id(&body).as_deref(), Some("wsa-host"));
        assert!(report_from_host(&json!({"session": {"id": "wsa-host"}}), &[]).is_err());
    }

    #[test]
    fn the_same_seed_matches_generate_session() {
        let runner = Runner::start(
            &setup(SessionMode::Training, "full_simulation", "12345"),
            None,
        )
        .expect("start");
        let plan = generate_session(
            Corpus::builtin(),
            SessionPreset::FullSimulation,
            SessionMode::Training,
            12_345,
        )
        .expect("plan");
        assert_eq!(runner.plan(), &plan);
        assert_eq!(plan.item_ids.len(), SessionPreset::FULL_SIMULATION_ITEMS);
    }

    #[test]
    fn weak_focus_needs_prior_scores_and_then_starts() {
        let weak = setup(SessionMode::ExamSimulation, "weak_trait_focus", "5");
        let err = Runner::start(&weak, None).expect_err("locked");
        assert_eq!(err, WEAK_FOCUS_LOCKED);

        let mut prior_runner = Runner::start(
            &setup(SessionMode::ExamSimulation, "quick_drill", "5"),
            None,
        )
        .expect("prior");
        answer_all(&mut prior_runner, ChoiceStrength::MoreLikeLeft);
        let responses = prior_runner.responses().expect("responses");
        let set = ResponseSet::new(Corpus::builtin(), &responses).expect("set");
        let prior = build_report(&set, RolePreset::AmazonSde);
        let focused = Runner::start(&weak, Some(&prior.traits)).expect("unlocked");
        assert_eq!(focused.len(), SessionPreset::WEAK_TRAIT_FOCUS_ITEMS);
        assert_eq!(weak_focus_note(false), WEAK_FOCUS_LOCKED);
        assert_eq!(weak_focus_note(true), WEAK_FOCUS_READY);
    }

    #[test]
    fn bad_seeds_and_presets_fail_before_a_session_exists() {
        assert!(parse_seed("").is_err());
        assert!(parse_seed("nope").is_err());
        assert_eq!(parse_seed(" 16 ").expect("seed"), 16);
        let err = Runner::start(
            &setup(SessionMode::ExamSimulation, "not_a_preset", "1"),
            None,
        )
        .expect_err("preset");
        assert!(err.contains("not_a_preset"));
    }

    #[test]
    fn history_json_hides_nothing_private_and_keeps_scores() {
        let body = json!({
            "count": 1,
            "sessions": [{
                "id": "wsa-1",
                "preset": "quick_drill",
                "mode": "training",
                "role": "amazon_sde",
                "status": "completed",
                "answered": 15,
                "total": 15,
                "consistency_score": 80,
                "role_fit_score": 70,
                "trait_scores": [],
                "created_at": "2026-12-18T15:04:05Z",
                "completed_at": "2026-12-18T15:09:00Z"
            }],
            "latest_trait_scores": [{
                "trait_id": "deliver_results",
                "label": "Deliver Results",
                "score": 62,
                "raw": 4,
                "max_swing": 8,
                "appearances": 3
            }]
        });
        let loaded = history_from_json(&body).expect("history");
        assert_eq!(loaded.rows.len(), 1);
        assert_eq!(loaded.rows[0].when, "2026-12-18 15:09");
        assert_eq!(loaded.rows[0].mode, "training");
        assert_eq!(loaded.rows[0].consistency, "consistency 80");
        assert_eq!(loaded.rows[0].fit, "fit 70");
        assert_eq!(loaded.latest_scores.len(), 1);
        assert_eq!(loaded.note, HISTORY_READY_NOTE);
        assert!(saved_session_id(&json!({"session": {"id": "wsa-9"}})).as_deref() == Some("wsa-9"));
        assert!(!can_persist(true));
        assert!(can_persist(false));
    }

    #[test]
    fn guide_and_corpus_summary_are_public_methodology() {
        let guide = guide();
        assert!(guide.provenance.contains("not official Amazon"));
        assert_eq!(guide.pair_kinds.len(), 4);
        assert_eq!(guide.traits.len(), 10);
        assert!(guide.principles_url.starts_with("https://"));
        assert!(builtin_corpus_summary().contains("original items"));
        assert_eq!(hunt_domain::assessment::LeadershipPrinciple::ALL.len(), 16);
        let empty = history_from_json(&json!({"sessions": []})).expect("empty");
        assert_eq!(empty.note, HISTORY_EMPTY_NOTE);
        assert!(empty.latest_scores.is_empty());
    }
}
