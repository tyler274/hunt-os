#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "practice_attempts")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub problem_id: String,
    pub language: String,
    pub passed_tests: i64,
    pub total_tests: i64,
    pub runtime_ms: i64,
    pub notes: String,
    pub created_at: String,
    pub seq: i64,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::practice_problem::Entity",
        from = "Column::ProblemId",
        to = "super::practice_problem::Column::Id",
        on_delete = "Cascade"
    )]
    PracticeProblem,
}

impl Related<super::practice_problem::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::PracticeProblem.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
