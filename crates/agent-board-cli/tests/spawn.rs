//! Opt-in spawn starts fake harness binaries from PATH.
#![forbid(unsafe_code)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_agent-board")
}

fn write_fake(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, body).unwrap();
    let mut perms = fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&path, perms).unwrap();
    path
}

fn recorder(record: &Path) -> String {
    format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{record}/args'\npwd > '{record}/pwd'\nprintf '%s\\n' \"$AGENT_BOARD_AGENT\" > '{record}/agent'\nprintf '%s\\n' \"$AGENT_BOARD_HARNESS\" > '{record}/harness'\nexit 0\n",
        record = record.display()
    )
}

fn path_with(bin_dir: &Path) -> String {
    bin_dir.display().to_string()
}

fn run(cwd: &Path, path: &str, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(bin())
        .args(args)
        .current_dir(cwd)
        .env("PATH", path)
        .env_remove("HUNT_BOARD_DB")
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(1),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

#[test]
fn spawn_without_run_does_not_start_the_fake_binary() {
    let root = tempfile::tempdir().unwrap();
    let bin_dir = root.path().join("bin");
    let record = root.path().join("record");
    fs::create_dir(&bin_dir).unwrap();
    fs::create_dir(&record).unwrap();
    write_fake(&bin_dir, "claude", &recorder(&record));

    let (code, stdout, stderr) = run(
        root.path(),
        &path_with(&bin_dir),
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
            root.path().to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stderr: {stderr}\nstdout: {stdout}");
    let plan: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(plan["ran"], false);
    assert_eq!(plan["args"], serde_json::json!(["--print", "look only"]));
    assert!(!record.join("args").exists());
}

#[test]
fn spawn_plan_uses_documented_argv_and_does_not_invent_orca_flags() {
    let root = tempfile::tempdir().unwrap();
    let empty = root.path().join("empty");
    fs::create_dir(&empty).unwrap();
    let inherit = root.path().to_str().unwrap();

    for (harness, program, expected_args) in [
        ("claude", "claude", vec!["--print", "look only"]),
        ("codex", "codex", vec!["exec", "look only"]),
        ("opencode", "opencode", vec!["run", "look only"]),
        ("gemini", "gemini", vec!["-p", "look only"]),
        ("antigravity", "agy", vec!["-p", "look only"]),
        ("hermes", "hermes", vec!["-z", "look only"]),
        ("orca", "orca", Vec::<&str>::new()),
    ] {
        let (code, stdout, stderr) = run(
            root.path(),
            &path_with(&empty),
            &[
                "spawn",
                "--agent",
                "worker",
                "--harness",
                harness,
                "--prompt",
                "look only",
                "--workspace",
                "inherit",
                "--inherit-path",
                inherit,
            ],
        );
        assert_eq!(code, 0, "{harness} stderr: {stderr}\nstdout: {stdout}");
        let plan: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(plan["ran"], false);
        assert_eq!(plan["program"], program);
        assert_eq!(plan["args"], serde_json::json!(expected_args));
        assert!(!plan["args"]
            .as_array()
            .unwrap()
            .iter()
            .any(|arg| arg == "--agent"));
    }
}

#[test]
fn spawn_run_starts_fake_harnesses_with_documented_argv() {
    let root = tempfile::tempdir().unwrap();
    let bin_dir = root.path().join("bin");
    fs::create_dir(&bin_dir).unwrap();
    let path = path_with(&bin_dir);

    for (harness, program, expected_args) in [
        ("claude", "claude", vec!["--print", "look only"]),
        ("codex", "codex", vec!["exec", "look only"]),
        ("opencode", "opencode", vec!["run", "look only"]),
        ("gemini", "gemini", vec!["-p", "look only"]),
        ("antigravity", "agy", vec!["-p", "look only"]),
        ("hermes", "hermes", vec!["-z", "look only"]),
    ] {
        let record = root.path().join(format!("record-{harness}"));
        fs::create_dir(&record).unwrap();
        write_fake(&bin_dir, program, &recorder(&record));

        let (code, stdout, stderr) = run(
            root.path(),
            &path,
            &[
                "spawn",
                "--agent",
                "worker",
                "--harness",
                harness,
                "--prompt",
                "look only",
                "--workspace",
                "inherit",
                "--inherit-path",
                root.path().to_str().unwrap(),
                "--run",
                "true",
            ],
        );
        assert_eq!(code, 0, "{harness} stderr: {stderr}\nstdout: {stdout}");
        let plan: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(plan["ran"], true);
        assert_eq!(plan["program"], program);
        assert_eq!(plan["args"], serde_json::json!(expected_args));
        assert!(!plan["args"]
            .as_array()
            .unwrap()
            .iter()
            .any(|arg| arg == "--agent"));

        let recorded = fs::read_to_string(record.join("args")).unwrap();
        let recorded: Vec<&str> = recorded.lines().collect();
        assert_eq!(recorded, expected_args);
        assert_eq!(
            fs::read_to_string(record.join("pwd")).unwrap().trim(),
            root.path().canonicalize().unwrap().to_str().unwrap()
        );
        assert_eq!(
            fs::read_to_string(record.join("agent")).unwrap().trim(),
            "worker"
        );
        assert_eq!(
            fs::read_to_string(record.join("harness")).unwrap().trim(),
            harness
        );
    }
}

#[test]
fn spawn_run_fails_closed_for_missing_binary_nonzero_exit_and_orca() {
    let root = tempfile::tempdir().unwrap();
    let empty = root.path().join("empty");
    let bin_dir = root.path().join("bin");
    let record = root.path().join("record");
    fs::create_dir(&empty).unwrap();
    fs::create_dir(&bin_dir).unwrap();
    fs::create_dir(&record).unwrap();

    let inherit = root.path().to_str().unwrap();
    let missing = run(
        root.path(),
        &path_with(&empty),
        &[
            "spawn",
            "--agent",
            "worker",
            "--harness",
            "claude",
            "--prompt",
            "look only",
            "--inherit-path",
            inherit,
            "--run",
            "true",
        ],
    );
    assert_ne!(missing.0, 0, "{}", missing.1);
    assert!(!missing.1.contains("\"ran\":true"));
    assert!(
        missing.2.contains("failed to start claude"),
        "{}",
        missing.2
    );

    write_fake(&bin_dir, "claude", "#!/bin/sh\nexit 7\n");
    let failed = run(
        root.path(),
        &path_with(&bin_dir),
        &[
            "spawn",
            "--agent",
            "worker",
            "--harness",
            "claude",
            "--prompt",
            "look only",
            "--inherit-path",
            inherit,
            "--run",
            "true",
        ],
    );
    assert_ne!(failed.0, 0, "{}", failed.1);
    assert!(!failed.1.contains("\"ran\":true"));
    assert!(failed.2.contains("claude exited"), "{}", failed.2);

    write_fake(&bin_dir, "orca", &recorder(&record));
    let other = run(
        root.path(),
        &path_with(&bin_dir),
        &[
            "spawn",
            "--agent",
            "worker",
            "--harness",
            "orca",
            "--prompt",
            "look only",
            "--inherit-path",
            inherit,
            "--run",
            "true",
        ],
    );
    assert_ne!(other.0, 0, "{}", other.1);
    assert!(!other.1.contains("\"ran\":true"));
    assert!(
        other.2.contains("orca stays plan-only") && other.2.contains("no documented one-shot argv"),
        "{}",
        other.2
    );
    assert!(!record.join("args").exists());
}
