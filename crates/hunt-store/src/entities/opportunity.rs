#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "opportunities")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub company_slug: String,
    pub company_name: String,
    pub role: String,
    pub req_id: String,
    pub ats: String,
    pub track: String,
    pub kind_json: String,
    pub location: String,
    pub remote_eligible: i32,
    pub resume: String,
    pub url: String,
    pub wave: String,
    pub status: String,
    pub applied_date: Option<String>,
    pub submitted_via: String,
    pub notes: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
