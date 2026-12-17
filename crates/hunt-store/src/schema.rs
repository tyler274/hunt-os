#![forbid(unsafe_code)]
//! Compatibility between a ledger's applied migrations and the migrations compiled into this binary.

use std::collections::BTreeSet;

use crate::migration::{Migrator, MigratorTrait};
use crate::StoreError;

/// Schema state of a ledger whose applied migrations this binary fully recognizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaReport {
    /// Migration versions recorded in `seaql_migrations`, in ascending order.
    pub applied: Vec<String>,
    /// Migrations compiled into this binary that the ledger has not applied yet.
    pub pending: Vec<String>,
}

impl SchemaReport {
    /// True when the ledger has applied exactly the migrations this binary knows.
    pub fn is_current(&self) -> bool {
        self.pending.is_empty()
    }
}

/// Names of every migration compiled into this binary, in application order.
pub fn known_migrations() -> Vec<String> {
    Migrator::migrations()
        .iter()
        .map(|migration| migration.name().to_owned())
        .collect()
}

/// Compares applied migration versions with [`known_migrations`].
///
/// Returns [`StoreError::SchemaNewerThanBinary`] when the ledger records a migration this binary
/// does not contain, which means a newer `hunt` build migrated the database.
pub fn check_schema_compatibility<I>(applied: I) -> Result<SchemaReport, StoreError>
where
    I: IntoIterator<Item = String>,
{
    let known = known_migrations();
    let applied: BTreeSet<String> = applied.into_iter().collect();
    let unknown: Vec<String> = applied
        .iter()
        .filter(|version| !known.contains(version))
        .cloned()
        .collect();
    if !unknown.is_empty() {
        return Err(StoreError::SchemaNewerThanBinary { unknown });
    }
    let pending = known
        .into_iter()
        .filter(|version| !applied.contains(version))
        .collect();
    Ok(SchemaReport {
        applied: applied.into_iter().collect(),
        pending,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_schema_is_current() {
        let report = check_schema_compatibility(known_migrations()).expect("compatible");
        assert!(report.is_current());
        assert_eq!(report.applied, known_migrations());
    }

    #[test]
    fn older_schema_lists_pending_migrations() {
        let known = known_migrations();
        let report = check_schema_compatibility(known.iter().take(2).cloned()).expect("compatible");
        assert!(!report.is_current());
        assert_eq!(report.pending, known[2..].to_vec());
    }

    #[test]
    fn unknown_applied_migration_is_newer_than_binary() {
        let future = "m29991231_000001_future_feature".to_owned();
        let mut applied = known_migrations();
        applied.push(future.clone());
        let err = check_schema_compatibility(applied).expect_err("newer schema");
        assert!(matches!(
            &err,
            StoreError::SchemaNewerThanBinary { unknown } if unknown == &vec![future.clone()]
        ));
        let message = err.to_string();
        assert!(message.contains("database schema is newer than this hunt binary"));
        assert!(message.contains(&future));
        assert!(message.contains("rebuild and restart hunt serve"));
    }

    #[test]
    fn ledger_migrated_by_a_newer_binary_fails_open_with_typed_error() {
        use crate::SqliteStore;
        use sea_orm::{ActiveModelTrait, ConnectOptions, Database, Set};
        use sea_orm_migration::seaql_migrations;

        let dir = std::env::temp_dir().join(format!(
            "hunt-store-schema-compat-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let db_path = dir.join("hunt.db");
        drop(SqliteStore::open(&db_path).expect("create ledger"));
        let report = SqliteStore::check_schema_at(&db_path).expect("matching schema passes");
        assert!(report.is_current());
        assert_eq!(report.applied, known_migrations());

        let future = "m29991231_000001_future_feature";
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("runtime");
        rt.block_on(async {
            let path = db_path.clone();
            let mut opts = ConnectOptions::new("sqlite://future.db");
            opts.max_connections(1)
                .sqlx_logging(false)
                .map_sqlx_sqlite_opts(move |s| s.filename(&path));
            let db = Database::connect(opts).await.expect("connect");
            seaql_migrations::ActiveModel {
                version: Set(future.to_owned()),
                applied_at: Set(0),
            }
            .insert(&db)
            .await
            .expect("record future migration");
        });

        let expect_newer = |result: Result<SchemaReport, StoreError>| match result {
            Err(StoreError::SchemaNewerThanBinary { unknown }) => {
                assert_eq!(unknown, vec![future.to_owned()]);
            }
            other => panic!("expected SchemaNewerThanBinary, got {other:?}"),
        };
        expect_newer(SqliteStore::check_schema_at(&db_path));
        expect_newer(SqliteStore::open(&db_path).map(|_| SchemaReport {
            applied: Vec::new(),
            pending: Vec::new(),
        }));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
