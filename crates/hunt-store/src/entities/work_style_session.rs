#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

/// One Work Style Assessment practice session and its seeded item plan.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "work_style_session")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub preset: String,
    pub preset_json: String,
    pub mode: String,
    pub role: String,
    pub seed: String,
    pub item_ids_json: String,
    #[sea_orm(default_value = "in_progress")]
    pub status: String,
    pub consistency_score: Option<i64>,
    pub role_fit_score: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(has_many = "super::work_style_response::Entity")]
    Response,
    #[sea_orm(has_many = "super::work_style_score_snapshot::Entity")]
    ScoreSnapshot,
}

impl Related<super::work_style_response::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Response.def()
    }
}

impl Related<super::work_style_score_snapshot::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::ScoreSnapshot.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
