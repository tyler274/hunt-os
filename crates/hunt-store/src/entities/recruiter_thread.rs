#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "recruiter_threads")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub thread_id: String,
    pub company_slug: String,
    pub opportunity_id: Option<String>,
    pub channel: String,
    pub counterpart_label: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(has_many = "super::recruiter_message::Entity")]
    RecruiterMessages,
}

impl Related<super::recruiter_message::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::RecruiterMessages.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
