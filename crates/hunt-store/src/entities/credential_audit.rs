#![forbid(unsafe_code)]

use sea_orm::entity::prelude::*;

/// One secret-free record of a credential use: which site, what action, which agent, and how it
/// ended. Never holds a username, password or session token, and no export reads this table.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "credential_audit")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub site: String,
    pub action: String,
    pub agent_id: String,
    pub outcome: String,
    pub created_at: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
