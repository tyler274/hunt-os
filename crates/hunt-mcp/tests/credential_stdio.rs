#![forbid(unsafe_code)]
#![cfg(unix)]

//! Drives the real `hunt-mcp` binary against a stub `bw` script (never a real vault) and checks
//! the credential tools: status, audited lookup/reveal, the approval pause on create, and that
//! the session token reaches `bw` only through its environment.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

use hunt_store::SqliteStore;
use serde_json::{json, Value};

const SESSION: &str = "stub-session-token-6f1c2b";
const SECRET: &str = "Stub-Password-For-Tests-0123456789!";

const STUB_BW: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$STUB_ARGV_LOG"
case "$1" in
  status)
    if [ -n "$BW_SESSION" ]; then
      printf '{"status":"unlocked","serverUrl":"https://vault.example.test"}\n'
    else
      printf '{"status":"locked","serverUrl":"https://vault.example.test"}\n'
    fi ;;
  list)
    [ "$BW_SESSION" = "$STUB_EXPECTED_SESSION" ] || { echo "Vault is locked." >&2; exit 1; }
    printf '[{"id":"item-1","type":1,"login":{"username":"cand@example.com","password":"%s","uris":[{"uri":"https://careers.example.com/login"}]}}]\n' "$STUB_SECRET" ;;
  *) echo "unexpected: $*" >&2; exit 1 ;;
esac
"#;

fn rpc(id: u64, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":arguments}})
}

fn payload(response: &Value) -> (Value, bool) {
    let result = &response["result"];
    let text = result["content"][0]["text"].as_str().expect("text content");
    (
        serde_json::from_str(text).expect("tool payload json"),
        result["isError"].as_bool().unwrap_or(false),
    )
}

fn run_session(dir: &Path, requests: &[Value]) -> Vec<Value> {
    let stub = dir.join("bw");
    fs::write(&stub, STUB_BW).expect("write stub");
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o700)).expect("chmod stub");

    let mut child = Command::new(env!("CARGO_BIN_EXE_hunt-mcp"))
        .args(["--stdio", "--db"])
        .arg(dir.join("hunt.db"))
        .arg("--board-db")
        .arg(dir.join("board.db"))
        .env("HUNT_BW_BIN", &stub)
        .env("BW_SESSION", SESSION)
        .env("HUNT_BW_SESSION_FILE", dir.join("absent-session"))
        .env("STUB_ARGV_LOG", dir.join("argv.log"))
        .env("STUB_EXPECTED_SESSION", SESSION)
        .env("STUB_SECRET", SECRET)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn hunt-mcp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let mut responses = Vec::new();
    for request in requests {
        writeln!(stdin, "{request}").expect("write request");
        stdin.flush().expect("flush");
        let mut line = String::new();
        stdout.read_line(&mut line).expect("read response");
        responses.push(serde_json::from_str(&line).expect("response json"));
    }
    drop(stdin);
    let output = child.wait_with_output().expect("wait hunt-mcp");
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains(SECRET) && !stderr.contains(SESSION),
        "{stderr}"
    );
    responses
}

#[test]
fn credential_tools_are_audited_gated_and_keep_secrets_out_of_argv() {
    let tmp = tempfile::tempdir().expect("tmp");
    let dir = tmp.path();
    let responses = run_session(
        dir,
        &[
            rpc(1, "credential_status", json!({})),
            rpc(
                2,
                "credential_get",
                json!({"site": "careers.example.com", "agent": "apply-bot"}),
            ),
            rpc(
                3,
                "credential_get",
                json!({"site": "https://careers.example.com/jobs", "reveal": true, "agent": "apply-bot"}),
            ),
            rpc(4, "credential_get", json!({"site": "other.example.org"})),
            rpc(
                5,
                "credential_create",
                json!({"site": "new.example.net", "username": "cand@example.com"}),
            ),
            rpc(
                6,
                "credential_get",
                json!({"site": "careers.example.com", "password": "x"}),
            ),
        ],
    );

    let (status, err) = payload(&responses[0]);
    assert!(!err);
    assert_eq!(status["vault"], "unlocked");
    assert_eq!(status["session"]["kind"], "env");

    let (lookup, err) = payload(&responses[1]);
    assert!(!err, "{lookup}");
    assert_eq!(lookup["username"], "cand@example.com");
    assert_eq!(lookup["has_password"], true);
    assert!(
        lookup.get("password").is_none(),
        "no password without reveal"
    );
    assert!(!responses[1].to_string().contains(SECRET));

    let (revealed, err) = payload(&responses[2]);
    assert!(!err, "{revealed}");
    assert_eq!(revealed["password"], SECRET);

    let (missing, err) = payload(&responses[3]);
    assert!(err);
    assert!(missing["error"]
        .as_str()
        .expect("error")
        .contains("no login item"));

    let (paused, err) = payload(&responses[4]);
    assert!(!err);
    assert_eq!(paused["status"], "paused");
    assert_eq!(paused["pause_reason"], "HUMAN_APPROVAL_REQUIRED");

    let (unknown, err) = payload(&responses[5]);
    assert!(err);
    assert!(unknown["error"]
        .as_str()
        .expect("error")
        .contains("password"));

    let argv = fs::read_to_string(dir.join("argv.log")).expect("argv log");
    assert!(
        !argv.contains(SESSION),
        "session token leaked into argv: {argv}"
    );
    assert!(!argv.contains(SECRET));
    assert!(
        !argv.contains("create"),
        "unapproved create must not reach bw: {argv}"
    );

    let store = SqliteStore::open(dir.join("hunt.db")).expect("reopen store");
    let rows = store.list_credential_audit(None, 50).expect("audit rows");
    let summary: Vec<String> = rows
        .iter()
        .map(|r| format!("{} {} {} {}", r.action, r.site, r.agent, r.outcome))
        .collect();
    assert_eq!(rows.len(), 3, "{summary:?}");
    assert!(summary.contains(&"lookup careers.example.com apply-bot ok".to_owned()));
    assert!(summary.contains(&"reveal careers.example.com apply-bot ok".to_owned()));
    assert!(summary.contains(&"lookup other.example.org hunt-mcp not_found".to_owned()));
}
