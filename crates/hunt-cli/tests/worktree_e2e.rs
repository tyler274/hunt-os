#![forbid(unsafe_code)]

//! A claimed worktree is the only place `hunt board worktree run` can write.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn hunt(db: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hunt"))
        .arg("board")
        .args(args)
        .arg("--board-db")
        .arg(db)
        .env("HUNT_BOARD_DB", db.with_extension("unused"))
        .output()
        .expect("spawn hunt board")
}

fn git(cwd: &Path, args: &[&str]) -> Output {
    let output = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn git");
    assert!(output.status.success(), "git {args:?}: {output:?}");
    output
}

fn init_repo(root: &Path) -> std::path::PathBuf {
    fs::create_dir_all(root).expect("repo dir");
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.email", "worker@example.com"]);
    git(root, &["config", "user.name", "Worker"]);
    fs::write(root.join("README"), "base\n").expect("readme");
    git(root, &["add", "README"]);
    git(root, &["commit", "-m", "base"]);
    let worktree = root.join("worker");
    git(
        root,
        &["worktree", "add", "--detach", worktree.to_str().unwrap()],
    );
    fs::canonicalize(&worktree).expect("worktree")
}

#[test]
fn worktree_run_refuses_writes_outside_the_claim() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let primary = tmp.path().join("repo");
    let worktree = init_repo(&primary);
    let outside = tmp.path().join("outside.txt");
    let db = tmp.path().join("board.db");

    let primary_claim = hunt(
        &db,
        &[
            "worktree",
            "add",
            "--agent",
            "alpha",
            "--path",
            primary.to_str().unwrap(),
        ],
    );
    assert!(
        !primary_claim.status.success(),
        "primary checkout must be refused: {primary_claim:?}"
    );

    let nested = hunt(
        &db,
        &[
            "worktree",
            "add",
            "--agent",
            "alpha",
            "--path",
            primary.join("README").to_str().unwrap(),
        ],
    );
    assert!(
        !nested.status.success(),
        "a file is not a worktree: {nested:?}"
    );

    for agent in ["alpha", "beta"] {
        let join = hunt(
            &db,
            &[
                "join",
                "--agent",
                agent,
                "--harness",
                "shell",
                "--role",
                "worker",
            ],
        );
        assert!(join.status.success(), "{agent}: {join:?}");
    }
    let claimed = hunt(
        &db,
        &[
            "worktree",
            "add",
            "--agent",
            "alpha",
            "--path",
            worktree.to_str().unwrap(),
        ],
    );
    assert!(claimed.status.success(), "{claimed:?}");
    let stolen = hunt(
        &db,
        &[
            "worktree",
            "add",
            "--agent",
            "beta",
            "--path",
            worktree.to_str().unwrap(),
        ],
    );
    assert_eq!(stolen.status.code(), Some(2), "{stolen:?}");

    let inside = worktree.join("note.txt");
    let write = Command::new(env!("CARGO_BIN_EXE_hunt"))
        .args([
            "board",
            "worktree",
            "run",
            "--agent",
            "alpha",
            "--path",
            worktree.to_str().unwrap(),
            "--board-db",
            db.to_str().unwrap(),
            "--",
            "sh",
            "-c",
            "printf confined > note.txt; printf leaked > \"$OUTSIDE\"",
        ])
        .env("HUNT_BOARD_DB", db.with_extension("unused"))
        .env("OUTSIDE", &outside)
        .output()
        .expect("spawn confined write");
    assert!(
        !write.status.success(),
        "a write outside the worktree must fail: {write:?}"
    );
    assert!(
        inside.is_file(),
        "the worktree write must succeed: {write:?}"
    );
    assert_eq!(fs::read_to_string(&inside).expect("note"), "confined");
    assert!(!outside.exists(), "nothing may appear outside the worktree");

    let stranger = Command::new(env!("CARGO_BIN_EXE_hunt"))
        .args([
            "board",
            "worktree",
            "run",
            "--agent",
            "beta",
            "--path",
            worktree.to_str().unwrap(),
            "--board-db",
            db.to_str().unwrap(),
            "--",
            "sh",
            "-c",
            "printf stolen > stolen.txt",
        ])
        .env("HUNT_BOARD_DB", db.with_extension("unused"))
        .output()
        .expect("spawn stranger");
    assert_eq!(stranger.status.code(), Some(2), "{stranger:?}");
    assert!(!worktree.join("stolen.txt").exists());

    let bare = Command::new(env!("CARGO_BIN_EXE_hunt"))
        .args([
            "board",
            "worktree",
            "run",
            "--agent",
            "alpha",
            "--path",
            worktree.to_str().unwrap(),
            "--board-db",
            db.to_str().unwrap(),
            "--",
            "true",
        ])
        .env("HUNT_BOARD_DB", db.with_extension("unused"))
        // Ubuntu merges /bin into /usr/bin, so naming either directory still
        // finds bwrap. An empty directory is a PATH that cannot.
        .env("PATH", tmp.path())
        .output()
        .expect("spawn without bwrap");
    assert!(
        !bare.status.success(),
        "missing bwrap must refuse: {bare:?}"
    );
    let stderr = String::from_utf8_lossy(&bare.stderr);
    assert!(
        stderr.contains("bwrap"),
        "the refusal must name bwrap: {stderr}"
    );

    let removed = hunt(
        &db,
        &[
            "worktree",
            "remove",
            "--agent",
            "alpha",
            "--path",
            worktree.to_str().unwrap(),
        ],
    );
    assert!(removed.status.success(), "{removed:?}");
    assert!(!worktree.exists(), "remove deletes the claimed worktree");
    assert!(
        primary.join("README").is_file(),
        "the primary checkout stays"
    );
}
