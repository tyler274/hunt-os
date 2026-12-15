#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "recruiter_messages")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub thread_id: String,
    pub company_slug: String,
    pub opportunity_id: Option<String>,
    pub sender_label: String,
    pub channel: String,
    pub direction: String,
    pub subject: Option<String>,
    pub body: String,
    pub timestamp: String,
    pub approval_state_json: String,
    pub seq: i64,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::recruiter_thread::Entity",
        from = "Column::ThreadId",
        to = "super::recruiter_thread::Column::ThreadId",
        on_delete = "Cascade"
    )]
    RecruiterThread,
}

impl Related<super::recruiter_thread::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::RecruiterThread.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
