//! CLI parity for wait, sharded briefs, protocol subcommands, and the worktree supervisor.
#![forbid(unsafe_code)]

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_agent-board")
}

fn run(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(bin())
        .args(args)
        .current_dir(dir)
        .env_remove("HUNT_BOARD_DB")
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(1),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

fn expect(dir: &Path, args: &[&str], code: i32) -> String {
    let (status, stdout, stderr) = run(dir, args);
    assert_eq!(status, code, "stderr: {stderr}\nstdout: {stdout}");
    stdout
}

fn board(dir: &Path) -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("board.db");
    let db = db.to_str().unwrap();
    expect(
        dir,
        &[
            "join",
            "--board-db",
            db,
            "--agent",
            "lead",
            "--harness",
            "shell",
            "--role",
            "peer",
        ],
        0,
    );
    // lead owns worker so a later kill by lead is authorized.
    expect(
        dir,
        &[
            "join",
            "--board-db",
            db,
            "--agent",
            "worker",
            "--harness",
            "shell",
            "--role",
            "peer",
            "--spawned-by",
            "lead",
        ],
        0,
    );
    temp
}

#[test]
fn wait_wakes_on_a_mention_and_returns_to_active() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let db_dir = board(dir);
    let db = db_dir.path().join("board.db");
    let db_arg = db.to_str().unwrap();

    // `since` is exclusive and must be a real sequence, so seed one post first.
    expect(
        dir,
        &[
            "post",
            "--board-db",
            db_arg,
            "--from",
            "lead",
            "--topic",
            "work",
            "--body",
            "seed",
        ],
        0,
    );

    let child = Command::new(bin())
        .args([
            "wait",
            "--board-db",
            db_arg,
            "--agent",
            "worker",
            "--since",
            "1",
            "--timeout-secs",
            "5",
        ])
        .current_dir(dir)
        .env_remove("HUNT_BOARD_DB")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    // The waiter parks before the mention arrives.
    thread::sleep(Duration::from_millis(200));
    let parked = expect(dir, &["roster", "--board-db", db_arg], 0);
    let parked: serde_json::Value = serde_json::from_str(&parked).unwrap();
    let worker = parked["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["agent"] == "worker")
        .unwrap();
    assert_eq!(worker["state"], "waiting");
    assert_eq!(worker["harness"], "shell");

    expect(
        dir,
        &[
            "post",
            "--board-db",
            db_arg,
            "--from",
            "lead",
            "--topic",
            "work",
            "--body",
            "hello @worker",
        ],
        0,
    );

    let finished = child.wait_with_output().unwrap();
    assert_eq!(finished.status.code(), Some(0), "{:?}", finished.stderr);
    let page: serde_json::Value = serde_json::from_slice(&finished.stdout).unwrap();
    assert_eq!(page["messages"][0]["body"], "hello @worker");

    let active = expect(dir, &["roster", "--board-db", db_arg], 0);
    let active: serde_json::Value = serde_json::from_str(&active).unwrap();
    let worker = active["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["agent"] == "worker")
        .unwrap();
    assert_eq!(worker["state"], "active");
    assert!(worker.get("parked_on").is_none());
}

#[test]
fn sharded_brief_names_each_worker() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let db_dir = board(dir);
    let db = db_dir.path().join("board.db");
    let db_arg = db.to_str().unwrap();
    for name in ["review-1", "review-2"] {
        expect(
            dir,
            &[
                "join",
                "--board-db",
                db_arg,
                "--agent",
                name,
                "--harness",
                "shell",
                "--role",
                "review",
            ],
            0,
        );
    }
    let posted = expect(
        dir,
        &[
            "brief",
            "--board-db",
            db_arg,
            "--agent",
            "lead",
            "--worker",
            "review",
            "--n",
            "2",
            "--role",
            "review",
            "--body",
            "take a shard",
        ],
        0,
    );
    let replies: Vec<serde_json::Value> = serde_json::from_str(&posted).unwrap();
    assert_eq!(replies.len(), 2);
    let page = expect(
        dir,
        &[
            "read",
            "--board-db",
            db_arg,
            "--agent",
            "review-2",
            "--mentions-only",
            "true",
        ],
        0,
    );
    let page: serde_json::Value = serde_json::from_str(&page).unwrap();
    assert_eq!(
        page["messages"][0]["body"],
        "@review-2 (review): take a shard"
    );
}

