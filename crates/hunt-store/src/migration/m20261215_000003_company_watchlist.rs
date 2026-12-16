#![forbid(unsafe_code)]

use sea_orm::sea_query::{Index, Table};
use sea_orm::{DbBackend, Schema};
use sea_orm_migration::prelude::*;

use crate::entities::{discovered_posting, watched_company};

#[derive(Debug, DeriveMigrationName)]
pub(crate) struct Migration;

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let schema = Schema::new(DbBackend::Sqlite);

        manager
            .create_table(
                schema
                    .create_table_from_entity(watched_company::Entity)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                schema
                    .create_table_from_entity(discovered_posting::Entity)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .unique()
                    .name("idx_watched_company_slug")
                    .table(watched_company::Entity)
                    .col(watched_company::Column::Slug)
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .unique()
                    .name("idx_discovered_posting_company_req")
                    .table(discovered_posting::Entity)
                    .col(discovered_posting::Column::CompanyId)
                    .col(discovered_posting::Column::ReqId)
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name("idx_discovered_posting_status")
                    .table(discovered_posting::Entity)
                    .col(discovered_posting::Column::Status)
                    .to_owned(),
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(
                Table::drop()
                    .table(discovered_posting::Entity)
                    .if_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .drop_table(
                Table::drop()
                    .table(watched_company::Entity)
                    .if_exists()
                    .to_owned(),
            )
            .await?;
        Ok(())
    }
}
