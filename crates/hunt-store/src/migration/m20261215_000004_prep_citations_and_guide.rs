#![forbid(unsafe_code)]

use sea_orm::sea_query::{Index, Table};
use sea_orm::{DbBackend, Schema};
use sea_orm_migration::prelude::*;

use crate::entities::{prep_citation, prep_study_module};

#[derive(Debug, DeriveMigrationName)]
pub(crate) struct Migration;

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let schema = Schema::new(DbBackend::Sqlite);

        manager
            .create_table(
                schema
                    .create_table_from_entity(prep_citation::Entity)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                schema
                    .create_table_from_entity(prep_study_module::Entity)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name("idx_prep_study_module_track")
                    .table(prep_study_module::Entity)
                    .col(prep_study_module::Column::Track)
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .if_not_exists()
                    .name("idx_prep_citation_topic_tag")
                    .table(prep_citation::Entity)
                    .col(prep_citation::Column::TopicTag)
                    .to_owned(),
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(
                Table::drop()
                    .table(prep_study_module::Entity)
                    .if_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .drop_table(
                Table::drop()
                    .table(prep_citation::Entity)
                    .if_exists()
                    .to_owned(),
            )
            .await?;
        Ok(())
    }
}
