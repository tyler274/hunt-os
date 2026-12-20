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

fn join_member(dir: &Path, db: &str, agent: &str, role: &str, state: &str) {
    expect(
        dir,
        &[
            "join",
            "--board-db",
            db,
            "--agent",
            agent,
            "--harness",
            "shell",
            "--role",
            role,
            "--state",
            state,
        ],
        0,
    );
}

fn create_owned_task(dir: &Path, db: &str, id: &str, owner: &str) {
    expect(
        dir,
        &[
            "task",
            "--board-db",
            db,
            "--op",
            "create",
            "--agent",
            "lead",
            "--id",
            id,
            "--title",
            id,
            "--owner",
            owner,
        ],
        0,
    );
}

fn stall_posts(export: &str) -> Vec<serde_json::Value> {
    let value: serde_json::Value = serde_json::from_str(export).unwrap();
    value["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| {
            message["from"] == "monitor"
                && message["body"]
                    .as_str()
                    .is_some_and(|body| body.contains("[stall]"))
        })
        .cloned()
        .collect()
}

#[test]
fn monitor_without_watch_prints_a_stall_report_and_posts_nothing() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let db_dir = board(dir);
    let db = db_dir.path().join("board.db");
    let db_arg = db.to_str().unwrap();
    let report = expect(dir, &["monitor", "--board-db", db_arg], 0);
    let value: serde_json::Value = serde_json::from_str(&report).unwrap();
    assert!(value["report"].get("silent").is_some(), "{report}");
    let export = expect(dir, &["export", "--board-db", db_arg], 0);
    assert!(stall_posts(&export).is_empty(), "{export}");
}

#[test]
fn monitor_watch_once_nudges_a_quiet_owner_and_does_not_repeat() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let db_dir = board(dir);
    let db = db_dir.path().join("board.db");
    let db_arg = db.to_str().unwrap();
    join_member(dir, db_arg, "monitor", "monitor", "active");
    join_member(dir, db_arg, "parser", "worker", "waiting");
    create_owned_task(dir, db_arg, "parse-ast", "parser");

    let started = std::time::Instant::now();
    let report = expect(
        dir,
        &["monitor", "--board-db", db_arg, "--watch", "--once"],
        0,
    );
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "watch --once slept"
    );
    let value: serde_json::Value = serde_json::from_str(report.trim()).unwrap();
    assert!(value["report"].get("silent").is_some(), "{report}");

    let export = expect(dir, &["export", "--board-db", db_arg], 0);
    let posts = stall_posts(&export);
    assert_eq!(posts.len(), 1, "{export}");
    assert_eq!(posts[0]["to"], "parser");
    let body = posts[0]["body"].as_str().unwrap();
    assert!(body.starts_with("@parser [stall]"), "{body}");
    assert!(body.contains("parse-ast"), "{body}");

    expect(
        dir,
        &["monitor", "--board-db", db_arg, "--watch", "--once"],
        0,
    );
    let export = expect(dir, &["export", "--board-db", db_arg], 0);
    assert_eq!(stall_posts(&export).len(), 1, "{export}");
}

#[test]
fn monitor_watch_skips_active_done_killed_and_itself() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let db_dir = board(dir);
    let db = db_dir.path().join("board.db");
    let db_arg = db.to_str().unwrap();
    join_member(dir, db_arg, "monitor", "monitor", "waiting");
    join_member(dir, db_arg, "busy", "worker", "active");
    join_member(dir, db_arg, "done-owner", "worker", "waiting");
    expect(
        dir,
        &[
            "join",
            "--board-db",
            db_arg,
            "--agent",
            "gone",
            "--harness",
            "shell",
            "--role",
            "worker",
            "--state",
            "waiting",
            "--spawned-by",
            "lead",
        ],
        0,
    );
    join_member(dir, db_arg, "alpha", "worker", "waiting");
    join_member(dir, db_arg, "beta", "worker", "stopped");
    create_owned_task(dir, db_arg, "busy-task", "busy");
    create_owned_task(dir, db_arg, "done-task", "done-owner");
    expect(
        dir,
        &[
            "task",
            "--board-db",
            db_arg,
            "--op",
            "update",
            "--agent",
            "lead",
            "--id",
            "done-task",
            "--status",
            "done",
        ],
        0,
    );
    create_owned_task(dir, db_arg, "gone-task", "gone");
    expect(
        dir,
        &[
            "kill",
            "--board-db",
            db_arg,
            "--authority",
            "lead",
            "--target",
            "gone",
        ],
        0,
    );
    create_owned_task(dir, db_arg, "monitor-task", "monitor");
    create_owned_task(dir, db_arg, "alpha-task", "alpha");
    create_owned_task(dir, db_arg, "beta-task", "beta");

    expect(
        dir,
        &["monitor", "--board-db", db_arg, "--watch", "--once"],
        0,
    );
    let export = expect(dir, &["export", "--board-db", db_arg], 0);
    let posts = stall_posts(&export);
    assert_eq!(posts.len(), 2, "{export}");
    let mut owners: Vec<&str> = posts
        .iter()
        .map(|post| post["to"].as_str().unwrap())
        .collect();
    owners.sort_unstable();
    assert_eq!(owners, ["alpha", "beta"]);
    for post in &posts {
        let body = post["body"].as_str().unwrap();
        let owner = post["to"].as_str().unwrap();
        assert!(body.starts_with(&format!("@{owner} [stall]")), "{body}");
        assert!(!body.contains("@all"), "{body}");
    }
}

