#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

/// One answered forced-choice item inside a Work Style Assessment session.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "work_style_response")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub session_id: String,
    pub position: i64,
    pub item_id: String,
    pub choice: String,
    pub answered_at: String,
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
