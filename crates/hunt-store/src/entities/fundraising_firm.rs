#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "fundraising_firm")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub name: String,
    #[sea_orm(default_value = "")]
    pub website: String,
    #[sea_orm(default_value = "")]
    pub location: String,
    #[sea_orm(default_value = "")]
    pub stage_focus: String,
    #[sea_orm(default_value = "")]
    pub thesis: String,
    #[sea_orm(default_value = "")]
    pub fit: String,
    #[sea_orm(default_value = "")]
    pub caveat: String,
    pub stage: String,
    pub preferred_channel: Option<String>,
    #[sea_orm(default_value = "")]
    pub next_action: String,
    pub follow_up_on: Option<String>,
    pub do_not_contact_reason: Option<String>,
    pub verified_on: Option<String>,
    #[sea_orm(default_value = "")]
    pub notes: String,
    #[sea_orm(default_value = "[]")]
    pub sources_json: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(has_many = "super::fundraising_contact::Entity")]
    Contact,
    #[sea_orm(has_many = "super::fundraising_draft::Entity")]
    Draft,
}

impl Related<super::fundraising_contact::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Contact.def()
    }
}

impl Related<super::fundraising_draft::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Draft.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
