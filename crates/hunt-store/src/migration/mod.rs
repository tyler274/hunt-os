#![forbid(unsafe_code)]

pub use sea_orm_migration::prelude::*;

mod m20261215_000001_initial_schema;
mod m20261215_000002_apply_orchestration;
mod m20261215_000003_company_watchlist;
mod m20261215_000004_prep_citations_and_guide;
mod m20261215_000005_fundraising_workspace;
mod m20261215_000006_work_style_assessment;
mod m20261215_000007_credential_audit;

/// Official SeaORM migrator managing HuntOS's typed SQLite schema and `seaql_migrations` table.
#[derive(Debug)]
pub struct Migrator;

#[sea_orm_migration::async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20261215_000001_initial_schema::Migration),
            Box::new(m20261215_000002_apply_orchestration::Migration),
            Box::new(m20261215_000003_company_watchlist::Migration),
            Box::new(m20261215_000004_prep_citations_and_guide::Migration),
            Box::new(m20261215_000005_fundraising_workspace::Migration),
            Box::new(m20261215_000006_work_style_assessment::Migration),
            Box::new(m20261215_000007_credential_audit::Migration),
        ]
    }
}