#[test]
fn monitor_watch_fails_when_monitor_is_not_registered() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let db_dir = board(dir);
    let db = db_dir.path().join("board.db");
    let db_arg = db.to_str().unwrap();
    join_member(dir, db_arg, "parser", "worker", "waiting");
    create_owned_task(dir, db_arg, "parse-ast", "parser");
    let before = expect(dir, &["export", "--board-db", db_arg], 0);
    let (status, stdout, stderr) =
        run(dir, &["monitor", "--board-db", db_arg, "--watch", "--once"]);
    assert_ne!(status, 0, "{stdout}");
    assert!(
        stderr.contains("monitor agent is not registered"),
        "{stderr}"
    );
    let after = expect(dir, &["export", "--board-db", db_arg], 0);
    assert_eq!(before, after);
}

#[test]
fn overview_view_prints_narrator_json_and_does_not_write() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let db_dir = tempfile::tempdir().unwrap();
    let db = db_dir.path().join("board.db");
    let db_arg = db.to_str().unwrap();
    let empty = expect(dir, &["overview", "--board-db", db_arg, "--op", "view"], 0);
    let empty: serde_json::Value = serde_json::from_str(&empty).unwrap();
    assert_eq!(empty["headline"], "No goal set.");
    assert_eq!(empty["attention"], serde_json::json!([]));
    assert_eq!(empty["workstreams"], serde_json::json!([]));
    assert!(empty.get("phase").is_none());
    assert!(empty.get("view.html").is_none());
    let before = expect(dir, &["export", "--board-db", db_arg], 0);

    expect(
        dir,
        &[
            "join",
            "--board-db",
            db_arg,
            "--agent",
            "lead",
            "--harness",
            "shell",
            "--role",
            "peer",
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
            "--status",
            "active",
            "--owner",
            "lead",
            "--summary",
            "drafting",
        ],
        0,
    );
    let view = expect(dir, &["overview", "--board-db", db_arg, "--op", "view"], 0);
    let view: serde_json::Value = serde_json::from_str(&view).unwrap();
    assert_eq!(view["headline"], "ship the note; phase: Notes");
    assert_eq!(view["phase"]["label"], "Notes");
    assert_eq!(view["phase"]["index"], 1);
    assert_eq!(view["phase"]["total"], 1);
    assert_eq!(view["workstreams"][0]["owners"][0], "lead");
    assert_eq!(view["workstreams"][0]["state"], "active");
    assert_eq!(view["workstreams"][0]["refs"][0]["member"], "lead");
    let after = expect(dir, &["export", "--board-db", db_arg], 0);
    assert_ne!(before, after);
    let again = expect(dir, &["overview", "--board-db", db_arg, "--op", "view"], 0);
    let exported = expect(dir, &["export", "--board-db", db_arg], 0);
    assert_eq!(after, exported);
    assert!(again.contains("ship the note"));
}

