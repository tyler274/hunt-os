#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "apply_run_items")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub run_id: String,
    pub opportunity_id: String,
    pub ats: String,
    pub apply_url: String,
    #[sea_orm(default_value = "")]
    pub resume_path: String,
    pub status: String,
    #[sea_orm(default_value = "[]")]
    pub missing_questions_json: String,
    pub provided_code: Option<String>,
    pub confirmation_url: Option<String>,
    #[sea_orm(default_value = "")]
    pub last_message: String,
    pub updated_at: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::apply_run::Entity",
        from = "Column::RunId",
        to = "super::apply_run::Column::Id",
        on_delete = "Cascade"
    )]
    ApplyRun,
}

impl Related<super::apply_run::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::ApplyRun.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
