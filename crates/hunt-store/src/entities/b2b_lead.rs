#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "b2b_leads")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub organization: String,
    pub vertical: String,
    #[sea_orm(default_value = "")]
    pub location: String,
    #[sea_orm(default_value = "")]
    pub contact_name: String,
    #[sea_orm(default_value = "")]
    pub contact_channel: String,
    #[sea_orm(default_value = "")]
    pub rate_or_retainer: String,
    pub stage: String,
    #[sea_orm(default_value = "")]
    pub pitch_angle: String,
    #[sea_orm(default_value = "")]
    pub last_draft: String,
    pub updated_at: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
