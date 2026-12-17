#![forbid(unsafe_code)]

//! Local persistence for Work Style Assessment practice sessions.
//!
//! Sessions, answers and per-trait score snapshots stay in the private local database; they are
//! never part of the public dashboard export. Reports are always rebuilt from stored answers by
//! `hunt_domain::assessment`, so scoring and auditing have exactly one definition.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use hunt_domain::assessment::{
    build_report, AssessmentReport, ChoiceStrength, Corpus, ItemId, ItemResponse, ResponseSet,
    RolePreset, SessionId, SessionMode, SessionPlan, SessionPreset, TraitScore, WorkTrait,
};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    TransactionTrait,
};
use serde::{Deserialize, Serialize};

use crate::entities::{work_style_response, work_style_score_snapshot, work_style_session};
use crate::sqlite::{now_iso_utc, SqliteStore};
use crate::StoreError;

static SESSION_SEQ: AtomicU64 = AtomicU64::new(1);

/// Lifecycle of a practice session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkStyleSessionStatus {
    InProgress,
    Completed,
}

impl WorkStyleSessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim() {
            "in_progress" => Ok(Self::InProgress),
            "completed" => Ok(Self::Completed),
            other => Err(StoreError::InvalidWorkStyleSession(format!(
                "unknown session status '{other}'; expected in_progress or completed"
            ))),
        }
    }
}

/// A stored practice session with its answers in plan order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkStyleSession {
    pub id: SessionId,
    pub plan: SessionPlan,
    pub role: RolePreset,
    pub status: WorkStyleSessionStatus,
    pub responses: Vec<ItemResponse>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
}

impl WorkStyleSession {
    pub fn total_items(&self) -> usize {
        self.plan.item_ids.len()
    }

    /// First planned item that has no answer yet.
    pub fn next_item(&self) -> Option<&ItemId> {
        self.plan
            .item_ids
            .iter()
            .find(|id| !self.responses.iter().any(|r| &r.item_id == *id))
    }
}

/// One row of session history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkStyleSessionSummary {
    pub id: SessionId,
    pub preset: String,
    pub mode: SessionMode,
    pub role: RolePreset,
    pub status: WorkStyleSessionStatus,
    pub answered: usize,
    pub total: usize,
    pub consistency_score: Option<u8>,
    pub role_fit_score: Option<u8>,
    pub trait_scores: Vec<WorkStyleTraitSnapshot>,
    pub created_at: String,
    pub completed_at: Option<String>,
}

/// A trait score captured at session completion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkStyleTraitSnapshot {
    pub trait_id: WorkTrait,
    pub score: u8,
    pub appearances: usize,
}

/// Persistence boundary for Work Style Assessment practice sessions.
pub trait WorkStyleStore {
    /// Stores a freshly generated plan as an in-progress session.
    fn create_work_style_session(
        &mut self,
        plan: &SessionPlan,
        role: RolePreset,
    ) -> Result<WorkStyleSession, StoreError>;

    fn get_work_style_session(&self, id: &SessionId) -> Result<WorkStyleSession, StoreError>;

    /// Records or replaces the answer to one planned item of an in-progress session.
    fn record_work_style_response(
        &mut self,
        id: &SessionId,
        response: ItemResponse,
    ) -> Result<WorkStyleSession, StoreError>;

    /// Marks the session complete and snapshots its trait scores.
    fn complete_work_style_session(
        &mut self,
        id: &SessionId,
    ) -> Result<(WorkStyleSession, AssessmentReport), StoreError>;

    /// Rebuilds the report from stored answers, optionally against a different role.
    fn work_style_report(
        &self,
        id: &SessionId,
        role: Option<RolePreset>,
    ) -> Result<AssessmentReport, StoreError>;

    /// Most recent sessions first.
    fn list_work_style_sessions(
        &self,
        limit: usize,
    ) -> Result<Vec<WorkStyleSessionSummary>, StoreError>;

    /// Trait scores from the most recently completed session, used by weak-trait focus.
    fn latest_work_style_trait_scores(&self) -> Result<Option<Vec<TraitScore>>, StoreError>;
}

/// Allocates a session id that is unique within this database without OS entropy.
pub fn new_work_style_session_id() -> SessionId {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let seq = SESSION_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    SessionId::parse(&format!("wsa-{secs}-{pid}-{seq}"))
        .unwrap_or_else(|err| unreachable!("generated session id is a valid token: {err}"))
}

