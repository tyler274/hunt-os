#![forbid(unsafe_code)]
use std::{fs, path::Path, process::Command};

fn run(dir: &Path, args: &[&str], code: i32) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_agent-board"))
        .args(args)
        .current_dir(dir)
        .env_remove("HUNT_BOARD_DB")
        .env("CARGO_NET_OFFLINE", "true")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn setup_preserves_settings_messages_and_claims() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir(dir.join("src")).unwrap();
    fs::write(dir.join("src/lib.rs"), "").unwrap();
    let manifest = "[package]\nname='sample'\nversion='0.1.0'\nedition='2021'\n[dependencies]\nboard={package='agent-board',version='0.1',default-features=false}\n";
    fs::write(dir.join("Cargo.toml"), manifest).unwrap();
    run(dir, &["init", "--no-add"], 0);
    assert_eq!(
        fs::read_to_string(dir.join(".agent-board/.gitignore")).unwrap(),
        "*\n"
    );
    for id in ["a", "b"] {
        run(
            dir,
            &[
                "join",
                "--agent",
                id,
                "--harness",
                "shell",
                "--role",
                "peer",
            ],
            0,
        );
    }
    run(
        dir,
        &[
            "post", "--from", "a", "--to", "b", "--topic", "test", "--body", "ready",
        ],
        0,
    );
    run(dir, &["claim", "--agent", "a", "--resource", "src"], 0);
    run(dir, &["init"], 0);
    assert_eq!(
        fs::read_to_string(dir.join("Cargo.toml")).unwrap(),
        manifest
    );
    let page = run(&dir.join("src"), &["read", "--agent", "b"], 0);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&page).unwrap()["messages"][0]["body"],
        "ready"
    );
    run(dir, &["claim", "--agent", "b", "--resource", "src"], 2);
}

#[test]
fn setup_requires_a_package_and_respects_existing_ignore_rules() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    run(dir, &["init"], 1);
    assert!(!dir.join(".agent-board").exists());
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname='sample'\nversion='0.1.0'\n[lib]\npath='lib.rs'\n",
    )
    .unwrap();
    fs::write(dir.join("lib.rs"), "").unwrap();
    fs::create_dir(dir.join(".agent-board")).unwrap();
    fs::write(dir.join(".agent-board/.gitignore"), "keep\n").unwrap();
    run(dir, &["init", "--no-add"], 1);
    assert!(!dir.join(".agent-board/board.db").exists());
}
