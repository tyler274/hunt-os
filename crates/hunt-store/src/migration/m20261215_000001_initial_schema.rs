#![forbid(unsafe_code)]

use sea_orm::sea_query::{ColumnDef, Expr, ExprTrait, Index, IndexOrder, Table};
use sea_orm::{ConditionalStatement, DbBackend, EntityTrait, Schema, Set};
use sea_orm_migration::prelude::*;

use crate::entities::{
    assessment, b2b_lead, browser_script, candidate_answer, company_policy, email_event,
    interview_pack, opportunity, practice_attempt, practice_problem, recruiter_lock,
    recruiter_message, recruiter_thread, schema_migration, self_improvement_proposal,
    swarm_message,
};
use crate::sqlite::now_iso_utc;

#[derive(Debug, DeriveMigrationName)]
pub(crate) struct Migration;

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let schema = Schema::new(DbBackend::Sqlite);

        let tables = [
            schema
                .create_table_from_entity(schema_migration::Entity)
                .if_not_exists()
                .to_owned(),
            schema
                .create_table_from_entity(opportunity::Entity)
                .if_not_exists()
                .to_owned(),
            schema
                .create_table_from_entity(company_policy::Entity)
                .if_not_exists()
                .to_owned(),
            schema
                .create_table_from_entity(recruiter_lock::Entity)
                .if_not_exists()
                .to_owned(),
            schema
                .create_table_from_entity(email_event::Entity)
                .if_not_exists()
                .to_owned(),
            schema
                .create_table_from_entity(interview_pack::Entity)
                .if_not_exists()
                .to_owned(),
            schema
                .create_table_from_entity(recruiter_thread::Entity)
                .if_not_exists()
                .to_owned(),
            schema
                .create_table_from_entity(recruiter_message::Entity)
                .if_not_exists()
                .to_owned(),
            schema
                .create_table_from_entity(practice_problem::Entity)
                .if_not_exists()
                .to_owned(),
            schema
                .create_table_from_entity(practice_attempt::Entity)
                .if_not_exists()
                .to_owned(),
            schema
                .create_table_from_entity(swarm_message::Entity)
                .if_not_exists()
                .to_owned(),
            schema
                .create_table_from_entity(self_improvement_proposal::Entity)
                .if_not_exists()
                .to_owned(),
            schema
                .create_table_from_entity(candidate_answer::Entity)
                .if_not_exists()
                .to_owned(),
            schema
                .create_table_from_entity(assessment::Entity)
                .if_not_exists()
                .to_owned(),
            schema
                .create_table_from_entity(b2b_lead::Entity)
                .if_not_exists()
                .to_owned(),
            schema
                .create_table_from_entity(browser_script::Entity)
                .if_not_exists()
                .to_owned(),
        ];

        for stmt in tables {
            manager.create_table(stmt).await?;
        }

        // Upgrade legacy v1 SQLite databases created before `email_events.message_id` existed.
        if !manager.has_column("email_events", "message_id").await? {
            manager
                .alter_table(
                    Table::alter()
                        .table(email_event::Entity)
                        .add_column(ColumnDef::new(email_event::Column::MessageId).text().null())
                        .to_owned(),
                )
                .await?;
        }

        let indexes = [
            Index::create()
                .if_not_exists()
                .unique()
                .name("idx_opportunities_company_req")
                .table(opportunity::Entity)
                .col(opportunity::Column::CompanySlug)
                .col(opportunity::Column::ReqId)
                .and_where(Expr::col(opportunity::Column::ReqId).ne(""))
                .to_owned(),
            Index::create()
                .if_not_exists()
                .unique()
                .name("idx_email_events_message_id")
                .table(email_event::Entity)
                .col(email_event::Column::MessageId)
                .and_where(Expr::col(email_event::Column::MessageId).is_not_null())
                .and_where(Expr::col(email_event::Column::MessageId).ne(""))
                .to_owned(),
            Index::create()
                .if_not_exists()
                .name("idx_recruiter_messages_thread_seq")
                .table(recruiter_message::Entity)
                .col(recruiter_message::Column::ThreadId)
                .col(recruiter_message::Column::Seq)
                .to_owned(),
            Index::create()
                .if_not_exists()
                .name("idx_practice_attempts_problem_seq")
                .table(practice_attempt::Entity)
                .col(practice_attempt::Column::ProblemId)
                .col((practice_attempt::Column::Seq, IndexOrder::Desc))
                .to_owned(),
            Index::create()
                .if_not_exists()
                .name("idx_swarm_messages_seq")
                .table(swarm_message::Entity)
                .col((swarm_message::Column::Seq, IndexOrder::Asc))
                .to_owned(),
            Index::create()
                .if_not_exists()
                .name("idx_self_improvement_proposals_seq")
                .table(self_improvement_proposal::Entity)
                .col((self_improvement_proposal::Column::Seq, IndexOrder::Desc))
                .to_owned(),
            Index::create()
                .if_not_exists()
                .name("idx_candidate_answers_category_status")
                .table(candidate_answer::Entity)
                .col(candidate_answer::Column::Category)
                .col(candidate_answer::Column::Status)
                .to_owned(),
            Index::create()
                .if_not_exists()
                .name("idx_assessments_status_due")
                .table(assessment::Entity)
                .col(assessment::Column::Status)
                .col(assessment::Column::DueAt)
                .to_owned(),
            Index::create()
                .if_not_exists()
                .name("idx_b2b_leads_vertical_stage")
                .table(b2b_lead::Entity)
                .col(b2b_lead::Column::Vertical)
                .col(b2b_lead::Column::Stage)
                .to_owned(),
        ];

        for idx in indexes {
            manager.create_index(idx).await?;
        }

        // Preserve `schema_migrations = 2` for desktop & CLI healthcheck compatibility.
        let applied_at = now_iso_utc();
        let db = manager.get_connection();
        for version in [1_i64, 2_i64] {
            let row = schema_migration::ActiveModel {
                version: Set(version),
                applied_at: Set(applied_at.clone()),
            };
            schema_migration::Entity::insert(row)
                .on_conflict_do_nothing()
                .exec(db)
                .await?;
        }

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Drop tables in reverse foreign-key dependency order.
        let drop_stmts = [
            Table::drop()
                .table(browser_script::Entity)
                .if_exists()
                .to_owned(),
            Table::drop().table(b2b_lead::Entity).if_exists().to_owned(),
            Table::drop()
                .table(assessment::Entity)
                .if_exists()
                .to_owned(),
            Table::drop()
                .table(candidate_answer::Entity)
                .if_exists()
                .to_owned(),
            Table::drop()
                .table(self_improvement_proposal::Entity)
                .if_exists()
                .to_owned(),
            Table::drop()
                .table(swarm_message::Entity)
                .if_exists()
                .to_owned(),
            Table::drop()
                .table(practice_attempt::Entity)
                .if_exists()
                .to_owned(),
            Table::drop()
                .table(practice_problem::Entity)
                .if_exists()
                .to_owned(),
            Table::drop()
                .table(recruiter_message::Entity)
                .if_exists()
                .to_owned(),
            Table::drop()
                .table(recruiter_thread::Entity)
                .if_exists()
                .to_owned(),
            Table::drop()
                .table(interview_pack::Entity)
                .if_exists()
                .to_owned(),
            Table::drop()
                .table(email_event::Entity)
                .if_exists()
                .to_owned(),
            Table::drop()
                .table(recruiter_lock::Entity)
                .if_exists()
                .to_owned(),
            Table::drop()
                .table(company_policy::Entity)
                .if_exists()
                .to_owned(),
            Table::drop()
                .table(opportunity::Entity)
                .if_exists()
                .to_owned(),
            Table::drop()
                .table(schema_migration::Entity)
                .if_exists()
                .to_owned(),
        ];

        for stmt in drop_stmts {
            manager.drop_table(stmt).await?;
        }
        Ok(())
    }
}
