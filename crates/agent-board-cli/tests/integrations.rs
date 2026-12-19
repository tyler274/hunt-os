#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn run(dir: &Path, home: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_agent-board"))
        .args(args)
        .current_dir(dir)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env_remove("HUNT_BOARD_DB")
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(1),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

fn assert_ok(code: i32, stderr: &str) {
    assert_eq!(code, 0, "{stderr}");
}

struct Fixture {
    project: PathBuf,
    home: PathBuf,
    _project: tempfile::TempDir,
    _home: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    Fixture {
        project: project.path().to_path_buf(),
        home: home.path().to_path_buf(),
        _project: project,
        _home: home,
    }
}

#[test]
fn dry_run_writes_nothing_and_previews_every_target() {
    let fix = fixture();
    let (code, stdout, stderr) = run(
        &fix.project,
        &fix.home,
        &["setup", "--all", "--scope", "project", "--dry-run"],
    );
    assert_ok(code, &stderr);
    assert!(stdout.contains("dry-run: no files written"), "{stdout}");
    for needle in [
        ".antigravity/mcp.json",
        ".mcp.json",
        ".cursor/mcp.json",
        ".vscode/mcp.json",
        ".codex/config.toml",
        "opencode.json",
        ".windsurf/mcp_config.json",
        ".zed/settings.json",
        ".gemini/settings.json",
        ".hermes/mcp.yaml",
        ".orca/mcp.json",
    ] {
        assert!(stdout.contains(needle), "{needle} missing from\n{stdout}");
        assert!(!fix.project.join(needle).exists(), "{needle} was written");
    }
}

#[test]
fn apply_is_idempotent_and_keeps_a_backup_of_unrelated_keys() {
    let fix = fixture();
    let cursor = fix.project.join(".cursor/mcp.json");
    fs::create_dir_all(cursor.parent().unwrap()).unwrap();
    fs::write(&cursor, "{\n  \"keep\": true,\n  \"mcpServers\": {}\n}\n").unwrap();

    let (code, stdout, stderr) = run(
        &fix.project,
        &fix.home,
        &["setup", "--target", "cursor", "--scope", "project", "--yes"],
    );
    assert_ok(code, &stderr);
    assert!(stdout.contains("applied"), "{stdout}");

    let written = fs::read_to_string(&cursor).unwrap();
    let json: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(json["keep"], true);
    assert_eq!(json["mcpServers"]["agent_board"]["command"], "agent-board");
    assert_eq!(json["mcpServers"]["agent_board"]["args"][0], "mcp");
    assert_eq!(json["mcpServers"]["agent_board"]["args"][1], "--board-db");
    assert!(json["mcpServers"]["agent_board"]["env"]["HUNT_BOARD_DB"]
        .as_str()
        .is_some_and(|path| path.ends_with(".agent-board/board.db")));

    let backup = fs::read_to_string(fix.project.join(".cursor/mcp.json.bak")).unwrap();
    assert!(backup.contains("\"keep\": true"), "{backup}");
    assert!(!backup.contains("agent_board"), "{backup}");

    let (code, stdout, stderr) = run(
        &fix.project,
        &fix.home,
        &["setup", "--target", "cursor", "--scope", "project", "--yes"],
    );
    assert_ok(code, &stderr);
    assert!(stdout.contains("unchanged"), "{stdout}");
    assert!(!stdout.contains("applied 1"), "{stdout}");
    assert_eq!(fs::read_to_string(&cursor).unwrap(), written);
}

#[test]
fn setup_refuses_to_overwrite_a_different_registration() {
    let fix = fixture();
    let path = fix.project.join("opencode.json");
    fs::write(
        &path,
        "{\n  \"mcp\": {\n    \"agent_board\": { \"type\": \"local\", \"command\": [\"other\"] }\n  }\n}\n",
    )
    .unwrap();
    let (code, stdout, stderr) = run(
        &fix.project,
        &fix.home,
        &["setup", "--target", "opencode", "--yes"],
    );
    assert_ok(code, &stderr);
    assert!(stdout.contains("skipped"), "{stdout}");
    assert!(!path.with_extension("json.bak").exists());
    assert!(fs::read_to_string(&path).unwrap().contains("other"));
}