#[test]
fn overview_html_prints_narrator_page_and_does_not_write() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let db_dir = tempfile::tempdir().unwrap();
    let db = db_dir.path().join("board.db");
    let db_arg = db.to_str().unwrap();
    let empty = expect(dir, &["overview", "--board-db", db_arg, "--op", "html"], 0);
    assert!(empty.starts_with("<!DOCTYPE html>"));
    assert!(empty.len() < 48 * 1024);
    assert!(empty.contains("narrator.onData"));
    assert!(empty.contains("No goal set."));
    let snapshot = narrator_snapshot(dir, db_arg);
    for field in ["attention", "workstreams", "milestones", "risks", "threads"] {
        assert!(snapshot[field].as_array().unwrap().is_empty());
    }
    assert!(snapshot["now"].as_object().unwrap().is_empty());
    assert!(snapshot.get("feedback_ack").is_none());
    let before = expect(dir, &["export", "--board-db", db_arg], 0);

    expect(
        dir,
        &[
            "join",
            "--board-db",
            db_arg,
            "--agent",
            "lead",
            "--harness",
            "shell",
            "--role",
            "peer",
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
            "--status",
            "active",
            "--owner",
            "lead",
            "--summary",
            "drafting",
        ],
        0,
    );
    let html = expect(dir, &["overview", "--board-db", db_arg, "--op", "html"], 0);
    assert!(html.contains("ship the note"));
    assert!(html.contains("Notes"));
    assert!(html.contains("ws-notes"));
    assert!(html.contains("max-width: 360px"));
    assert!(html.len() < 48 * 1024);
    let view = expect(dir, &["overview", "--board-db", db_arg, "--op", "view"], 0);
    let view: serde_json::Value = serde_json::from_str(&view).unwrap();
    assert_eq!(view["headline"], "ship the note; phase: Notes");
    let after = expect(dir, &["export", "--board-db", db_arg], 0);
    let again = expect(dir, &["overview", "--board-db", db_arg, "--op", "html"], 0);
    let exported = expect(dir, &["export", "--board-db", db_arg], 0);
    assert_eq!(after, exported);
    assert!(again.contains("ship the note"));
    assert_ne!(before, after);
}

fn narrator_snapshot(dir: &Path, db: &str) -> serde_json::Value {
    let export = || expect(dir, &["export", "--board-db", db], 0);
    let before = export();
    let render = |op| expect(dir, &["overview", "--board-db", db, "--op", op], 0);
    let view: serde_json::Value = serde_json::from_str(&render("view")).unwrap();
    assert_eq!(before, export());
    let html = render("html");
    assert_eq!(before, export());
    let json = html
        .split_once("id=\"narrator-data\">")
        .unwrap()
        .1
        .split_once("</script>")
        .unwrap()
        .0;
    let mut embedded: serde_json::Value = serde_json::from_str(json).unwrap();
    // Separate CLI invocations can straddle a second boundary.
    assert!(embedded["updated_at"].is_string());
    embedded["updated_at"] = view["updated_at"].clone();
    assert_eq!(view, embedded);
    view
}

#[test]
fn narrator_feedback_tracks_the_role_when_posted() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let path = dir.join("board.db");
    let db = path.to_str().unwrap();
    let join = |role| join_member(dir, db, "audit", role, "active");
    let post = |body| {
        expect(
            dir,
            &[
                "post",
                "--board-db",
                db,
                "--from",
                "audit",
                "--topic",
                "work",
                "--body",
                body,
            ],
            0,
        );
    };
    join("worker");
    post("@narrator user feedback: worker copy");
    join("coordinator");
    assert!(narrator_snapshot(dir, db).get("feedback_ack").is_none());
    post("@narrator user feedback: accepted");
    join("worker");
    post("@narrator user feedback: ignored");
    let view = narrator_snapshot(dir, db);
    assert_eq!(view["feedback_ack"]["text"], "accepted");
    assert_eq!(view["feedback_ack"]["through_seq"], 2);
}

