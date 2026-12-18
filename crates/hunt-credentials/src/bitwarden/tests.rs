#![forbid(unsafe_code)]

use std::cell::RefCell;

use serde_json::{json, Value};

use super::*;

const TOKEN: &str = "fake-session-token-abc123";
const GENERATED: &str = "Gen3rated!Passw0rd#Abcdefghijklmn";

#[derive(Debug, Clone)]
pub(crate) struct Recorded {
    pub args: Vec<String>,
    pub had_session: bool,
    pub stdin: Option<String>,
}

/// One injected `bw` misbehaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fault {
    /// `bw create item` fails, echoing secrets on stderr.
    CreateFails,
    /// `bw create item` reports success but the item never persists.
    CreateDropsItem,
    /// `bw generate` returns a weak password.
    WeakGenerate,
}

#[derive(Debug, Default)]
pub(crate) struct FakeVault {
    pub unlocked: bool,
    pub items: Vec<Value>,
    pub fault: Option<Fault>,
    pub calls: Vec<Recorded>,
}

/// In-process fake `bw` modelling a vault; never touches a real one.
#[derive(Debug, Default)]
pub(crate) struct FakeBw(pub RefCell<FakeVault>);

fn ok(stdout: impl Into<String>) -> Result<BwOutput, RunError> {
    Ok(BwOutput {
        code: Some(0),
        stdout: Zeroizing::new(stdout.into()),
        stderr: String::new(),
    })
}

fn fail(stderr: &str) -> Result<BwOutput, RunError> {
    Ok(BwOutput {
        code: Some(1),
        stdout: Zeroizing::new(String::new()),
        stderr: stderr.to_owned(),
    })
}

impl CommandRunner for FakeBw {
    fn program(&self) -> String {
        "fake-bw".to_owned()
    }

    fn run(&self, inv: &BwInvocation<'_>) -> Result<BwOutput, RunError> {
        let mut vault = self.0.borrow_mut();
        let session_ok = inv
            .session
            .is_some_and(|s| s.expose_for_child_env() == TOKEN);
        let stdin = inv.stdin.map(|s| s.expose_secret().to_owned());
        vault.calls.push(Recorded {
            args: inv.args.clone(),
            had_session: inv.session.is_some(),
            stdin: stdin.clone(),
        });
        let args: Vec<&str> = inv.args.iter().map(String::as_str).collect();
        if args.first() != Some(&"status") && !(vault.unlocked && session_ok) {
            return fail("You are not logged in or Vault is locked.");
        }
        match args.as_slice() {
            ["status"] => {
                let state = if vault.unlocked && session_ok {
                    "unlocked"
                } else {
                    "locked"
                };
                ok(
                    json!({ "serverUrl": "https://vault.example.com", "status": state })
                        .to_string(),
                )
            }
            ["sync"] => ok("Syncing complete."),
            ["list", "items", "--search", _] => ok(Value::Array(vault.items.clone()).to_string()),
            ["generate", ..] => ok(if vault.fault == Some(Fault::WeakGenerate) {
                "short"
            } else {
                GENERATED
            }),
            ["encode"] => ok(format!("ENC:{}", stdin.unwrap_or_default())),
            ["create", "item"] => {
                if vault.fault == Some(Fault::CreateFails) {
                    return fail(&format!(
                        "Bad request: password {GENERATED} rejected; session {TOKEN}"
                    ));
                }
                let raw = stdin.unwrap_or_default();
                let Some(decoded) = raw.strip_prefix("ENC:") else {
                    return fail("create item expects encoded JSON on stdin");
                };
                let mut item: Value = serde_json::from_str(decoded).expect("fake decode");
                let id = format!("created-{}", vault.items.len() + 1);
                item["id"] = json!(id);
                if vault.fault != Some(Fault::CreateDropsItem) {
                    vault.items.push(item.clone());
                }
                ok(item.to_string())
            }
            ["get", "item", id] => match vault.items.iter().find(|i| i["id"] == *id) {
                Some(item) => ok(item.to_string()),
                None => fail("Not found."),
            },
            other => fail(&format!("unsupported fake command {other:?}")),
        }
    }
}