#[test]
fn every_target_writes_valid_config_for_both_scopes() {
    let fix = fixture();
    for scope in ["project", "user"] {
        let (code, stdout, stderr) = run(
            &fix.project,
            &fix.home,
            &["setup", "--all", "--scope", scope, "--yes"],
        );
        assert_ok(code, &stderr);
        assert!(stdout.contains("applied"), "{stdout}");
    }
    let root_for = |scope: &str| -> &Path {
        if scope == "project" {
            &fix.project
        } else {
            &fix.home
        }
    };

    let json_files = [
        ("project", ".antigravity/mcp.json", "mcpServers"),
        ("user", ".gemini/antigravity/mcp.json", "mcpServers"),
        ("project", ".mcp.json", "mcpServers"),
        ("user", ".claude.json", "mcpServers"),
        ("project", ".cursor/mcp.json", "mcpServers"),
        ("user", ".cursor/mcp.json", "mcpServers"),
        ("project", ".vscode/mcp.json", "servers"),
        ("project", "opencode.json", "mcp"),
        ("user", ".config/opencode/opencode.json", "mcp"),
        ("project", ".windsurf/mcp_config.json", "mcpServers"),
        ("user", ".codeium/windsurf/mcp_config.json", "mcpServers"),
        ("project", ".zed/settings.json", "context_servers"),
        ("user", ".config/zed/settings.json", "context_servers"),
        ("project", ".gemini/settings.json", "mcpServers"),
        ("user", ".gemini/settings.json", "mcpServers"),
        ("project", ".orca/mcp.json", "servers"),
        ("user", ".orca/mcp.json", "servers"),
    ];
    for (scope, rel, table) in json_files {
        let text = fs::read_to_string(root_for(scope).join(rel))
            .unwrap_or_else(|error| panic!("{scope} {rel}: {error}"));
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(json[table].is_object(), "{scope} {rel}: {text}");
        assert!(
            text.contains("--board-db") || text.contains("HUNT_BOARD_DB"),
            "{scope} {rel} lacks the board path: {text}"
        );
    }
    assert!(!fix.home.join(".vscode/mcp.json").exists());

    for (scope, rel) in [
        ("project", ".codex/config.toml"),
        ("user", ".codex/config.toml"),
    ] {
        let text = fs::read_to_string(root_for(scope).join(rel)).unwrap();
        assert!(text.contains("[mcp_servers.agent_board]"), "{text}");
        assert!(text.contains("command = \"agent-board\""), "{text}");
        assert!(text.contains("--board-db"), "{text}");
        assert!(text.contains("HUNT_BOARD_DB"), "{text}");
    }
    for (scope, rel) in [
        ("project", ".hermes/mcp.yaml"),
        ("user", ".hermes/mcp.yaml"),
    ] {
        let text = fs::read_to_string(root_for(scope).join(rel)).unwrap();
        assert!(text.contains("mcp_servers:"), "{text}");
        assert!(text.contains("name: agent_board"), "{text}");
        assert!(text.contains("--board-db"), "{text}");
        assert!(text.contains("HUNT_BOARD_DB"), "{text}");
        assert!(!text.contains('\t'), "{text}");
    }
    for rel in ["AGENTS.md", "GEMINI.md"] {
        let text = fs::read_to_string(fix.project.join(rel)).unwrap();
        assert!(text.contains("agent-board-registration"), "{rel}: {text}");
    }
}

