#![forbid(unsafe_code)]

use sea_orm::{DbBackend, Schema};
use sea_orm_migration::{prelude::*, MigrationName};

use super::entities::{agent, claim, mention, message, meta};

#[derive(Debug)]
pub(super) struct Migrator;

#[sea_orm_migration::async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(InitialBoard),
            Box::new(BoardMentions),
            Box::new(BoardAgentState),
            Box::new(SwarmParity),
        ]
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

#[derive(Debug)]
struct BoardAgentState;

impl MigrationName for BoardAgentState {
    fn name(&self) -> &str {
        "m20261218_000003_board_agent_state"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for BoardAgentState {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // A fresh board builds `board_agent` from the current entity, which
        // already has the column. Boards created before it need it added.
        if manager.has_column("board_agent", "state").await? {
            return Ok(());
        }
        manager
            .alter_table(
                Table::alter()
                    .table(agent::Entity)
                    .add_column(
                        ColumnDef::new(agent::Column::State)
                            .string()
                            .not_null()
                            .default("active"),
                    )
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(agent::Entity)
                    .drop_column(agent::Column::State)
                    .to_owned(),
            )
            .await
    }
}

#[derive(Debug)]
struct SwarmParity;

impl MigrationName for SwarmParity {
    fn name(&self) -> &str {
        "m20261218_000004_swarm_parity"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for SwarmParity {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let schema = Schema::new(DbBackend::Sqlite);
        manager
            .create_table(
                schema
                    .create_table_from_entity(meta::Entity)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        // A fresh board builds `board_agent` from the current entity. Boards
        // created before this migration need the columns added.
        for (name, column) in [
            (
                "model",
                ColumnDef::new(agent::Column::Model).string().null(),
            ),
            (
                "workspace_mode",
                ColumnDef::new(agent::Column::WorkspaceMode)
                    .string()
                    .not_null()
                    .default("inherit"),
            ),
            (
                "workspace_path",
                ColumnDef::new(agent::Column::WorkspacePath).string().null(),
            ),
            (
                "spawned_by",
                ColumnDef::new(agent::Column::SpawnedBy).string().null(),
            ),
            (
                "fork_from",
                ColumnDef::new(agent::Column::ForkFrom).string().null(),
            ),
            (
                "parked_on",
                ColumnDef::new(agent::Column::ParkedOn).big_integer().null(),
            ),
            (
                "last_post_seq",
                ColumnDef::new(agent::Column::LastPostSeq)
                    .big_integer()
                    .null(),
            ),
            (
                "last_post_time",
                ColumnDef::new(agent::Column::LastPostTime)
                    .big_integer()
                    .null(),
            ),
        ] {
            if manager.has_column("board_agent", name).await? {
                continue;
            }
            manager
                .alter_table(
                    Table::alter()
                        .table(agent::Entity)
                        .add_column(column)
                        .to_owned(),
                )
                .await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for column in [
            agent::Column::LastPostTime,
            agent::Column::LastPostSeq,
            agent::Column::ParkedOn,
            agent::Column::ForkFrom,
            agent::Column::SpawnedBy,
            agent::Column::WorkspacePath,
            agent::Column::WorkspaceMode,
            agent::Column::Model,
        ] {
            if !manager
                .has_column("board_agent", column.to_string().as_str())
                .await?
            {
                continue;
            }
            manager
                .alter_table(
                    Table::alter()
                        .table(agent::Entity)
                        .drop_column(column)
                        .to_owned(),
                )
                .await?;
        }
        manager
            .drop_table(Table::drop().table(meta::Entity).if_exists().to_owned())
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, EntityTrait, NotSet, Set};

    /// A board created before agent state existed gains the column, and its
    /// agents read back as active.
    #[test]
    fn existing_agents_become_active_when_state_is_added() {
        let rt = local_sqlite::StoreRuntime::new().unwrap();
        rt.run(async {
            let db = Database::connect("sqlite::memory:").await.unwrap();
            Migrator::up(&db, None).await.unwrap();
            // Roll back past the state column and the later swarm-parity columns.
            Migrator::down(&db, Some(3)).await.unwrap();
            let manager = SchemaManager::new(&db);
            assert!(!manager.has_column("board_agent", "state").await.unwrap());
            // An unset column is omitted from the INSERT, matching the old schema.
            agent::Entity::insert(agent::ActiveModel {
                id: Set("veteran".into()),
                harness: Set("shell".into()),
                role: Set("worker".into()),
                state: NotSet,
                last_seen: Set(1),
                cursor: Set(None),
                model: NotSet,
                workspace_mode: NotSet,
                workspace_path: NotSet,
                spawned_by: NotSet,
                fork_from: NotSet,
                parked_on: NotSet,
                last_post_seq: NotSet,
                last_post_time: NotSet,
            })
            .exec_without_returning(&db)
            .await
            .unwrap();
            Migrator::up(&db, None).await.unwrap();
            let row = agent::Entity::find_by_id("veteran")
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.state, "active");
        });
    }
}
