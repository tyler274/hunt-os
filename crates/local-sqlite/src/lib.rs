#![forbid(unsafe_code)]
//! SQLite connection and runtime support shared by synchronous local stores.

use sea_orm::{
    sqlx::sqlite::SqliteJournalMode, ConnectOptions, DatabaseConnection, DatabaseTransaction,
    DbErr, SqliteTransactionMode, TransactionOptions, TransactionTrait,
};
use std::{future::Future, path::Path, time::Duration};
use tokio::runtime::{Builder, Handle, Runtime};

#[derive(Debug)]
pub struct StoreRuntime(Option<Runtime>);

impl StoreRuntime {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self(Some(
            Builder::new_current_thread().enable_time().build()?,
        )))
    }

    pub fn run<F>(&self, fut: F) -> F::Output
    where
        F: Future + Send,
        F::Output: Send,
    {
        let rt = self.0.as_ref().expect("runtime present while live");
        if Handle::try_current().is_ok() {
            std::thread::scope(|scope| {
                scope
                    .spawn(|| rt.block_on(fut))
                    .join()
                    .unwrap_or_else(|payload| std::panic::resume_unwind(payload))
            })
        } else {
            rt.block_on(fut)
        }
    }
}

impl Drop for StoreRuntime {
    fn drop(&mut self) {
        if Handle::try_current().is_ok() {
            // Blocking runtime shutdown panics inside another Tokio runtime.
            if let Some(rt) = self.0.take() {
                rt.shutdown_background();
            }
        }
    }
}

pub fn file_options(path: &Path) -> std::io::Result<ConnectOptions> {
    let db_path = path.to_path_buf();
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let mut opts = ConnectOptions::new("sqlite://local.db");
    opts.max_connections(1)
        .min_connections(1)
        .sqlx_logging(false)
        .map_sqlx_sqlite_opts(move |s| {
            s.filename(&db_path)
                .create_if_missing(true)
                .foreign_keys(true)
                .journal_mode(SqliteJournalMode::Wal)
                .busy_timeout(Duration::from_secs(5))
        });
    Ok(opts)
}

pub async fn immediate(db: &DatabaseConnection) -> Result<DatabaseTransaction, DbErr> {
    db.begin_with_options(TransactionOptions {
        sqlite_transaction_mode: Some(SqliteTransactionMode::Immediate),
        ..Default::default()
    })
    .await
}