pub(crate) fn login(id: &str, uris: &[&str], username: &str, password: &str) -> Value {
    json!({
        "id": id,
        "type": 1,
        "name": id,
        "login": {
            "username": username,
            "password": password,
            "uris": uris.iter().map(|u| json!({ "match": null, "uri": u })).collect::<Vec<_>>(),
        }
    })
}

pub(crate) fn provider_with(
    vault: FakeVault,
    with_session: bool,
) -> (BitwardenProvider<FakeBw>, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tmp");
    let token = with_session
        .then(|| SessionToken::new(SecretString::from(TOKEN.to_owned())))
        .flatten();
    let session = SessionConfig::new(token, dir.path().join("bw-session"));
    (
        BitwardenProvider::new(FakeBw(RefCell::new(vault)), session),
        dir,
    )
}

fn site(raw: &str) -> SiteDomain {
    SiteDomain::parse(raw).expect("site")
}

fn unlocked(items: Vec<Value>) -> FakeVault {
    FakeVault {
        unlocked: true,
        items,
        ..FakeVault::default()
    }
}

#[test]
fn status_reports_locked_without_session_and_unlocked_with_one() {
    let (provider, _dir) = provider_with(unlocked(vec![]), false);
    let report = provider.status().expect("status");
    assert_eq!(report.vault, VaultState::Locked);
    assert!(matches!(report.session, SessionSource::Missing { .. }));
    assert!(report.hint.contains("bw unlock --raw"));

    let (provider, _dir) = provider_with(unlocked(vec![]), true);
    let report = provider.status().expect("status");
    assert_eq!(report.vault, VaultState::Unlocked);
    assert_eq!(report.session, SessionSource::Env);
    assert_eq!(
        report.server_url.as_deref(),
        Some("https://vault.example.com")
    );
}

#[test]
fn locked_vault_refuses_lookup_and_never_lists_items() {
    let vault = FakeVault {
        unlocked: false,
        items: vec![login("i1", &["https://example.com"], "u", "p")],
        ..FakeVault::default()
    };
    let (provider, _dir) = provider_with(vault, true);
    let err = provider
        .find_login(&site("example.com"))
        .expect_err("locked");
    assert!(
        matches!(
            err,
            CredentialError::Locked {
                state: VaultState::Locked
            }
        ),
        "{err:?}"
    );
    let calls = &provider.runner().0.borrow().calls;
    assert!(calls.iter().all(|c| c.args[0] == "status"), "{calls:?}");
    assert!(calls.iter().all(|c| c.args.iter().all(|a| a != "unlock")));
}

#[test]
fn find_login_matches_by_uri_host_and_reports_not_found() {
    let items = vec![
        login(
            "i-nv",
            &["https://nvidia.wd5.myworkdayjobs.com/en-US/careers"],
            "cand@example.com",
            "pw-one",
        ),
        login(
            "i-other",
            &["https://notnvidia.wd5.myworkdayjobs.com"],
            "x",
            "pw-two",
        ),
        json!({ "id": "note-1", "type": 2, "name": "nvidia.wd5.myworkdayjobs.com" }),
    ];
    let (provider, _dir) = provider_with(unlocked(items), true);
    let cred = provider
        .find_login(&site("https://nvidia.wd5.myworkdayjobs.com/job/123"))
        .expect("found");
    assert_eq!(cred.item_ref.as_str(), "i-nv");
    assert_eq!(cred.username.as_deref(), Some("cand@example.com"));
    assert_eq!(cred.expose_password(), Some("pw-one"));

    let err = provider
        .find_login(&site("amazon.jobs"))
        .expect_err("absent");
    assert!(matches!(err, CredentialError::NotFound { .. }));
}

