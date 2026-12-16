#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "discovered_posting")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub company_id: String,
    pub req_id: String,
    pub title: String,
    #[sea_orm(default_value = "")]
    pub location: String,
    #[sea_orm(default_value = 0)]
    pub remote_eligible: i32,
    #[sea_orm(default_value = "")]
    pub url: String,
    #[sea_orm(default_value = "unknown")]
    pub ats: String,
    #[sea_orm(default_value = "new")]
    pub status: String,
    pub first_seen_at: String,
    pub last_seen_at: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::watched_company::Entity",
        from = "Column::CompanyId",
        to = "super::watched_company::Column::Id",
        on_delete = "Cascade"
    )]
    WatchedCompany,
}

impl Related<super::watched_company::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::WatchedCompany.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
