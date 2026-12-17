#![forbid(unsafe_code)]

use sea_orm::sea_query::{Index, Table};
use sea_orm::{DbBackend, EntityName, Schema};
use sea_orm_migration::prelude::*;

use crate::entities::{work_style_response, work_style_score_snapshot, work_style_session};

#[derive(Debug, DeriveMigrationName)]
pub(crate) struct Migration;

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let schema = Schema::new(DbBackend::Sqlite);

        manager
            .create_table(
                schema
                    .create_table_from_entity(work_style_session::Entity)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                schema
                    .create_table_from_entity(work_style_response::Entity)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                schema
                    .create_table_from_entity(work_style_score_snapshot::Entity)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .unique()
                    .name("idx_work_style_response_session_item")
                    .table(work_style_response::Entity)
                    .col(work_style_response::Column::SessionId)
                    .col(work_style_response::Column::ItemId)
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .unique()
                    .name("idx_work_style_snapshot_session_trait")
                    .table(work_style_score_snapshot::Entity)
                    .col(work_style_score_snapshot::Column::SessionId)
                    .col(work_style_score_snapshot::Column::TraitId)
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name("idx_work_style_session_status")
                    .table(work_style_session::Entity)
                    .col(work_style_session::Column::Status)
                    .col(work_style_session::Column::CreatedAt)
                    .to_owned(),
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for table in [
            work_style_score_snapshot::Entity.table_ref(),
            work_style_response::Entity.table_ref(),
            work_style_session::Entity.table_ref(),
        ] {
            manager
                .drop_table(Table::drop().table(table).if_exists().to_owned())
                .await?;
        }
        Ok(())
    }
}