#[test]
fn overview_set_plan_falls_back_until_cleared_and_does_not_write_on_view() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let db_dir = tempfile::tempdir().unwrap();
    let db = db_dir.path().join("board.db");
    let db_arg = db.to_str().unwrap();
    expect(
        dir,
        &[
            "join",
            "--board-db",
            db_arg,
            "--agent",
            "lead",
            "--harness",
            "shell",
            "--role",
            "peer",
        ],
        0,
    );
    let plan = r#"{"goal":{"title":"Fix split pane layouts","line":"Audit, fix, then verify."},"tasks":{"auditor":"Audit split panes"},"threads":[{"id":"t-split","title":"Split pane cards","goal":"Panes share one card.","tasks":["auditor"]}]}"#;
    expect(
        dir,
        &[
            "overview",
            "--board-db",
            db_arg,
            "--op",
            "set-plan",
            "--agent",
            "lead",
            "--plan",
            plan,
        ],
        0,
    );
    let shown = expect(dir, &["overview", "--board-db", db_arg, "--op", "show"], 0);
    let shown: serde_json::Value = serde_json::from_str(&shown).unwrap();
    assert_eq!(
        shown["overview"]["plan"]["goal"]["title"],
        "Fix split pane layouts"
    );
    assert_eq!(
        shown["overview"]["plan"]["threads"][0]["tasks"][0],
        "auditor"
    );
    let view = narrator_snapshot(dir, db_arg);
    assert_eq!(view["headline"], "Audit, fix, then verify.");
    assert!(view.get("phase").is_none());
    let planned = &view["workstreams"][0];
    assert_eq!(planned["title"], "Audit split panes");
    assert_eq!(planned["owners"][0], "auditor");
    assert_eq!(planned["state"], "queued");
    assert_eq!(planned["note"], "Planned");
    assert_eq!(view["threads"][0]["id"], "t-split");
    assert_eq!(view["threads"][0]["workstreams"][0], planned["id"]);
    assert!(view["now"].get("auditor").is_none());

    let plan_path = db_dir.path().join("plan.json");
    fs::write(&plan_path, plan).unwrap();
    expect(
        dir,
        &[
            "overview",
            "--board-db",
            db_arg,
            "--op",
            "set-plan",
            "--agent",
            "lead",
            "--plan-file",
            plan_path.to_str().unwrap(),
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
            "set-goal",
            "--agent",
            "lead",
            "--goal",
            "ship the note",
        ],
        0,
    );
    let view = expect(dir, &["overview", "--board-db", db_arg, "--op", "view"], 0);
    let view: serde_json::Value = serde_json::from_str(&view).unwrap();
    assert_eq!(view["headline"], "ship the note");
    expect(
        dir,
        &[
            "join",
            "--board-db",
            db_arg,
            "--agent",
            "auditor",
            "--harness",
            "shell",
            "--role",
            "worker",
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
            "live",
            "--owner",
            "auditor",
            "--title",
            "Test layouts",
            "--status",
            "active",
            "--summary",
            "Testing",
        ],
        0,
    );
    let mixed = narrator_snapshot(dir, db_arg);
    assert_eq!(mixed["headline"], "ship the note; phase: Test layouts");
    assert_eq!(mixed["workstreams"].as_array().unwrap().len(), 1);
    assert_eq!(mixed["workstreams"][0]["title"], "Test layouts");
    assert_eq!(mixed["workstreams"][0]["owners"][0], "auditor");
    assert_eq!(mixed["workstreams"][0]["state"], "active");
    assert_eq!(mixed["threads"][0]["workstreams"][0], "ws-live");

    let (status, _, stderr) = run(
        dir,
        &[
            "overview",
            "--board-db",
            db_arg,
            "--op",
            "set-plan",
            "--agent",
            "lead",
            "--plan",
            r#"{"goal":{"title":""}}"#,
        ],
    );
    assert_ne!(status, 0, "{stderr}");
    let shown = expect(dir, &["overview", "--board-db", db_arg, "--op", "show"], 0);
    let shown: serde_json::Value = serde_json::from_str(&shown).unwrap();
    assert_eq!(
        shown["overview"]["plan"]["goal"]["title"],
        "Fix split pane layouts"
    );

    expect(
        dir,
        &[
            "overview",
            "--board-db",
            db_arg,
            "--op",
            "set-plan",
            "--agent",
            "lead",
            "--clear",
            "true",
        ],
        0,
    );
    let shown = expect(dir, &["overview", "--board-db", db_arg, "--op", "show"], 0);
    let shown: serde_json::Value = serde_json::from_str(&shown).unwrap();
    assert!(shown["overview"].get("plan").is_none());
    assert_eq!(shown["overview"]["goal"], "ship the note");
}