#[test]
fn ambiguous_matches_are_an_error_listing_item_refs_only() {
    let items = vec![
        login("i-a", &["https://careers.example.com"], "a", "secret-a-1"),
        login("i-b", &["careers.example.com/login"], "b", "secret-b-2"),
    ];
    let (provider, _dir) = provider_with(unlocked(items), true);
    let err = provider
        .find_login(&site("careers.example.com"))
        .expect_err("ambiguous");
    let CredentialError::Ambiguous { item_refs, .. } = &err else {
        panic!("expected ambiguity, got {err:?}");
    };
    assert_eq!(item_refs.len(), 2);
    let text = err.to_string();
    assert!(text.contains("i-a") && text.contains("i-b"));
    assert!(!text.contains("secret-a-1") && !text.contains("secret-b-2"));
}

#[test]
fn create_saves_before_returning_and_then_get_finds_it() {
    let (provider, _dir) = provider_with(unlocked(vec![]), true);
    let target = site("nvidia.wd5.myworkdayjobs.com");
    let created = provider
        .create_login(
            &target,
            "cand@example.com",
            OperatorApproval::granted_by_operator(),
        )
        .expect("create");
    assert_eq!(created.expose_password(), Some(GENERATED));
    assert!(created
        .expose_password()
        .is_some_and(|p| p.len() >= MIN_GENERATED_PASSWORD_LEN));

    {
        let vault = provider.runner().0.borrow();
        let ops: Vec<&str> = vault.calls.iter().map(|c| c.args[0].as_str()).collect();
        let create_at = ops
            .iter()
            .position(|op| *op == "create")
            .expect("create call");
        let get_at = ops
            .iter()
            .rposition(|op| *op == "get")
            .expect("read-back call");
        assert!(
            create_at < get_at,
            "item is read back after it is saved: {ops:?}"
        );
        let generate = vault
            .calls
            .iter()
            .find(|c| c.args[0] == "generate")
            .expect("generate");
        for flag in ["--uppercase", "--lowercase", "--number", "--special"] {
            assert!(generate.args.iter().any(|a| a == flag), "{flag}");
        }
        // The password travels only through stdin, never argv.
        for call in &vault.calls {
            assert!(call
                .args
                .iter()
                .all(|a| !a.contains(GENERATED) && !a.contains(TOKEN)));
            assert!(call.had_session);
        }
        let encode = vault
            .calls
            .iter()
            .find(|c| c.args[0] == "encode")
            .expect("encode");
        assert!(encode
            .stdin
            .as_deref()
            .is_some_and(|s| s.contains(GENERATED)));
    }

    let found = provider.find_login(&target).expect("get after create");
    assert_eq!(found.item_ref, created.item_ref);
    assert_eq!(found.expose_password(), Some(GENERATED));

    let again = provider
        .create_login(
            &target,
            "cand@example.com",
            OperatorApproval::granted_by_operator(),
        )
        .expect_err("duplicate");
    assert!(matches!(again, CredentialError::AlreadyExists { .. }));
}

