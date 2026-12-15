#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "practice_problems")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub title: String,
    pub difficulty: String,
    pub category: String,
    pub prompt_md: String,
    pub constraints: String,
    pub hints_json: String,
    pub starter_code_python: String,
    pub starter_code_rust: String,
    pub starter_code_cpp: String,
    pub test_cases_json: String,
    pub source_tag: String,
    pub created_seq: i64,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(has_many = "super::practice_attempt::Entity")]
    PracticeAttempts,
}

impl Related<super::practice_attempt::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::PracticeAttempts.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