fn swarm_board(dir: &Path) -> (tempfile::TempDir, String) {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("board.db");
    let db_arg = db.to_str().unwrap().to_owned();
    expect(
        dir,
        &["title", "--board-db", &db_arg, "--title", "remote watch"],
        0,
    );
    expect(
        dir,
        &[
            "join",
            "--board-db",
            &db_arg,
            "--agent",
            "lead",
            "--harness",
            "shell",
            "--role",
            "coordinator",
            "--model",
            "opus",
        ],
        0,
    );
    expect(
        dir,
        &[
            "join",
            "--board-db",
            &db_arg,
            "--agent",
            "worker",
            "--harness",
            "claude",
            "--role",
            "implementation",
            "--model",
            "sonnet",
        ],
        0,
    );
    expect(
        dir,
        &[
            "channel",
            "--board-db",
            &db_arg,
            "--agent",
            "lead",
            "--op",
            "create",
            "--channel",
            "review",
            "--topic",
            "code review",
        ],
        0,
    );
    expect(
        dir,
        &[
            "post",
            "--board-db",
            &db_arg,
            "--from",
            "lead",
            "--topic",
            "work",
            "--body",
            "first post",
        ],
        0,
    );
    expect(
        dir,
        &[
            "post",
            "--board-db",
            &db_arg,
            "--from",
            "worker",
            "--topic",
            "work",
            "--body",
            "second post",
            "--channel",
            "review",
        ],
        0,
    );
    (temp, db_arg)
}

fn wait_for_line(
    lines: &std::sync::mpsc::Receiver<String>,
    timeout: Duration,
) -> serde_json::Value {
    let line = lines
        .recv_timeout(timeout)
        .unwrap_or_else(|_| panic!("timed out waiting for a watcher line"));
    assert!(!line.trim().is_empty(), "watcher closed stdout");
    serde_json::from_str(line.trim()).unwrap()
}