#[test]
fn parity_subcommands_exit_clean() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let db_dir = board(dir);
    let db = db_dir.path().join("board.db");
    let db_arg = db.to_str().unwrap();

    expect(dir, &["title", "--board-db", db_arg, "--title", "swarm"], 0);
    expect(
        dir,
        &[
            "model",
            "--board-db",
            db_arg,
            "--authority",
            "worker",
            "--target",
            "worker",
            "--model",
            "local",
        ],
        0,
    );
    expect(
        dir,
        &[
            "task",
            "--board-db",
            db_arg,
            "--op",
            "create",
            "--agent",
            "lead",
            "--id",
            "write",
            "--title",
            "Write the note",
        ],
        0,
    );
    expect(
        dir,
        &[
            "task",
            "--board-db",
            db_arg,
            "--op",
            "claim",
            "--agent",
            "lead",
            "--id",
            "write",
            "--title",
            "Write the note",
            "--owner",
            "worker",
        ],
        0,
    );
    expect(
        dir,
        &[
            "task",
            "--board-db",
            db_arg,
            "--op",
            "update",
            "--agent",
            "worker",
            "--id",
            "write",
            "--status",
            "done",
        ],
        0,
    );
    let tasks = expect(dir, &["task", "--board-db", db_arg, "--op", "list"], 0);
    assert!(tasks.contains("write"));
    expect(dir, &["task", "--board-db", db_arg, "--op", "dag"], 0);
    expect(
        dir,
        &[
            "overview",
            "--board-db",
            db_arg,
            "--op",
            "set-goal",
            "--agent",
            "lead",
            "--goal",
            "ship the note",
        ],
        0,
    );
    expect(
        dir,
        &[
            "overview",
            "--board-db",
            db_arg,
            "--op",
            "upsert-group",
            "--agent",
            "lead",
            "--id",
            "notes",
            "--title",
            "Notes",
        ],
        0,
    );
    expect(
        dir,
        &[
            "overview",
            "--board-db",
            db_arg,
            "--op",
            "add-artifact",
            "--agent",
            "lead",
            "--id",
            "note-1",
            "--kind",
            "note",
            "--title",
            "Draft",
            "--target",
            "notes/draft",
        ],
        0,
    );
    let overview = expect(dir, &["overview", "--board-db", db_arg, "--op", "show"], 0);
    assert!(overview.contains("ship the note"));
    expect(dir, &["monitor", "--board-db", db_arg], 0);
    expect(
        dir,
        &[
            "post",
            "--board-db",
            db_arg,
            "--from",
            "lead",
            "--topic",
            "work",
            "--body",
            "one",
        ],
        0,
    );
    let page = expect(
        dir,
        &[
            "read",
            "--board-db",
            db_arg,
            "--agent",
            "worker",
            "--seqs",
            "1",
        ],
        0,
    );
    assert!(page.contains("one") || page.contains("messages"));

    let plan = expect(
        dir,
        &[
            "spawn",
            "--agent",
            "worker",
            "--harness",
            "claude",
            "--prompt",
            "look only",
            "--workspace",
            "inherit",
            "--inherit-path",
            dir.to_str().unwrap(),
        ],
        0,
    );
    let plan: serde_json::Value = serde_json::from_str(&plan).unwrap();
    assert_eq!(plan["program"], "claude");
    assert_eq!(plan["args"], serde_json::json!(["--print", "look only"]));
    assert_eq!(plan["workspace"], "inherit");
    assert_eq!(plan["ran"], false);

    expect(
        dir,
        &[
            "kill",
            "--board-db",
            db_arg,
            "--authority",
            "lead",
            "--target",
            "worker",
        ],
        0,
    );
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[test]
fn worktree_kill_refuses_dirty_and_unmerged_without_force() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.email", "dev@example.com"]);
    git(&repo, &["config", "user.name", "Dev"]);
    fs::write(repo.join("README"), "base\n").unwrap();
    git(&repo, &["add", "README"]);
    git(&repo, &["commit", "-m", "base"]);

    let share = root.path().join("share");
    fs::create_dir(&share).unwrap();
    let shared = expect(
        &repo,
        &[
            "spawn",
            "--agent",
            "worker",
            "--harness",
            "codex",
            "--prompt",
            "share",
            "--workspace",
            "share",
            "--share-path",
            share.to_str().unwrap(),
        ],
        0,
    );
    assert!(shared.contains("share"));

    let worktree = root.path().join("wt");
    let branched = expect(
        &repo,
        &[
            "spawn",
            "--agent",
            "worker",
            "--harness",
            "opencode",
            "--prompt",
            "branch",
            "--workspace",
            "branch",
            "--repo",
            repo.to_str().unwrap(),
            "--worktree",
            worktree.to_str().unwrap(),
            "--branch",
            "worker-1",
            "--base",
            "HEAD",
        ],
        0,
    );
    let branched: serde_json::Value = serde_json::from_str(&branched).unwrap();
    assert_eq!(branched["program"], "opencode");
    assert_eq!(branched["branch"], "worker-1");
    assert!(worktree.join(".git").exists() || worktree.join("README").exists());

    fs::write(worktree.join("dirty"), "wip\n").unwrap();
    let (code, _, stderr) = run(
        &repo,
        &[
            "worktree",
            "--op",
            "kill",
            "--repo",
            repo.to_str().unwrap(),
            "--worktree",
            worktree.to_str().unwrap(),
            "--branch",
            "worker-1",
            "--base",
            "main",
        ],
    );
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("dirty"), "{stderr}");
    assert!(worktree.exists());

    fs::remove_file(worktree.join("dirty")).unwrap();
    let (code, _, stderr) = run(
        &repo,
        &[
            "worktree",
            "--op",
            "kill",
            "--repo",
            repo.to_str().unwrap(),
            "--worktree",
            worktree.to_str().unwrap(),
            "--branch",
            "worker-1",
            "--base",
            "main",
        ],
    );
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("unmerged"), "{stderr}");

    expect(
        &repo,
        &[
            "worktree",
            "--op",
            "kill",
            "--repo",
            repo.to_str().unwrap(),
            "--worktree",
            worktree.to_str().unwrap(),
            "--branch",
            "worker-1",
            "--base",
            "main",
            "--force",
            "true",
        ],
        0,
    );
    assert!(!worktree.exists());
}
