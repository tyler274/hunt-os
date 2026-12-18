#![forbid(unsafe_code)]

use sea_orm::{DbBackend, Schema};
use sea_orm_migration::{prelude::*, MigrationName};

use super::entities::{agent, claim, mention, message};

#[derive(Debug)]
pub(super) struct Migrator;

#[sea_orm_migration::async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![Box::new(InitialBoard), Box::new(BoardMentions)]
    }
}

#[derive(Debug)]
struct InitialBoard;

impl MigrationName for InitialBoard {
    fn name(&self) -> &str {
        "m20261216_000001_initial_board"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for InitialBoard {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let schema = Schema::new(DbBackend::Sqlite);
        for mut table in [
            schema.create_table_from_entity(agent::Entity),
            schema.create_table_from_entity(message::Entity),
            schema.create_table_from_entity(claim::Entity),
        ] {
            manager
                .create_table(table.if_not_exists().to_owned())
                .await?;
        }

        // SQLite permits multiple NULL keys, so unkeyed posts are never deduplicated.
        for mut index in [
            Index::create()
                .unique()
                .name("idx_board_message_sender_dedupe")
                .table(message::Entity)
                .col(message::Column::Sender)
                .col(message::Column::DedupeKey)
                .to_owned(),
            Index::create()
                .name("idx_board_message_topic_seq")
                .table(message::Entity)
                .col(message::Column::Topic)
                .col(message::Column::Seq)
                .to_owned(),
            Index::create()
                .name("idx_board_message_recipient_seq")
                .table(message::Entity)
                .col(message::Column::Recipient)
                .col(message::Column::Seq)
                .to_owned(),
            Index::create()
                .name("idx_board_claim_expiry")
                .table(claim::Entity)
                .col(claim::Column::ExpiresAt)
                .to_owned(),
        ] {
            manager
                .create_index(index.if_not_exists().to_owned())
                .await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for table in [
            Table::drop().table(claim::Entity).if_exists().to_owned(),
            Table::drop().table(message::Entity).if_exists().to_owned(),
            Table::drop().table(agent::Entity).if_exists().to_owned(),
        ] {
            manager.drop_table(table).await?;
        }
        Ok(())
    }
}

#[derive(Debug)]
struct BoardMentions;

impl MigrationName for BoardMentions {
    fn name(&self) -> &str {
        "m20261218_000002_board_mentions"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for BoardMentions {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let schema = Schema::new(DbBackend::Sqlite);
        manager
            .create_table(
                schema
                    .create_table_from_entity(mention::Entity)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_board_mention_edge")
                    .table(mention::Entity)
                    .col(mention::Column::Sender)
                    .col(mention::Column::Mentioned)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_board_mention_seq")
                    .table(mention::Entity)
                    .col(mention::Column::Seq)
                    .if_not_exists()
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(mention::Entity).if_exists().to_owned())
            .await
    }
}