#[test]
fn failed_or_unverified_save_never_returns_the_password() {
    let vault = FakeVault {
        fault: Some(Fault::CreateFails),
        ..unlocked(vec![])
    };
    let (provider, _dir) = provider_with(vault, true);
    let err = provider
        .create_login(
            &site("example.com"),
            "u@example.com",
            OperatorApproval::granted_by_operator(),
        )
        .expect_err("save fails");
    let text = format!("{err} {err:?}");
    assert!(
        matches!(
            err,
            CredentialError::CliFailed {
                operation: "create item",
                ..
            }
        ),
        "{text}"
    );
    assert!(!text.contains(GENERATED), "{text}");
    assert!(!text.contains(TOKEN), "{text}");

    let vault = FakeVault {
        fault: Some(Fault::CreateDropsItem),
        ..unlocked(vec![])
    };
    let (provider, _dir) = provider_with(vault, true);
    let err = provider
        .create_login(
            &site("example.com"),
            "u@example.com",
            OperatorApproval::granted_by_operator(),
        )
        .expect_err("read-back fails");
    assert!(
        matches!(
            err,
            CredentialError::CliFailed {
                operation: "get item",
                ..
            }
        ),
        "{err:?}"
    );

    let vault = FakeVault {
        fault: Some(Fault::WeakGenerate),
        ..unlocked(vec![])
    };
    let (provider, _dir) = provider_with(vault, true);
    let err = provider
        .create_login(
            &site("example.com"),
            "u@example.com",
            OperatorApproval::granted_by_operator(),
        )
        .expect_err("weak password");
    assert!(matches!(err, CredentialError::WeakGeneratedPassword(_)));
    assert!(provider
        .runner()
        .0
        .borrow()
        .calls
        .iter()
        .all(|c| c.args[0] != "create"));
}

#[test]
fn strength_check_requires_every_class() {
    assert!(check_strength(GENERATED).is_ok());
    assert!(check_strength("abcdefghijklmnopqrstuvwxyz").is_err());
    assert!(check_strength("ABCDEFGHIJKLMNOPQRSTUVWX1!").is_err());
    assert!(check_strength("Abcdefghijklmnopqrstuvwx!!").is_err());
    assert!(check_strength("Abcdefghijklmnopqrstuvwx11").is_err());
    assert!(check_strength("Ab1!").is_err());
}

#[test]
fn scrub_redacts_secrets_and_bounds_length() {
    let out = scrub(
        &format!("error {TOKEN} and {GENERATED}\n"),
        &[TOKEN, GENERATED],
    );
    assert!(!out.contains(TOKEN) && !out.contains(GENERATED));
    assert!(scrub(&"x".repeat(1000), &[]).chars().count() <= MAX_ERROR_DETAIL_CHARS + 1);
}

/// Runs the real [`ProcessRunner`] against a stub `bw` shell script that records its argv and
/// whether `BW_SESSION` arrived through the environment.
#[cfg(unix)]
#[test]
fn process_runner_passes_session_through_env_not_argv() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tmp");
    let log = dir.path().join("argv.log");
    let script = dir.path().join("bw");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{log}'\nprintf 'env=%s\\n' \"$BW_SESSION\" >> '{log}'\nprintf 'nointeraction=%s\\n' \"$BW_NOINTERACTION\" >> '{log}'\nprintf '{{\"status\":\"unlocked\",\"serverUrl\":\"https://vault.example.com\"}}'\n",
            log = log.display()
        ),
    )
    .expect("script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).expect("chmod");

    let token = SessionToken::new(SecretString::from(TOKEN.to_owned()));
    let provider = BitwardenProvider::new(
        ProcessRunner::new(&script),
        SessionConfig::new(token, dir.path().join("unused")),
    );
    let report = provider.status().expect("status");
    assert_eq!(report.vault, VaultState::Unlocked);

    let logged = std::fs::read_to_string(&log).expect("log");
    let mut lines = logged.lines();
    assert_eq!(lines.next(), Some("status"));
    assert_eq!(lines.next(), Some(format!("env={TOKEN}").as_str()));
    assert_eq!(lines.next(), Some("nointeraction=true"));
    assert_eq!(
        logged.matches(TOKEN).count(),
        1,
        "token appears only in the env line"
    );

    let missing = BitwardenProvider::new(
        ProcessRunner::new(dir.path().join("no-such-bw")),
        SessionConfig::new(
            SessionToken::new(SecretString::from(TOKEN.to_owned())),
            dir.path().join("unused"),
        ),
    );
    assert_eq!(
        missing.status().expect("status").vault,
        VaultState::Unavailable
    );
    let err = missing.find_login(&site("example.com")).expect_err("no bw");
    assert!(matches!(err, CredentialError::CliMissing { .. }), "{err:?}");
}
