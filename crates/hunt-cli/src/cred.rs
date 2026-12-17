//! `hunt cred`: operator and agent access to career-site logins in the operator-unlocked
//! Bitwarden vault. Every lookup, reveal and create is written to the secret-free
//! `credential_audit` table; passwords only ever reach stdout, and only with `--reveal`.

use std::env;
use std::fmt::Write as _;
use std::path::PathBuf;

use hunt_credentials::{
    AuditedCredentials, BitwardenProvider, CredentialProvider, CredentialSummary, OperatorApproval,
    SessionSource, VaultStatusReport,
};
use hunt_domain::{AgentId, SiteDomain};
use hunt_store::SqliteStore;

use crate::{
    default_hunt_db_path, next_flag_value, parse_usize_flag, CliError, Command, CommandOutcome,
};

/// Agent id recorded when the caller passes neither `--agent` nor `HUNT_AGENT_ID`.
pub const DEFAULT_CLI_AGENT: &str = "hunt-cli";
/// Environment variable naming the calling agent for the audit log.
pub const AGENT_ID_ENV: &str = "HUNT_AGENT_ID";

/// A parsed `hunt cred` action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredAction {
    Status,
    Get {
        site: SiteDomain,
        reveal: bool,
    },
    Create {
        site: SiteDomain,
        username: String,
    },
    Audit {
        site: Option<SiteDomain>,
        limit: u64,
    },
}

/// Options shared by every `hunt cred` action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredOptions {
    pub db_path: PathBuf,
    pub agent: AgentId,
    pub action: CredAction,
}

const CRED_USAGE: &str = "expected hunt cred <status|get|create|audit>:
  hunt cred status
  hunt cred get --site <domain> [--reveal]
  hunt cred create --site <domain> --username <email> --operator-approved
  hunt cred audit [--site <domain>] [--limit <N>]
  every action accepts [--db <db_path>] [--agent <id>]";

pub(super) fn parse(args: &[String]) -> Result<Command, CliError> {
    let Some((action, rest)) = args.split_first() else {
        return Err(CliError::InvalidArgs(CRED_USAGE.to_owned()));
    };
    let mut db_path: Option<PathBuf> = None;
    let mut agent: Option<String> = None;
    let mut site: Option<String> = None;
    let mut username: Option<String> = None;
    let mut reveal = false;
    let mut approved = false;
    let mut limit: Option<usize> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--db" => db_path = Some(PathBuf::from(next_flag_value(rest, &mut i, "--db")?)),
            "--agent" => agent = Some(next_flag_value(rest, &mut i, "--agent")?),
            "--site" => site = Some(next_flag_value(rest, &mut i, "--site")?),
            "--username" => username = Some(next_flag_value(rest, &mut i, "--username")?),
            "--limit" => {
                let raw = next_flag_value(rest, &mut i, "--limit")?;
                limit = Some(parse_usize_flag(&raw, "--limit")?);
            }
            "--reveal" => reveal = true,
            "--operator-approved" => approved = true,
            "-h" | "--help" => return Ok(Command::Help),
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown argument for cred {action}: {other}\n{CRED_USAGE}"
                )));
            }
        }
        i += 1;
    }

    let parse_site = |raw: Option<String>, what: &str| -> Result<SiteDomain, CliError> {
        let raw = raw.ok_or_else(|| {
            CliError::InvalidArgs(format!("cred {what} requires --site <domain>"))
        })?;
        Ok(SiteDomain::parse(&raw)?)
    };
    let reject = |flag: &str, present: bool| -> Result<(), CliError> {
        if present {
            Err(CliError::InvalidArgs(format!(
                "cred {action} does not accept {flag}"
            )))
        } else {
            Ok(())
        }
    };

    let action = match action.as_str() {
        "status" => {
            reject("--site", site.is_some())?;
            reject("--username", username.is_some())?;
            reject("--reveal", reveal)?;
            reject("--operator-approved", approved)?;
            reject("--limit", limit.is_some())?;
            CredAction::Status
        }
        "get" => {
            reject("--username", username.is_some())?;
            reject("--operator-approved", approved)?;
            reject("--limit", limit.is_some())?;
            CredAction::Get {
                site: parse_site(site, "get")?,
                reveal,
            }
        }
        "create" => {
            reject("--reveal", reveal)?;
            reject("--limit", limit.is_some())?;
            let site = parse_site(site, "create")?;
            let username = username.filter(|u| !u.trim().is_empty()).ok_or_else(|| {
                CliError::InvalidArgs("cred create requires --username <email>".into())
            })?;
            if !approved {
                return Err(CliError::InvalidArgs(
                    "cred create creates a new career-site login and requires explicit operator \
                     approval: re-run with --operator-approved"
                        .into(),
                ));
            }
            CredAction::Create { site, username }
        }
        "audit" => {
            reject("--username", username.is_some())?;
            reject("--reveal", reveal)?;
            reject("--operator-approved", approved)?;
            CredAction::Audit {
                site: site.map(|raw| SiteDomain::parse(&raw)).transpose()?,
                limit: u64::try_from(limit.unwrap_or(50)).unwrap_or(u64::MAX),
            }
        }
        other => {
            return Err(CliError::InvalidArgs(format!(
                "unknown cred action {other:?}\n{CRED_USAGE}"
            )));
        }
    };

    let agent_raw = agent
        .or_else(|| env::var(AGENT_ID_ENV).ok().filter(|v| !v.trim().is_empty()))
        .unwrap_or_else(|| DEFAULT_CLI_AGENT.to_owned());
    Ok(Command::Cred(CredOptions {
        db_path: db_path.unwrap_or_else(default_hunt_db_path),
        agent: AgentId::parse(&agent_raw)?,
        action,
    }))
}

