#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "apply_runs")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub mode: String,
    pub status: String,
    #[sea_orm(default_value = 0)]
    pub total_items: i64,
    #[sea_orm(default_value = 0)]
    pub confirmed_count: i64,
    #[sea_orm(default_value = 0)]
    pub paused_count: i64,
    #[sea_orm(default_value = 0)]
    pub failed_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(has_many = "super::apply_run_item::Entity")]
    ApplyRunItems,
}

impl Related<super::apply_run_item::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::ApplyRunItems.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