#[test]
fn detection_plans_only_installed_harnesses() {
    let fix = fixture();
    fs::create_dir(fix.project.join(".cursor")).unwrap();
    fs::create_dir(fix.home.join(".codex")).unwrap();
    let (code, stdout, stderr) = run(&fix.project, &fix.home, &["setup", "--dry-run"]);
    assert_ok(code, &stderr);
    assert!(stdout.contains(".cursor/mcp.json"), "{stdout}");
    assert!(!stdout.contains(".vscode/mcp.json"), "{stdout}");

    let (code, stdout, stderr) = run(
        &fix.project,
        &fix.home,
        &["setup", "--scope", "user", "--dry-run"],
    );
    assert_ok(code, &stderr);
    assert!(stdout.contains(".codex/config.toml"), "{stdout}");
    assert!(!stdout.contains(".cursor"), "{stdout}");
}

#[test]
fn doctor_reports_the_mcp_server_and_a_one_line_fix_for_drift() {
    let fix = fixture();
    fs::create_dir_all(fix.project.join(".agent-board")).unwrap();
    fs::write(fix.project.join(".agent-board/board.db"), "not a database").unwrap();
    fs::create_dir(fix.project.join(".zed")).unwrap();

    let (code, stdout, stderr) = run(&fix.project, &fix.home, &["doctor"]);
    assert_eq!(code, 1, "{stderr}{stdout}");
    assert!(stdout.contains("ok  mcp"), "{stdout}");
    assert!(stdout.contains("fail  board"), "{stdout}");
    assert!(stdout.contains("fail  registration:zed"), "{stdout}");
    assert!(
        stdout.contains("agent-board setup --target zed --scope project --yes"),
        "{stdout}"
    );

    let _ = run(
        &fix.project,
        &fix.home,
        &["setup", "--target", "zed", "--yes"],
    );
    let (code, stdout, stderr) = run(&fix.project, &fix.home, &["doctor"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stdout.contains("ok  registration:zed"), "{stdout}");
    assert!(stdout.contains("ok  mcp"), "{stdout}");
    assert!(
        !stdout.contains("stdio MCP server is not implemented yet"),
        "{stdout}"
    );
}

#[test]
fn setup_upgrades_a_registration_that_lacks_the_board_path() {
    let fix = fixture();
    let cursor = fix.project.join(".cursor/mcp.json");
    fs::create_dir_all(cursor.parent().unwrap()).unwrap();
    fs::write(
        &cursor,
        "{\n  \"mcpServers\": {\n    \"agent_board\": { \"command\": \"agent-board\", \"args\": [\"mcp\"] }\n  }\n}\n",
    )
    .unwrap();
    let (code, stdout, stderr) = run(
        &fix.project,
        &fix.home,
        &["setup", "--target", "cursor", "--scope", "project", "--yes"],
    );
    assert_ok(code, &stderr);
    assert!(stdout.contains("applied"), "{stdout}");
    let written = fs::read_to_string(&cursor).unwrap();
    assert!(written.contains("--board-db"), "{written}");
    assert!(written.contains("HUNT_BOARD_DB"), "{written}");
}

#[test]
fn setup_upgrades_hermes_without_dropping_another_server() {
    let fix = fixture();
    let hermes = fix.project.join(".hermes/mcp.yaml");
    fs::create_dir_all(hermes.parent().unwrap()).unwrap();
    fs::write(
        &hermes,
        "mcp_servers:\n  - name: other\n    command: other-mcp\n  - name: agent_board\n    command: agent-board\n    args:\n      - mcp\n",
    )
    .unwrap();
    let (code, stdout, stderr) = run(
        &fix.project,
        &fix.home,
        &["setup", "--target", "hermes", "--scope", "project", "--yes"],
    );
    assert_ok(code, &stderr);
    assert!(stdout.contains("applied"), "{stdout}");
    assert!(
        !stdout.contains("skipped"),
        "hermes yaml was not upgraded: {stdout}"
    );
    let written = fs::read_to_string(&hermes).unwrap();
    assert!(written.contains("name: other"), "{written}");
    assert!(written.contains("command: other-mcp"), "{written}");
    assert!(written.contains("--board-db"), "{written}");
    assert!(written.contains("HUNT_BOARD_DB"), "{written}");
    assert_eq!(written.matches("name: agent_board").count(), 1, "{written}");
}

#[test]
fn doctor_fails_a_vscode_extension_stub_and_accepts_the_board_path() {
    let fix = fixture();
    let extension = fix
        .project
        .join("integrations/agent-board/vscode-extension/extension.js");
    fs::create_dir_all(extension.parent().unwrap()).unwrap();
    fs::write(
        &extension,
        "const { spawn } = require(\"child_process\");\nspawn(\"agent-board\", [\"status\"]);\n",
    )
    .unwrap();

    let (code, stdout, stderr) = run(&fix.project, &fix.home, &["doctor"]);
    assert_eq!(code, 1, "{stderr}{stdout}");
    assert!(stdout.contains("fail  vscode-extension"), "{stdout}");
    assert!(stdout.contains("without --board-db"), "{stdout}");
    assert!(stdout.contains("ok  mcp"), "{stdout}");

    fs::write(
        &extension,
        "const { spawn } = require(\"child_process\");\nspawn(\"agent-board\", [\"status\", \"--board-db\", boardDb]);\n",
    )
    .unwrap();
    let (_code, stdout, stderr) = run(&fix.project, &fix.home, &["doctor"]);
    assert!(
        stderr.is_empty() || !stderr.contains("vscode-extension"),
        "{stderr}"
    );
    assert!(stdout.contains("ok  vscode-extension"), "{stdout}");
    assert!(stdout.contains("ok  mcp"), "{stdout}");

    fs::remove_file(&extension).unwrap();
    let (_code, stdout, stderr) = run(&fix.project, &fix.home, &["doctor"]);
    assert!(
        stderr.is_empty() || !stderr.contains("vscode-extension"),
        "{stderr}"
    );
    assert!(
        !stdout.contains("vscode-extension"),
        "a missing extension must not fail doctor: {stdout}"
    );
}

#[test]
fn vscode_extension_status_argv_uses_the_resolved_board() {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("integrations/agent-board/vscode-extension/extension.test.js");
    let output = Command::new("node")
        .arg(&script)
        .output()
        .expect("node must be on PATH to test the VS Code extension");
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn shipped_bundles_match_the_registration_shape() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("integrations/agent-board");
    let antigravity = fs::read_to_string(root.join("antigravity-plugin/mcp.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&antigravity).unwrap();
    assert_eq!(json["mcpServers"]["agent_board"]["command"], "agent-board");
    assert_eq!(json["mcpServers"]["agent_board"]["args"][1], "--board-db");
    assert_eq!(
        json["mcpServers"]["agent_board"]["env"]["HUNT_BOARD_DB"],
        ".agent-board/board.db"
    );
    assert!(root.join("antigravity-plugin/SKILL.md").is_file());

    let plugin = fs::read_to_string(root.join("claude-plugin/plugin.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&plugin).unwrap();
    assert_eq!(json["name"], "agent-board");
    assert_eq!(json["mcpServers"]["agent_board"]["args"][1], "--board-db");
    assert_eq!(
        json["mcpServers"]["agent_board"]["env"]["HUNT_BOARD_DB"],
        ".agent-board/board.db"
    );
    assert!(root
        .join("claude-plugin/.claude/skills/agent-board/SKILL.md")
        .is_file());
    assert!(root
        .join("claude-plugin/.claude/commands/board.md")
        .is_file());

    let package = fs::read_to_string(root.join("vscode-extension/package.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&package).unwrap();
    assert_eq!(
        json["contributes"]["views"]["agent-board"][0]["type"],
        "webview"
    );
    let extension = fs::read_to_string(root.join("vscode-extension/extension.js")).unwrap();
    assert!(extension.contains("--board-db"), "{extension}");
    assert!(
        extension.contains(r#"["status", "--board-db""#),
        "{extension}"
    );

    for skill in [
        "agent-board-coordinator",
        "agent-board-worker",
        "agent-board-monitor",
    ] {
        let text = fs::read_to_string(root.join("skills").join(skill).join("SKILL.md")).unwrap();
        assert!(text.contains("name:"), "{skill}");
        assert!(!text.contains('@'), "{skill} contains an address");
    }
}
