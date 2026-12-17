#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

/// Per-trait score captured when a Work Style Assessment session completes.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "work_style_score_snapshot")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub session_id: String,
    pub trait_id: String,
    pub score: i64,
    pub raw: i64,
    pub max_swing: i64,
    pub appearances: i64,
    pub recorded_at: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::work_style_session::Entity",
        from = "Column::SessionId",
        to = "super::work_style_session::Column::Id",
        on_delete = "Cascade"
    )]
    Session,
}

impl Related<super::work_style_session::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Session.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
