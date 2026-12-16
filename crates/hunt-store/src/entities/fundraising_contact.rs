#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

/// Sourced professional contact route. A route is unique per firm and channel.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "fundraising_contact")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub firm_id: String,
    #[sea_orm(primary_key, auto_increment = false)]
    pub channel: String,
    #[sea_orm(primary_key, auto_increment = false)]
    pub route: String,
    pub name: String,
    #[sea_orm(default_value = "")]
    pub title: String,
    pub source_url: String,
    pub verified_on: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::fundraising_firm::Entity",
        from = "Column::FirmId",
        to = "super::fundraising_firm::Column::Id",
        on_delete = "Cascade"
    )]
    Firm,
}

impl Related<super::fundraising_firm::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Firm.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
