#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "prep_study_module")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    #[sea_orm(unique)]
    pub slug: String,
    pub title: String,
    pub track: String,
    pub difficulty: String,
    pub plain_english_summary: String,
    pub body_markdown: String,
    #[sea_orm(default_value = "[]")]
    pub quiz_json: String,
    #[sea_orm(default_value = 0)]
    pub mastery_pct: i64,
    #[sea_orm(default_value = "[]")]
    pub completed_questions_json: String,
    pub linked_application_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
