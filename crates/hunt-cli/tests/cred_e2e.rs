#![forbid(unsafe_code)]
#![cfg(unix)]

//! Runs the real `hunt cred` binary against a stub `bw` script (never a real vault): the
//! password reaches stdout only with `--reveal`, never stderr; a group-readable session file is
//! refused; and the session token never appears in `bw`'s argv.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

const SESSION: &str = "stub-cli-session-token-91aa";
const SECRET: &str = "Stub-Cli-Password-For-Tests-0123456789!";

const STUB_BW: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$STUB_ARGV_LOG"
case "$1" in
  status)
    if [ "$BW_SESSION" = "$STUB_EXPECTED_SESSION" ]; then
      printf '{"status":"unlocked"}\n'
    else
      printf '{"status":"locked"}\n'
    fi ;;
  list)
    [ "$BW_SESSION" = "$STUB_EXPECTED_SESSION" ] || { echo "Vault is locked." >&2; exit 1; }
    printf '[{"id":"item-7","type":1,"login":{"username":"cand@example.com","password":"%s","uris":[{"uri":"https://jobs.example.com"}]}}]\n' "$STUB_SECRET" ;;
  *) echo "unexpected: $*" >&2; exit 1 ;;
esac
"#;

fn hunt(dir: &Path, session_file: &Path, args: &[&str]) -> Output {
    let stub = dir.join("bw");
    if !stub.exists() {
        fs::write(&stub, STUB_BW).expect("write stub");
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o700)).expect("chmod stub");
    }
    Command::new(env!("CARGO_BIN_EXE_hunt"))
        .arg("cred")
        .args(args)
        .arg("--db")
        .arg(dir.join("hunt.db"))
        .env_remove("BW_SESSION")
        .env_remove("HUNT_AGENT_ID")
        .env("HUNT_BW_BIN", &stub)
        .env("HUNT_BW_SESSION_FILE", session_file)
        .env("STUB_ARGV_LOG", dir.join("argv.log"))
        .env("STUB_EXPECTED_SESSION", SESSION)
        .env("STUB_SECRET", SECRET)
        .output()
        .expect("run hunt cred")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn hunt_cred_reveals_only_to_stdout_and_refuses_shared_session_files() {
    let tmp = tempfile::tempdir().expect("tmp");
    let dir = tmp.path();
    let session = dir.join("bw-session");

    // No session yet: status says locked, get fails closed with the operator unlock hint.
    let status = hunt(dir, &session, &["status"]);
    assert!(status.status.success(), "{}", text(&status.stderr));
    assert!(text(&status.stdout).contains("vault=locked"));
    let locked = hunt(dir, &session, &["get", "--site", "jobs.example.com"]);
    assert!(!locked.status.success());
    assert!(text(&locked.stderr).contains("bw unlock --raw > ~/.config/bw-session"));

    // A group-readable session file is refused, not used.
    fs::write(&session, SESSION).expect("write session");
    fs::set_permissions(&session, fs::Permissions::from_mode(0o640)).expect("chmod 640");
    let refused = hunt(dir, &session, &["get", "--site", "jobs.example.com"]);
    assert!(!refused.status.success());
    let refused_err = text(&refused.stderr);
    assert!(refused_err.contains("chmod 600"), "{refused_err}");
    assert!(!refused_err.contains(SESSION));

    fs::set_permissions(&session, fs::Permissions::from_mode(0o600)).expect("chmod 600");
    let summary = hunt(dir, &session, &["get", "--site", "jobs.example.com"]);
    assert!(summary.status.success(), "{}", text(&summary.stderr));
    let summary_out = text(&summary.stdout);
    assert!(
        summary_out.contains("username=cand@example.com"),
        "{summary_out}"
    );
    assert!(summary_out.contains("password=present"));
    assert!(!summary_out.contains(SECRET));

    let reveal = hunt(
        dir,
        &session,
        &["get", "--site", "jobs.example.com", "--reveal"],
    );
    assert!(reveal.status.success(), "{}", text(&reveal.stderr));
    assert_eq!(text(&reveal.stdout), format!("{SECRET}\n"));
    assert!(
        !text(&reveal.stderr).contains(SECRET),
        "secret must never reach stderr"
    );

    let create = hunt(
        dir,
        &session,
        &[
            "create",
            "--site",
            "new.example.com",
            "--username",
            "cand@example.com",
        ],
    );
    assert!(
        !create.status.success(),
        "create without approval must fail"
    );
    assert!(text(&create.stderr).contains("--operator-approved"));

    let argv = fs::read_to_string(dir.join("argv.log")).expect("argv log");
    assert!(
        !argv.contains(SESSION),
        "session token leaked into argv: {argv}"
    );
    assert!(!argv.contains(SECRET));

    let audit = hunt(dir, &session, &["audit"]);
    let audit_out = text(&audit.stdout);
    assert!(audit_out.starts_with("CRED AUDIT: 4 row(s)"), "{audit_out}");
    assert!(audit_out.contains("reveal jobs.example.com agent=hunt-cli outcome=ok"));
    assert!(audit_out.contains("lookup jobs.example.com agent=hunt-cli outcome=failed"));
    assert!(!audit_out.contains(SECRET) && !audit_out.contains(SESSION));
}