/// Runs `hunt cred` against the real `bw` CLI.
pub(super) fn execute(opts: CredOptions) -> Result<CommandOutcome, CliError> {
    execute_with_provider(opts, BitwardenProvider::from_env())
}

fn render_status(report: &VaultStatusReport) -> String {
    let session = match &report.session {
        SessionSource::Env => "BW_SESSION env".to_owned(),
        SessionSource::File { path } => format!("file {}", path.display()),
        SessionSource::Missing { path } => {
            format!("none (no BW_SESSION, {} absent)", path.display())
        }
    };
    let mut out = format!("CRED STATUS: vault={} session={session}", report.vault);
    if let Some(url) = &report.server_url {
        let _ = write!(out, " server={url}");
    }
    if !report.hint.is_empty() {
        let _ = write!(out, "\n  {}", report.hint);
    }
    out
}

fn render_summary(header: &str, summary: &CredentialSummary) -> String {
    format!(
        "{header}: site={} item={} username={} password={}",
        summary.site,
        summary.item_ref,
        summary.username.as_deref().unwrap_or("(none)"),
        if summary.has_password {
            "present"
        } else {
            "absent"
        },
    )
}

/// Runs `hunt cred` with an injected provider (tests use a fake `bw`).
pub fn execute_with_provider<P: CredentialProvider>(
    opts: CredOptions,
    provider: P,
) -> Result<CommandOutcome, CliError> {
    let CredOptions {
        db_path,
        agent,
        action,
    } = opts;
    match action {
        // Status is not a credential use: it neither opens the store nor writes an audit row.
        CredAction::Status => Ok(CommandOutcome::Ok(render_status(&provider.status()?))),
        CredAction::Get {
            site,
            reveal: false,
        } => {
            let store = SqliteStore::open(&db_path)?;
            let creds = AuditedCredentials::new(provider, &store, agent);
            Ok(CommandOutcome::Ok(render_summary(
                "CRED",
                &creds.lookup(&site)?,
            )))
        }
        CredAction::Get { site, reveal: true } => {
            let store = SqliteStore::open(&db_path)?;
            let creds = AuditedCredentials::new(provider, &store, agent);
            let (summary, secret) = creds.reveal(&site)?;
            match secret {
                // The bare secret is the only stdout line, so `$(hunt cred get --reveal)` works.
                Some(secret) => Ok(CommandOutcome::Ok(secret.expose().to_owned())),
                None => Err(CliError::InvalidArgs(format!(
                    "login item {} for {} has no password to reveal",
                    summary.item_ref, summary.site
                ))),
            }
        }
        CredAction::Create { site, username } => {
            let store = SqliteStore::open(&db_path)?;
            let creds = AuditedCredentials::new(provider, &store, agent);
            let summary =
                creds.create(&site, &username, OperatorApproval::granted_by_operator())?;
            Ok(CommandOutcome::Ok(render_summary("CRED CREATED", &summary)))
        }
        CredAction::Audit { site, limit } => {
            let store = SqliteStore::open(&db_path)?;
            let rows = store.list_credential_audit(site.as_ref(), limit)?;
            let mut out = format!("CRED AUDIT: {} row(s)", rows.len());
            for row in rows {
                let _ = write!(
                    out,
                    "\n  {} {} {} agent={} outcome={}",
                    row.created_at, row.action, row.site, row.agent, row.outcome
                );
            }
            Ok(CommandOutcome::Ok(out))
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use hunt_credentials::{Credential, CredentialError, ItemRef, SecretString, VaultState};
    use std::cell::RefCell;

    const SECRET: &str = "Fake-Vault-Password-0123456789!";

    /// In-memory provider standing in for `bw`; never touches a real vault.
    struct FakeProvider {
        unlocked: bool,
        logins: RefCell<Vec<(SiteDomain, String)>>,
    }

    impl FakeProvider {
        fn new(unlocked: bool, sites: &[&str]) -> Self {
            Self {
                unlocked,
                logins: RefCell::new(
                    sites
                        .iter()
                        .map(|s| {
                            (
                                SiteDomain::parse(s).expect("site"),
                                "cand@example.com".to_owned(),
                            )
                        })
                        .collect(),
                ),
            }
        }
        fn check(&self) -> Result<(), CredentialError> {
            if self.unlocked {
                Ok(())
            } else {
                Err(CredentialError::Locked {
                    state: VaultState::Locked,
                })
            }
        }
        fn cred(site: &SiteDomain, user: &str) -> Credential {
            Credential::new(
                site.clone(),
                ItemRef::parse("item-1").expect("ref"),
                Some(user.to_owned()),
                Some(SecretString::from(SECRET.to_owned())),
            )
        }
    }

    impl CredentialProvider for FakeProvider {
        fn status(&self) -> Result<VaultStatusReport, CredentialError> {
            Ok(VaultStatusReport {
                vault: if self.unlocked {
                    VaultState::Unlocked
                } else {
                    VaultState::Locked
                },
                session: SessionSource::Env,
                server_url: None,
                hint: String::new(),
            })
        }
        fn sync(&self) -> Result<(), CredentialError> {
            self.check()
        }
        fn find_login(&self, site: &SiteDomain) -> Result<Credential, CredentialError> {
            self.check()?;
            let logins = self.logins.borrow();
            let hits: Vec<_> = logins.iter().filter(|(s, _)| site.covers(s)).collect();
            match hits.as_slice() {
                [] => Err(CredentialError::NotFound { site: site.clone() }),
                [(s, user)] => Ok(Self::cred(s, user)),
                _ => Err(CredentialError::Ambiguous {
                    site: site.clone(),
                    item_refs: vec![],
                }),
            }
        }
        fn create_login(
            &self,
            site: &SiteDomain,
            username: &str,
            _approval: OperatorApproval,
        ) -> Result<Credential, CredentialError> {
            self.check()?;
            self.logins
                .borrow_mut()
                .push((site.clone(), username.to_owned()));
            Ok(Self::cred(site, username))
        }
    }

    fn args(raw: &[&str]) -> Vec<String> {
        raw.iter().map(|s| (*s).to_owned()).collect()
    }

    fn opts(db: &std::path::Path, raw: &[&str]) -> CredOptions {
        let mut full = args(raw);
        full.extend(args(&[
            "--db",
            db.to_str().expect("utf8"),
            "--agent",
            "test-agent",
        ]));
        match parse(&full).expect("parse") {
            Command::Cred(o) => o,
            other => panic!("unexpected {other:?}"),
        }
    }

    fn ok(outcome: CommandOutcome) -> String {
        match outcome {
            CommandOutcome::Ok(s) => s,
            other => panic!("expected Ok, got {other:?}"),
        }
    }

    #[test]
    fn create_requires_operator_approval_and_parses_typed_site() {
        let err = parse(&args(&[
            "create",
            "--site",
            "x.example.com",
            "--username",
            "cand@example.com",
        ]))
        .expect_err("needs approval");
        assert!(err.to_string().contains("--operator-approved"), "{err}");
        assert!(parse(&args(&["get", "--site", "not a host"])).is_err());
        assert!(parse(&args(&["get"])).is_err());
        assert!(parse(&args(&["status", "--reveal"])).is_err());
        match parse(&args(&[
            "get",
            "--site",
            "https://www.Careers.Example.com/login",
            "--reveal",
        ]))
        .expect("parse")
        {
            Command::Cred(CredOptions {
                action: CredAction::Get { site, reveal },
                ..
            }) => {
                assert_eq!(site.as_str(), "careers.example.com");
                assert!(reveal);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn get_hides_the_password_unless_revealed_and_every_use_is_audited() {
        let dir = tempfile::tempdir().expect("tmp");
        let db = dir.path().join("hunt.db");

        let status = ok(execute_with_provider(
            opts(&db, &["status"]),
            FakeProvider::new(true, &[]),
        )
        .expect("status"));
        assert!(status.contains("vault=unlocked"), "{status}");

        let fake = || FakeProvider::new(true, &["careers.example.com"]);
        let summary = ok(execute_with_provider(
            opts(&db, &["get", "--site", "careers.example.com"]),
            fake(),
        )
        .expect("get"));
        assert!(summary.contains("username=cand@example.com"), "{summary}");
        assert!(summary.contains("password=present"), "{summary}");
        assert!(!summary.contains(SECRET));

        let revealed = ok(execute_with_provider(
            opts(&db, &["get", "--site", "careers.example.com", "--reveal"]),
            fake(),
        )
        .expect("reveal"));
        assert_eq!(revealed, SECRET);

        let missing =
            execute_with_provider(opts(&db, &["get", "--site", "other.example.org"]), fake())
                .expect_err("not found");
        assert!(missing.to_string().contains("no login item"), "{missing}");

        let locked = execute_with_provider(
            opts(&db, &["get", "--site", "careers.example.com", "--reveal"]),
            FakeProvider::new(false, &["careers.example.com"]),
        )
        .expect_err("locked");
        assert!(locked.to_string().contains("bw unlock --raw"), "{locked}");
        assert!(!locked.to_string().contains(SECRET));

        let created = ok(execute_with_provider(
            opts(
                &db,
                &[
                    "create",
                    "--site",
                    "new.example.net",
                    "--username",
                    "cand@example.com",
                    "--operator-approved",
                ],
            ),
            FakeProvider::new(true, &[]),
        )
        .expect("create"));
        assert!(
            created.starts_with("CRED CREATED: site=new.example.net"),
            "{created}"
        );
        assert!(
            !created.contains(SECRET),
            "create output must not print the password"
        );

        let audit = ok(execute_with_provider(opts(&db, &["audit"]), fake()).expect("audit"));
        assert!(audit.starts_with("CRED AUDIT: 5 row(s)"), "{audit}");
        for needle in [
            "lookup careers.example.com agent=test-agent outcome=ok",
            "reveal careers.example.com agent=test-agent outcome=ok",
            "lookup other.example.org agent=test-agent outcome=not_found",
            "reveal careers.example.com agent=test-agent outcome=locked",
            "create new.example.net agent=test-agent outcome=ok",
        ] {
            assert!(audit.contains(needle), "missing {needle:?} in {audit}");
        }
        assert!(!audit.contains(SECRET));
        assert!(
            !audit.contains("cand@example.com"),
            "audit never records usernames"
        );
    }
}
