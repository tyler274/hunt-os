#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "assessments")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub company: String,
    pub title: String,
    pub kind: String,
    pub due_at: String,
    #[sea_orm(default_value = 60)]
    pub duration_minutes: i64,
    pub status: String,
    #[sea_orm(default_value = "")]
    pub prep_notes: String,
    #[sea_orm(default_value = "")]
    pub url: String,
    pub updated_at: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
