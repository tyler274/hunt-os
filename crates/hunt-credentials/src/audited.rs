#![forbid(unsafe_code)]

//! The single entry point callers (CLI, MCP) use: every credential use goes through here and is
//! written to the secret-free audit log.

use hunt_domain::{AgentId, CredentialAction, CredentialAuditEvent, CredentialOutcome, SiteDomain};
use hunt_store::SqliteStore;
use serde::Serialize;

use crate::{
    Credential, CredentialError, CredentialProvider, ItemRef, OperatorApproval, RevealedSecret,
    VaultStatusReport,
};

/// Secret-free description of a stored login.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CredentialSummary {
    pub site: SiteDomain,
    pub item_ref: ItemRef,
    pub username: Option<String>,
    pub has_password: bool,
}

impl From<&Credential> for CredentialSummary {
    fn from(cred: &Credential) -> Self {
        Self {
            site: cred.site.clone(),
            item_ref: cred.item_ref.clone(),
            username: cred.username.clone(),
            has_password: cred.has_password(),
        }
    }
}

fn outcome_of(err: &CredentialError) -> CredentialOutcome {
    match err {
        CredentialError::Locked { .. } => CredentialOutcome::Locked,
        CredentialError::NotFound { .. } => CredentialOutcome::NotFound,
        CredentialError::Ambiguous { .. } => CredentialOutcome::Ambiguous,
        CredentialError::AlreadyExists { .. } => CredentialOutcome::AlreadyExists,
        _ => CredentialOutcome::Failed,
    }
}

/// A [`CredentialProvider`] bound to an audit store and the calling agent.
#[derive(Debug)]
pub struct AuditedCredentials<'s, P> {
    provider: P,
    store: &'s SqliteStore,
    agent: AgentId,
}

impl<'s, P: CredentialProvider> AuditedCredentials<'s, P> {
    pub fn new(provider: P, store: &'s SqliteStore, agent: AgentId) -> Self {
        Self {
            provider,
            store,
            agent,
        }
    }

    pub fn provider(&self) -> &P {
        &self.provider
    }

    /// Vault status. Not a credential use, so it is not audited.
    pub fn status(&self) -> Result<VaultStatusReport, CredentialError> {
        self.provider.status()
    }

    pub fn sync(&self) -> Result<(), CredentialError> {
        self.provider.sync()
    }

    fn audit(
        &self,
        site: &SiteDomain,
        action: CredentialAction,
        outcome: CredentialOutcome,
        item_ref: Option<&ItemRef>,
    ) -> Result<(), CredentialError> {
        self.store
            .record_credential_use(&CredentialAuditEvent {
                site: site.clone(),
                action,
                agent: self.agent.clone(),
                outcome,
            })
            .map(|_row| ())
            .map_err(|source| CredentialError::Audit {
                item_ref: item_ref.cloned(),
                source,
            })
    }

    /// Records the outcome of `result`, then returns it. An audit failure replaces a success so a
    /// credential is never used without its audit row.
    fn audited<T>(
        &self,
        site: &SiteDomain,
        action: CredentialAction,
        result: Result<T, CredentialError>,
        item_ref: impl Fn(&T) -> Option<ItemRef>,
    ) -> Result<T, CredentialError> {
        match result {
            Ok(value) => {
                self.audit(
                    site,
                    action,
                    CredentialOutcome::Ok,
                    item_ref(&value).as_ref(),
                )?;
                Ok(value)
            }
            Err(err) => {
                // Report the original failure; an audit-write error here must not mask it.
                let _audit_result = self.audit(site, action, outcome_of(&err), None);
                Err(err)
            }
        }
    }

    /// Finds the login for `site` without exposing its password.
    pub fn lookup(&self, site: &SiteDomain) -> Result<CredentialSummary, CredentialError> {
        let result = self
            .provider
            .find_login(site)
            .map(|cred| CredentialSummary::from(&cred));
        self.audited(site, CredentialAction::Lookup, result, |s| {
            Some(s.item_ref.clone())
        })
    }

    /// Finds the login for `site` and returns its password for immediate use.
    pub fn reveal(
        &self,
        site: &SiteDomain,
    ) -> Result<(CredentialSummary, Option<RevealedSecret>), CredentialError> {
        let result = self.provider.find_login(site).map(|cred| {
            let summary = CredentialSummary::from(&cred);
            (summary, cred.into_revealed_password())
        });
        self.audited(site, CredentialAction::Reveal, result, |(s, _)| {
            Some(s.item_ref.clone())
        })
    }

    /// Creates and saves a new login with a generated password (operator approval required).
    /// Returns only the summary; the password stays in the vault until a later audited reveal.
    pub fn create(
        &self,
        site: &SiteDomain,
        username: &str,
        approval: OperatorApproval,
    ) -> Result<CredentialSummary, CredentialError> {
        let result = self
            .provider
            .create_login(site, username, approval)
            .map(|cred| CredentialSummary::from(&cred));
        self.audited(site, CredentialAction::Create, result, |s| {
            Some(s.item_ref.clone())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitwarden::tests::{login, provider_with, FakeVault};

    #[test]
    fn every_use_is_audited_without_secrets() {
        let store = SqliteStore::open_in_memory().expect("store");
        let vault = FakeVault {
            unlocked: true,
            items: vec![login(
                "i-1",
                &["https://careers.example.com"],
                "cand@example.com",
                "Sup3r-Secret-Password!",
            )],
            ..FakeVault::default()
        };
        let (provider, _dir) = provider_with(vault, true);
        let creds = AuditedCredentials::new(
            provider,
            &store,
            AgentId::parse("unit-test").expect("agent"),
        );
        let site = SiteDomain::parse("careers.example.com").expect("site");
        let summary = creds.lookup(&site).expect("lookup");
        assert!(summary.has_password);
        let (_, secret) = creds.reveal(&site).expect("reveal");
        assert_eq!(secret.expect("pw").expose(), "Sup3r-Secret-Password!");
        let missing = SiteDomain::parse("absent.example.com").expect("site");
        assert!(creds.lookup(&missing).is_err());
        let created = creds
            .create(
                &missing,
                "cand@example.com",
                OperatorApproval::granted_by_operator(),
            )
            .expect("create");
        assert!(created.has_password);

        let rows = store.list_credential_audit(None, 10).expect("audit");
        let got: Vec<(&str, &str)> = rows
            .iter()
            .rev()
            .map(|r| (r.action.as_str(), r.outcome.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("lookup", "ok"),
                ("reveal", "ok"),
                ("lookup", "not_found"),
                ("create", "ok")
            ]
        );
        let dump = serde_json::to_string(&rows).expect("json");
        assert!(!dump.contains("Sup3r-Secret-Password!"));
        assert!(!dump.contains("cand@example.com"));
        assert!(rows.iter().all(|r| r.agent.as_str() == "unit-test"));
    }
}