#[test]
fn swarm_watch_streams_snapshot_and_deltas_then_exits_on_stdin_eof() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::sync::mpsc;

    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let (_db_dir, db_arg) = swarm_board(dir);

    let mut child = Command::new(bin())
        .args([
            "swarm",
            "--json",
            "--watch",
            "--db",
            &db_arg,
            "swarm-remote",
        ])
        .current_dir(dir)
        .env_remove("HUNT_BOARD_DB")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, lines) = mpsc::channel();
    thread::spawn(move || {
        let mut stdout = BufReader::new(stdout);
        loop {
            let mut line = String::new();
            match stdout.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let snapshot = wait_for_line(&lines, Duration::from_secs(5));
    assert_eq!(snapshot["swarm_id"], "swarm-remote");
    assert_eq!(snapshot["since"], 0);
    assert_eq!(snapshot["title"], "remote watch");
    assert_eq!(snapshot["head"], 2);
    assert_eq!(snapshot["messages"].as_array().unwrap().len(), 2);
    assert_eq!(snapshot["messages"][0]["seq"], 1);
    assert_eq!(snapshot["messages"][0]["agent"], "lead");
    assert_eq!(snapshot["messages"][0]["text"], "first post");
    assert_eq!(snapshot["messages"][0]["channel"], "main");
    assert!(snapshot["messages"][0]["time"]
        .as_str()
        .unwrap()
        .ends_with('Z'));
    assert_eq!(snapshot["messages"][1]["seq"], 2);
    assert_eq!(snapshot["messages"][1]["channel"], "review");
    assert_eq!(snapshot["channels"].as_array().unwrap().len(), 1);
    assert_eq!(snapshot["channels"][0]["name"], "review");
    assert_eq!(snapshot["channels"][0]["topic"], "code review");
    assert_eq!(snapshot["channels"][0]["created_by"], "lead");
    assert_eq!(snapshot["channels"][0]["archived"], false);
    let lead = &snapshot["members"]["lead"];
    assert_eq!(lead["role"], "coordinator");
    assert_eq!(lead["model"], "opus");
    assert_eq!(lead["killed"], false);
    assert_eq!(lead["last_read_seq"], 0);
    assert_eq!(lead["unread"], 2);
    assert_eq!(lead["owner_kind"], "HUMAN");
    assert!(lead["owner_label"].as_str().unwrap().starts_with("lead@"));
    assert!(lead["owner_label"].as_str().unwrap().chars().count() <= 32);
    assert!(!lead["node_id"].as_str().unwrap().is_empty());
    assert_eq!(lead["phase"], "RUNNING");
    assert_eq!(lead["desired_state"], "ACTIVE");
    assert!(lead["updated_at"].as_str().unwrap().ends_with('Z'));
    let worker = &snapshot["members"]["worker"];
    assert_eq!(worker["owner_kind"], "AGENT");
    assert_eq!(worker["role"], "implementation");
    assert_eq!(worker["model"], "sonnet");

    expect(
        dir,
        &[
            "post",
            "--board-db",
            &db_arg,
            "--from",
            "lead",
            "--topic",
            "work",
            "--body",
            "third post",
        ],
        0,
    );
    let delta = wait_for_line(&lines, Duration::from_secs(5));
    assert_eq!(delta["since"], 2);
    assert_eq!(delta["head"], 3);
    assert_eq!(delta["messages"].as_array().unwrap().len(), 1);
    assert_eq!(delta["messages"][0]["seq"], 3);
    assert_eq!(delta["messages"][0]["text"], "third post");

    expect(
        dir,
        &[
            "join",
            "--board-db",
            &db_arg,
            "--agent",
            "worker",
            "--harness",
            "claude",
            "--role",
            "implementation",
            "--state",
            "waiting",
            "--model",
            "sonnet",
        ],
        0,
    );
    let state = wait_for_line(&lines, Duration::from_secs(5));
    assert_eq!(state["since"], 3);
    assert_eq!(state["messages"], serde_json::json!([]));
    assert_eq!(state["members"]["worker"]["phase"], "WAITING");
    assert_eq!(state["members"]["worker"]["desired_state"], "WAITING");

    let settled = expect(dir, &["export", "--board-db", &db_arg], 0);
    drop(child.stdin.take());
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(0));
    let after = expect(dir, &["export", "--board-db", &db_arg], 0);
    let settled: serde_json::Value = serde_json::from_str(&settled).unwrap();
    let after: serde_json::Value = serde_json::from_str(&after).unwrap();
    assert_eq!(
        settled["agents"][0]["last_seen"],
        after["agents"][0]["last_seen"]
    );
    assert_eq!(
        settled["agents"][1]["last_seen"],
        after["agents"][1]["last_seen"]
    );
}

#[test]
fn swarm_roster_only_prints_one_line_per_id_and_exits() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let (_db_dir, db_arg) = swarm_board(dir);
    let before = expect(dir, &["export", "--board-db", &db_arg], 0);
    let stdout = expect(
        dir,
        &[
            "swarm",
            "--json",
            "--roster-only",
            "--db",
            &db_arg,
            "id-1",
            "id-2",
        ],
        0,
    );
    let lines: Vec<_> = stdout.lines().filter(|line| !line.is_empty()).collect();
    assert_eq!(lines.len(), 2);
    let first: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    let second: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(first["swarm_id"], "id-1");
    assert_eq!(second["swarm_id"], "id-2");
    assert_eq!(first["title"], "remote watch");
    assert_eq!(second["title"], "remote watch");
    assert_eq!(first["members"]["lead"]["role"], "coordinator");
    assert_eq!(second["members"]["worker"]["role"], "implementation");
    let after = expect(dir, &["export", "--board-db", &db_arg], 0);
    let before: serde_json::Value = serde_json::from_str(&before).unwrap();
    let after: serde_json::Value = serde_json::from_str(&after).unwrap();
    assert_eq!(
        before["agents"][0]["last_seen"],
        after["agents"][0]["last_seen"]
    );
    assert_eq!(
        before["agents"][1]["last_seen"],
        after["agents"][1]["last_seen"]
    );
}

#[test]
fn swarm_rejects_bad_argv_with_empty_stdout() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    for args in [
        &["swarm", "--watch", "swarm-1"][..],
        &["swarm", "--json", "swarm-1"],
        &["swarm", "--json", "--watch", "--roster-only", "swarm-1"],
        &["swarm", "--json", "--watch"],
        &["swarm", "--json", "--watch", "a", "b"],
        &["swarm", "--json", "--roster-only"],
    ] {
        let (code, stdout, stderr) = run(dir, args);
        assert_eq!(code, 1, "{args:?}: {stderr}");
        assert!(stdout.is_empty(), "{args:?}: {stdout}");
        assert!(!stderr.is_empty());
    }
}
