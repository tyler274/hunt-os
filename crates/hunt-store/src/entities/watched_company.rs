#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "watched_company")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub name: String,
    #[sea_orm(unique)]
    pub slug: String,
    #[sea_orm(default_value = "unknown")]
    pub ats: String,
    #[sea_orm(default_value = "")]
    pub board_token: String,
    #[sea_orm(default_value = "")]
    pub careers_url: String,
    #[sea_orm(default_value = "normal")]
    pub priority: String,
    #[sea_orm(default_value = 1)]
    pub watch_enabled: i32,
    #[sea_orm(default_value = "")]
    pub keyword_filter: String,
    #[sea_orm(default_value = "")]
    pub notes: String,
    #[sea_orm(default_value = 0)]
    pub applied_count: i64,
    #[sea_orm(default_value = 0)]
    pub open_count: i64,
    #[sea_orm(default_value = 0)]
    pub new_count: i64,
    pub last_scanned_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(has_many = "super::discovered_posting::Entity")]
    DiscoveredPosting,
}

impl Related<super::discovered_posting::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::DiscoveredPosting.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