/// Default seed for callers that do not supply one: wall clock mixed with a process counter.
pub fn default_work_style_seed() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let low = u64::try_from(nanos & u128::from(u64::MAX)).unwrap_or(0);
    low ^ SESSION_SEQ
        .fetch_add(1, Ordering::Relaxed)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

fn invalid(msg: impl Into<String>) -> StoreError {
    StoreError::InvalidWorkStyleSession(msg.into())
}

fn to_i64(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn percent_from_db(field: &str, raw: Option<i64>) -> Result<Option<u8>, StoreError> {
    raw.map(|v| {
        u8::try_from(v)
            .ok()
            .filter(|v| *v <= 100)
            .ok_or_else(|| invalid(format!("stored {field} {v} is outside 0..=100")))
    })
    .transpose()
}

fn decode_session(
    row: work_style_session::Model,
    responses: Vec<work_style_response::Model>,
) -> Result<WorkStyleSession, StoreError> {
    let preset: SessionPreset = serde_json::from_str(&row.preset_json)?;
    let item_ids: Vec<ItemId> = serde_json::from_str(&row.item_ids_json)?;
    let seed = row
        .seed
        .parse::<u64>()
        .map_err(|err| invalid(format!("stored seed '{}' is not a u64: {err}", row.seed)))?;
    let mut responses = responses;
    responses.sort_by_key(|r| r.position);
    let responses = responses
        .into_iter()
        .map(|r| {
            Ok(ItemResponse {
                item_id: ItemId::parse(&r.item_id)?,
                choice: ChoiceStrength::parse(&r.choice)?,
            })
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    Ok(WorkStyleSession {
        id: SessionId::parse(&row.id)?,
        plan: SessionPlan {
            preset,
            mode: SessionMode::parse(&row.mode)?,
            seed,
            item_ids,
        },
        role: RolePreset::parse(&row.role)?,
        status: WorkStyleSessionStatus::parse(&row.status)?,
        responses,
        created_at: row.created_at,
        updated_at: row.updated_at,
        completed_at: row.completed_at,
    })
}

impl SqliteStore {
    fn load_work_style_session(&self, id: &SessionId) -> Result<WorkStyleSession, StoreError> {
        self.run(async {
            let row = work_style_session::Entity::find_by_id(id.as_str())
                .one(&self.db)
                .await?
                .ok_or_else(|| StoreError::WorkStyleSessionNotFound(id.to_string()))?;
            let responses = work_style_response::Entity::find()
                .filter(work_style_response::Column::SessionId.eq(id.as_str()))
                .all(&self.db)
                .await?;
            decode_session(row, responses)
        })
    }

    fn snapshots_for(
        &self,
        session_ids: &[String],
    ) -> Result<Vec<work_style_score_snapshot::Model>, StoreError> {
        if session_ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows = self.run(
            work_style_score_snapshot::Entity::find()
                .filter(work_style_score_snapshot::Column::SessionId.is_in(session_ids.to_vec()))
                .all(&self.db),
        )?;
        Ok(rows)
    }
}

fn response_set(session: &WorkStyleSession) -> Result<ResponseSet<'static>, StoreError> {
    if session.responses.is_empty() {
        return Err(invalid(format!(
            "session '{}' has no answers to score",
            session.id
        )));
    }
    Ok(ResponseSet::new(Corpus::builtin(), &session.responses)?)
}

fn snapshot_from_row(
    row: &work_style_score_snapshot::Model,
) -> Result<WorkStyleTraitSnapshot, StoreError> {
    Ok(WorkStyleTraitSnapshot {
        trait_id: WorkTrait::parse(&row.trait_id)?,
        score: percent_from_db("trait score", Some(row.score))?.unwrap_or(0),
        appearances: usize::try_from(row.appearances).unwrap_or(0),
    })
}

impl WorkStyleStore for SqliteStore {
    fn create_work_style_session(
        &mut self,
        plan: &SessionPlan,
        role: RolePreset,
    ) -> Result<WorkStyleSession, StoreError> {
        if plan.item_ids.is_empty() {
            return Err(invalid("session plan has no items"));
        }
        let corpus = Corpus::builtin();
        for id in &plan.item_ids {
            corpus.get(id)?;
        }
        let id = new_work_style_session_id();
        let now = now_iso_utc();
        let active = work_style_session::ActiveModel {
            id: Set(id.to_string()),
            preset: Set(plan.preset.name().to_owned()),
            preset_json: Set(serde_json::to_string(&plan.preset)?),
            mode: Set(plan.mode.as_str().to_owned()),
            role: Set(role.as_str().to_owned()),
            seed: Set(plan.seed.to_string()),
            item_ids_json: Set(serde_json::to_string(&plan.item_ids)?),
            status: Set(WorkStyleSessionStatus::InProgress.as_str().to_owned()),
            consistency_score: Set(None),
            role_fit_score: Set(None),
            created_at: Set(now.clone()),
            updated_at: Set(now),
            completed_at: Set(None),
        };
        self.run(work_style_session::Entity::insert(active).exec(&self.db))?;
        self.load_work_style_session(&id)
    }

    fn get_work_style_session(&self, id: &SessionId) -> Result<WorkStyleSession, StoreError> {
        self.load_work_style_session(id)
    }

    fn record_work_style_response(
        &mut self,
        id: &SessionId,
        response: ItemResponse,
    ) -> Result<WorkStyleSession, StoreError> {
        let session = self.load_work_style_session(id)?;
        if session.status == WorkStyleSessionStatus::Completed {
            return Err(invalid(format!(
                "session '{id}' is already completed; start a new session to answer again"
            )));
        }
        let position = session
            .plan
            .item_ids
            .iter()
            .position(|i| i == &response.item_id)
            .ok_or_else(|| {
                invalid(format!(
                    "item '{}' is not part of session '{id}'",
                    response.item_id
                ))
            })?;
        let now = now_iso_utc();
        let row_id = format!("{id}:{}", response.item_id);
        self.run(async {
            let tx = self.db.begin().await?;
            work_style_response::Entity::delete_by_id(row_id.clone())
                .exec(&tx)
                .await?;
            work_style_response::Entity::insert(work_style_response::ActiveModel {
                id: Set(row_id),
                session_id: Set(id.to_string()),
                position: Set(to_i64(position)),
                item_id: Set(response.item_id.to_string()),
                choice: Set(response.choice.as_str().to_owned()),
                answered_at: Set(now.clone()),
            })
            .exec(&tx)
            .await?;
            work_style_session::Entity::update(work_style_session::ActiveModel {
                id: Set(id.to_string()),
                updated_at: Set(now),
                ..Default::default()
            })
            .exec(&tx)
            .await?;
            tx.commit().await?;
            Ok::<_, StoreError>(())
        })?;
        self.load_work_style_session(id)
    }

    fn complete_work_style_session(
        &mut self,
        id: &SessionId,
    ) -> Result<(WorkStyleSession, AssessmentReport), StoreError> {
        let session = self.load_work_style_session(id)?;
        if session.status == WorkStyleSessionStatus::Completed {
            let report = build_report(&response_set(&session)?, session.role);
            return Ok((session, report));
        }
        let report = build_report(&response_set(&session)?, session.role);
        let now = now_iso_utc();
        let snapshots: Vec<work_style_score_snapshot::ActiveModel> = report
            .traits
            .iter()
            .map(|t| work_style_score_snapshot::ActiveModel {
                id: Set(format!("{id}:{}", t.trait_id.as_str())),
                session_id: Set(id.to_string()),
                trait_id: Set(t.trait_id.as_str().to_owned()),
                score: Set(i64::from(t.score.value())),
                raw: Set(i64::from(t.raw)),
                max_swing: Set(i64::from(t.max_swing)),
                appearances: Set(to_i64(t.appearances)),
                recorded_at: Set(now.clone()),
            })
            .collect();
        let consistency = i64::from(report.consistency.score.value());
        let fit = i64::from(report.role_fit.fit.value());
        self.run(async {
            let tx = self.db.begin().await?;
            work_style_score_snapshot::Entity::delete_many()
                .filter(work_style_score_snapshot::Column::SessionId.eq(id.as_str()))
                .exec(&tx)
                .await?;
            work_style_score_snapshot::Entity::insert_many(snapshots)
                .exec(&tx)
                .await?;
            work_style_session::Entity::update(work_style_session::ActiveModel {
                id: Set(id.to_string()),
                status: Set(WorkStyleSessionStatus::Completed.as_str().to_owned()),
                consistency_score: Set(Some(consistency)),
                role_fit_score: Set(Some(fit)),
                updated_at: Set(now.clone()),
                completed_at: Set(Some(now)),
                ..Default::default()
            })
            .exec(&tx)
            .await?;
            tx.commit().await?;
            Ok::<_, StoreError>(())
        })?;
        Ok((self.load_work_style_session(id)?, report))
    }

    fn work_style_report(
        &self,
        id: &SessionId,
        role: Option<RolePreset>,
    ) -> Result<AssessmentReport, StoreError> {
        let session = self.load_work_style_session(id)?;
        let role = role.unwrap_or(session.role);
        Ok(build_report(&response_set(&session)?, role))
    }

    fn list_work_style_sessions(
        &self,
        limit: usize,
    ) -> Result<Vec<WorkStyleSessionSummary>, StoreError> {
        let rows = self.run(
            work_style_session::Entity::find()
                .order_by_desc(work_style_session::Column::CreatedAt)
                .order_by_desc(work_style_session::Column::Id)
                .limit(u64::try_from(limit.max(1)).unwrap_or(u64::MAX))
                .all(&self.db),
        )?;
        let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
        let responses = if ids.is_empty() {
            Vec::new()
        } else {
            self.run(
                work_style_response::Entity::find()
                    .filter(work_style_response::Column::SessionId.is_in(ids.clone()))
                    .all(&self.db),
            )?
        };
        let snapshots = self.snapshots_for(&ids)?;
        rows.into_iter()
            .map(|row| {
                let consistency_score =
                    percent_from_db("consistency score", row.consistency_score)?;
                let role_fit_score = percent_from_db("role fit score", row.role_fit_score)?;
                let mut trait_scores = snapshots
                    .iter()
                    .filter(|s| s.session_id == row.id)
                    .map(snapshot_from_row)
                    .collect::<Result<Vec<_>, _>>()?;
                trait_scores.sort_by_key(|s| s.trait_id);
                let mine: Vec<work_style_response::Model> = responses
                    .iter()
                    .filter(|r| r.session_id == row.id)
                    .cloned()
                    .collect();
                let session = decode_session(row, mine)?;
                Ok(WorkStyleSessionSummary {
                    id: session.id.clone(),
                    preset: session.plan.preset.name().to_owned(),
                    mode: session.plan.mode,
                    role: session.role,
                    status: session.status,
                    answered: session.responses.len(),
                    total: session.total_items(),
                    consistency_score,
                    role_fit_score,
                    trait_scores,
                    created_at: session.created_at,
                    completed_at: session.completed_at,
                })
            })
            .collect()
    }

    fn latest_work_style_trait_scores(&self) -> Result<Option<Vec<TraitScore>>, StoreError> {
        let latest = self.run(
            work_style_session::Entity::find()
                .filter(
                    work_style_session::Column::Status
                        .eq(WorkStyleSessionStatus::Completed.as_str()),
                )
                .order_by_desc(work_style_session::Column::CompletedAt)
                .order_by_desc(work_style_session::Column::Id)
                .one(&self.db),
        )?;
        let Some(latest) = latest else {
            return Ok(None);
        };
        let session = self.load_work_style_session(&SessionId::parse(&latest.id)?)?;
        Ok(Some(
            build_report(&response_set(&session)?, session.role).traits,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hunt_domain::assessment::generate_session;

    fn plan(preset: SessionPreset, seed: u64) -> SessionPlan {
        generate_session(Corpus::builtin(), preset, SessionMode::Training, seed).expect("plan")
    }

    fn answer_all(store: &mut SqliteStore, session: &WorkStyleSession) {
        for (i, item_id) in session.plan.item_ids.iter().enumerate() {
            let choice = ChoiceStrength::ALL[i % 4];
            store
                .record_work_style_response(
                    &session.id,
                    ItemResponse {
                        item_id: item_id.clone(),
                        choice,
                    },
                )
                .expect("record");
        }
    }

    #[test]
    fn session_round_trip_answers_completion_and_history() {
        let mut store = SqliteStore::open_in_memory().expect("store");
        let plan = plan(SessionPreset::QuickDrill, 42);
        let created = store
            .create_work_style_session(&plan, RolePreset::AmazonSde)
            .expect("create");
        assert_eq!(created.plan, plan);
        assert_eq!(created.status, WorkStyleSessionStatus::InProgress);
        assert_eq!(created.next_item(), plan.item_ids.first());

        // Re-answering an item replaces the earlier choice instead of duplicating it.
        let first = plan.item_ids[0].clone();
        store
            .record_work_style_response(
                &created.id,
                ItemResponse {
                    item_id: first.clone(),
                    choice: ChoiceStrength::MostLikeLeft,
                },
            )
            .expect("first answer");
        let again = store
            .record_work_style_response(
                &created.id,
                ItemResponse {
                    item_id: first,
                    choice: ChoiceStrength::MoreLikeRight,
                },
            )
            .expect("replace answer");
        assert_eq!(again.responses.len(), 1);
        assert_eq!(again.responses[0].choice, ChoiceStrength::MoreLikeRight);

        answer_all(&mut store, &created);
        let (done, report) = store
            .complete_work_style_session(&created.id)
            .expect("complete");
        assert_eq!(done.status, WorkStyleSessionStatus::Completed);
        assert_eq!(done.responses.len(), plan.item_ids.len());
        assert_eq!(report.answered, plan.item_ids.len());
        // Answers come back in plan order.
        let order: Vec<&ItemId> = done.responses.iter().map(|r| &r.item_id).collect();
        assert_eq!(order, plan.item_ids.iter().collect::<Vec<_>>());

        // The stored report is rebuilt from answers and matches the completion report.
        let rebuilt = store.work_style_report(&created.id, None).expect("report");
        assert_eq!(rebuilt, report);
        let as_lead = store
            .work_style_report(&created.id, Some(RolePreset::TechLead))
            .expect("tech lead report");
        assert_eq!(as_lead.role_fit.role, RolePreset::TechLead);
        assert_eq!(as_lead.traits, report.traits);

        let history = store.list_work_style_sessions(10).expect("history");
        assert_eq!(history.len(), 1);
        let row = &history[0];
        assert_eq!(row.answered, plan.item_ids.len());
        assert_eq!(row.total, plan.item_ids.len());
        assert_eq!(
            row.consistency_score,
            Some(report.consistency.score.value())
        );
        assert_eq!(row.role_fit_score, Some(report.role_fit.fit.value()));
        assert_eq!(row.trait_scores.len(), WorkTrait::ALL.len());
        for snap in &row.trait_scores {
            assert_eq!(
                Some(snap.score),
                report.trait_score(snap.trait_id).map(|s| s.value())
            );
        }

        let latest = store
            .latest_work_style_trait_scores()
            .expect("latest")
            .expect("some");
        assert_eq!(latest, report.traits);
    }

    #[test]
    fn rejects_foreign_items_completed_edits_and_unknown_sessions() {
        let mut store = SqliteStore::open_in_memory().expect("store");
        assert!(store
            .latest_work_style_trait_scores()
            .expect("none")
            .is_none());
        let plan = plan(SessionPreset::QuickDrill, 7);
        let session = store
            .create_work_style_session(&plan, RolePreset::SeniorSystemsEngineer)
            .expect("create");

        let foreign = Corpus::builtin()
            .items()
            .iter()
            .map(|i| i.id().clone())
            .find(|id| !plan.item_ids.contains(id))
            .expect("an item outside the plan");
        let err = store
            .record_work_style_response(
                &session.id,
                ItemResponse {
                    item_id: foreign,
                    choice: ChoiceStrength::MostLikeLeft,
                },
            )
            .expect_err("foreign item rejected");
        assert!(
            matches!(err, StoreError::InvalidWorkStyleSession(_)),
            "{err}"
        );

        let err = store
            .complete_work_style_session(&session.id)
            .expect_err("no answers yet");
        assert!(
            matches!(err, StoreError::InvalidWorkStyleSession(_)),
            "{err}"
        );

        answer_all(&mut store, &session);
        store
            .complete_work_style_session(&session.id)
            .expect("complete");
        let err = store
            .record_work_style_response(
                &session.id,
                ItemResponse {
                    item_id: plan.item_ids[0].clone(),
                    choice: ChoiceStrength::MostLikeLeft,
                },
            )
            .expect_err("completed session is read-only");
        assert!(
            matches!(err, StoreError::InvalidWorkStyleSession(_)),
            "{err}"
        );

        let missing = SessionId::parse("wsa-missing").expect("id");
        let err = store
            .get_work_style_session(&missing)
            .expect_err("missing session");
        assert!(
            matches!(err, StoreError::WorkStyleSessionNotFound(_)),
            "{err}"
        );
    }

    #[test]
    fn weak_trait_focus_preset_survives_storage() {
        let mut store = SqliteStore::open_in_memory().expect("store");
        let preset = SessionPreset::WeakTraitFocus {
            traits: vec![WorkTrait::Resilience, WorkTrait::Adaptability],
        };
        let plan = plan(preset.clone(), 99);
        let session = store
            .create_work_style_session(&plan, RolePreset::TechLead)
            .expect("create");
        let loaded = store.get_work_style_session(&session.id).expect("load");
        assert_eq!(loaded.plan.preset, preset);
        assert_eq!(loaded.plan.seed, 99);
    }
}
