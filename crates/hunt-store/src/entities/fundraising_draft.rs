#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

/// Unsent introduction text. The table has no sent state: HuntOS never dispatches these.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "fundraising_draft")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub firm_id: String,
    #[sea_orm(primary_key, auto_increment = false)]
    pub channel: String,
    #[sea_orm(default_value = "")]
    pub subject: String,
    pub body: String,
    pub updated_at: String,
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
