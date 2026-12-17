#![forbid(unsafe_code)]

//! Secret-free audit log of credential use.
//!
//! Each row records the site, the action, the agent and the outcome, plus a UTC timestamp. The
//! record type has no field that could hold a username, password or session token, so callers
//! cannot persist one by mistake. Neither the public snapshot nor the encrypted vault export reads
//! this table.

use hunt_domain::{AgentId, CredentialAction, CredentialAuditEvent, CredentialOutcome, SiteDomain};
use sea_orm::{ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use serde::{Deserialize, Serialize};

use crate::entities::credential_audit;
use crate::sqlite::{now_iso_utc, SqliteStore};
use crate::StoreError;

/// One stored credential audit row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialAuditEntry {
    pub id: i64,
    pub site: SiteDomain,
    pub action: CredentialAction,
    pub agent: AgentId,
    pub outcome: CredentialOutcome,
    pub created_at: String,
}

fn invalid(err: impl std::fmt::Display) -> StoreError {
    StoreError::InvalidCredentialAudit(err.to_string())
}

fn decode(row: credential_audit::Model) -> Result<CredentialAuditEntry, StoreError> {
    Ok(CredentialAuditEntry {
        id: row.id,
        site: SiteDomain::parse(&row.site).map_err(invalid)?,
        action: CredentialAction::parse(&row.action).map_err(invalid)?,
        agent: AgentId::parse(&row.agent_id).map_err(invalid)?,
        outcome: CredentialOutcome::parse(&row.outcome).map_err(invalid)?,
        created_at: row.created_at,
    })
}

impl SqliteStore {
    /// Appends one credential use to the audit log and returns the stored row.
    pub fn record_credential_use(
        &self,
        event: &CredentialAuditEvent,
    ) -> Result<CredentialAuditEntry, StoreError> {
        let row = credential_audit::ActiveModel {
            site: Set(event.site.as_str().to_owned()),
            action: Set(event.action.as_str().to_owned()),
            agent_id: Set(event.agent.as_str().to_owned()),
            outcome: Set(event.outcome.as_str().to_owned()),
            created_at: Set(now_iso_utc()),
            ..Default::default()
        };
        let inserted =
            self.run(credential_audit::Entity::insert(row).exec_with_returning(&self.db))?;
        decode(inserted)
    }

    /// Most recent audit rows first, optionally limited to one site.
    pub fn list_credential_audit(
        &self,
        site: Option<&SiteDomain>,
        limit: u64,
    ) -> Result<Vec<CredentialAuditEntry>, StoreError> {
        let mut query = credential_audit::Entity::find();
        if let Some(site) = site {
            query = query.filter(credential_audit::Column::Site.eq(site.as_str()));
        }
        let rows = self.run(
            query
                .order_by_desc(credential_audit::Column::Id)
                .limit(limit)
                .all(&self.db),
        )?;
        rows.into_iter().map(decode).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(
        site: &str,
        action: CredentialAction,
        outcome: CredentialOutcome,
    ) -> CredentialAuditEvent {
        CredentialAuditEvent {
            site: SiteDomain::parse(site).expect("site"),
            action,
            agent: AgentId::parse("test-agent").expect("agent"),
            outcome,
        }
    }

    #[test]
    fn records_and_lists_newest_first_with_site_filter() {
        let store = SqliteStore::open_in_memory().expect("store");
        store
            .record_credential_use(&event(
                "a.example.com",
                CredentialAction::Lookup,
                CredentialOutcome::NotFound,
            ))
            .expect("first");
        store
            .record_credential_use(&event(
                "b.example.com",
                CredentialAction::Create,
                CredentialOutcome::Ok,
            ))
            .expect("second");
        let latest = store
            .record_credential_use(&event(
                "a.example.com",
                CredentialAction::Reveal,
                CredentialOutcome::Ok,
            ))
            .expect("third");
        assert!(latest.created_at.ends_with('Z'));

        let all = store.list_credential_audit(None, 10).expect("list");
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].action, CredentialAction::Reveal);

        let site = SiteDomain::parse("a.example.com").expect("site");
        let only_a = store
            .list_credential_audit(Some(&site), 10)
            .expect("list a");
        assert_eq!(only_a.len(), 2);
        assert!(only_a.iter().all(|row| row.site == site));
        assert_eq!(
            store.list_credential_audit(None, 1).expect("limit").len(),
            1
        );
    }
}
