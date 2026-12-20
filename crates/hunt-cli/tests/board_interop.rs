#![forbid(unsafe_code)]

use std::process::Command;
use std::sync::OnceLock;

use hunt_mcp::McpServer;
use serde_json::{json, Value};

/// Build the standalone binary from the same locked Git package as `hunt board`.
/// Cargo only sets `CARGO_BIN_EXE_*` for binaries in this test's own package.
fn agent_board_bin() -> &'static str {
    static BIN: OnceLock<String> = OnceLock::new();
    BIN.get_or_init(|| {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let target = std::env::temp_dir().join(format!("board-interop-bin-{}", std::process::id()));
        let out = Command::new("cargo")
            .args([
                "build",
                "--locked",
                "--manifest-path",
                manifest.to_str().expect("utf-8 path"),
                "-p",
                "agent-board-cli",
                "--bin",
                "agent-board",
            ])
            .env("CARGO_TARGET_DIR", &target)
            .output()
            .expect("cargo on PATH");
        assert!(
            out.status.success(),
            "building agent-board failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        target
            .join("debug/agent-board")
            .to_str()
            .expect("utf-8 path")
            .to_owned()
    })
}

fn call(server: &mut McpServer, tool: &str, arguments: Value) -> Value {
    let request = json!({"jsonrpc":"2.0", "id":1, "method":"tools/call",
        "params":{"name":tool, "arguments":arguments}});
    let response = server.handle_line(&request.to_string()).expect("response");
    let result = &response["result"];
    assert_eq!(result["isError"], false, "{response}");
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn shell_and_mcp_agents_exchange_messages_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let board = dir.path().join("shared.db");
    let open = || McpServer::open_with_board(None, None, Some(&board)).unwrap();
    let shell = |args: &[&str]| -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_hunt"))
            .arg("board")
            .args(args)
            .arg("--board-db")
            .arg(&board)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let mut server = open();
    call(
        &mut server,
        "board_join",
        json!({"agent":"lead","role":"planner","harness":"mcp"}),
    );
    shell(&[
        "join",
        "--agent",
        "worker",
        "--role",
        "review",
        "--harness",
        "shell",
    ]);
    let posted = call(
        &mut server,
        "board_post",
        json!({"from":"lead","topic":"check","to":"worker","kind":"request","body":"Check the migration"}),
    );
    let inbox = shell(&["read", "--agent", "worker"]);
    assert_eq!(inbox["messages"][0]["body"], "Check the migration");
    assert_eq!(inbox["messages"][0]["seq"], posted["seq"]);
    shell(&[
        "post",
        "--from",
        "worker",
        "--topic",
        "check",
        "--to",
        "lead",
        "--reply-to",
        &posted["seq"].to_string(),
        "--body",
        "Migration verified",
    ]);
    let response = call(&mut server, "board_read", json!({"agent":"lead"}));
    let reply = &response["messages"][0];
    assert_eq!(reply["body"], "Migration verified");
    assert_eq!(reply["kind"]["reply"]["to"], posted["seq"]);
    drop(server);
    let mut server = open();
    let replay = call(&mut server, "board_read", json!({"agent":"lead"}));
    assert_eq!(replay, response);
    call(
        &mut server,
        "board_read",
        json!({"agent":"lead","ack_through":reply["seq"]}),
    );
    assert_eq!(shell(&["read", "--agent", "lead"])["messages"], json!([]));
}

#[test]
fn shell_and_mcp_return_the_same_mention_graph() {
    let dir = tempfile::tempdir().unwrap();
    let board = dir.path().join("shared.db");
    let shell = |args: &[&str]| -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_hunt"))
            .arg("board")
            .args(args)
            .arg("--board-db")
            .arg(&board)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };
    for agent in ["alpha", "beta"] {
        shell(&[
            "join",
            "--agent",
            agent,
            "--role",
            "worker",
            "--harness",
            "shell",
        ]);
    }
    for (from, body) in [
        ("alpha", "see @beta"),
        ("alpha", "see @beta"),
        ("beta", "@alpha once"),
    ] {
        shell(&["post", "--from", from, "--topic", "work", "--body", body]);
    }
    let mut server = McpServer::open_with_board(None, None, Some(&board)).unwrap();
    let graph = call(&mut server, "board_graph", json!({}));
    assert_eq!(shell(&["graph"]), graph);
    let edges: Vec<(&str, &str, u64)> = graph["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|edge| {
            (
                edge["from"].as_str().unwrap(),
                edge["to"].as_str().unwrap(),
                edge["count"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(edges, [("alpha", "beta", 2), ("beta", "alpha", 1)]);
}

/// `agent-board` against one disposable board. `HOME` and `HUNT_BOARD_DB` are
/// removed so the test never touches a real board or the user's home.
fn agent_board(db: &std::path::Path, args: &[&str]) -> Value {
    let out = Command::new(agent_board_bin())
        .args(args)
        .args(["--board-db", db.to_str().expect("utf-8 path")])
        .env_remove("HOME")
        .env_remove("HUNT_BOARD_DB")
        .output()
        .expect("spawn agent-board");
    assert!(
        out.status.success(),
        "agent-board {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap_or_else(|_| {
        panic!(
            "agent-board {args:?} did not print JSON: {}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

fn init_git_repo(dir: &std::path::Path) {
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_CONFIG_GLOBAL")
            .output()
            .expect("git");
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "board@example.test"]);
    git(&["config", "user.name", "Board Test"]);
    std::fs::write(dir.join("README.md"), "temp repo\n").unwrap();
    git(&["add", "README.md"]);
    git(&["commit", "-q", "-m", "init"]);
}

/// Two worktrees of one disposable repo write the same board at once.
#[test]
fn concurrent_writers_across_worktrees_share_one_board() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    init_git_repo(&repo);
    let worktree = dir.path().join("worker-tree");
    let added = Command::new("git")
        .args([
            "worktree",
            "add",
            "-q",
            "-b",
            "worker",
            worktree.to_str().unwrap(),
        ])
        .current_dir(&repo)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(added.status.success(), "{added:?}");

    let board = dir.path().join("shared.db");
    agent_board(
        &board,
        &[
            "join",
            "--agent",
            "lead",
            "--harness",
            "shell",
            "--role",
            "lead",
        ],
    );
    agent_board(
        &board,
        &[
            "join",
            "--agent",
            "worker",
            "--harness",
            "shell",
            "--role",
            "worker",
        ],
    );

    let post = |cwd: &std::path::Path, from: &str, body: &str, board: &std::path::Path| {
        let out = Command::new(agent_board_bin())
            .args([
                "post",
                "--from",
                from,
                "--topic",
                "work",
                "--body",
                body,
                "--board-db",
                board.to_str().unwrap(),
            ])
            .current_dir(cwd)
            .env_remove("HOME")
            .env_remove("HUNT_BOARD_DB")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    let repo_thread = std::thread::spawn({
        let repo = repo.clone();
        let board = board.clone();
        move || {
            for n in 0..8 {
                post(&repo, "lead", &format!("lead {n}"), &board);
            }
        }
    });
    for n in 0..8 {
        post(&worktree, "worker", &format!("worker {n}"), &board);
    }
    repo_thread.join().unwrap();

    let export = agent_board(&board, &["export"]);
    let messages = export["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 16, "every post lands once");
    let seqs: Vec<i64> = messages
        .iter()
        .map(|m| m["seq"].as_i64().unwrap())
        .collect();
    let mut sorted = seqs.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), 16, "concurrent writers keep unique sequences");
}

/// `wait` returns when a post names the parked agent or the whole board.
#[test]
fn wait_wakes_on_mention_and_on_all() {
    let dir = tempfile::tempdir().unwrap();
    let board = dir.path().join("shared.db");
    for (agent, role) in [("lead", "lead"), ("sleeper", "worker")] {
        agent_board(
            &board,
            &[
                "join",
                "--agent",
                agent,
                "--harness",
                "shell",
                "--role",
                role,
            ],
        );
    }

    // Sequences start at 1, so seed one post and wait strictly after it.
    let seed = agent_board(
        &board,
        &[
            "post", "--from", "lead", "--topic", "work", "--body", "seed",
        ],
    );
    let since = seed["seq"].to_string();

    let park = |filter: &[&str]| {
        Command::new(agent_board_bin())
            .args([
                "wait",
                "--agent",
                "sleeper",
                "--since",
                since.trim_matches('"'),
            ])
            .args(filter)
            .args(["--timeout-secs", "15", "--board-db"])
            .arg(&board)
            .env_remove("HOME")
            .env_remove("HUNT_BOARD_DB")
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let mention_wait = park(&["--mentions-only", "true"]);
    std::thread::sleep(std::time::Duration::from_millis(400));
    // A broadcast that names nobody must not wake a mention wait.
    agent_board(
        &board,
        &[
            "post",
            "--from",
            "lead",
            "--topic",
            "work",
            "--body",
            "no names here",
        ],
    );
    agent_board(
        &board,
        &[
            "post",
            "--from",
            "lead",
            "--topic",
            "work",
            "--body",
            "@sleeper your turn",
        ],
    );
    let out = mention_wait.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let woke: Value = serde_json::from_slice(&out.stdout).unwrap();
    let bodies: Vec<&str> = woke["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["body"].as_str().unwrap())
        .collect();
    assert_eq!(bodies, ["@sleeper your turn"]);

    let head = agent_board(&board, &["export"])["head"].to_string();
    let all_wait = Command::new(agent_board_bin())
        .args([
            "wait",
            "--agent",
            "sleeper",
            "--since",
            head.trim_matches('"'),
            "--all",
            "true",
            "--timeout-secs",
            "15",
            "--board-db",
        ])
        .arg(&board)
        .env_remove("HOME")
        .env_remove("HUNT_BOARD_DB")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(400));
    agent_board(
        &board,
        &[
            "post",
            "--from",
            "lead",
            "--topic",
            "work",
            "--body",
            "@all status check",
        ],
    );
    let out = all_wait.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let woke: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(woke["messages"][0]["body"], "@all status check");
}

/// Finishing a task unblocks its dependents, and a cycle is refused.
#[test]
fn task_dag_unblocks_dependents_and_rejects_cycles() {
    let dir = tempfile::tempdir().unwrap();
    let board = dir.path().join("shared.db");
    agent_board(
        &board,
        &[
            "join",
            "--agent",
            "lead",
            "--harness",
            "shell",
            "--role",
            "lead",
        ],
    );
    agent_board(
        &board,
        &[
            "task", "--op", "create", "--agent", "lead", "--id", "base", "--title", "Base",
        ],
    );
    agent_board(
        &board,
        &[
            "task",
            "--op",
            "create",
            "--agent",
            "lead",
            "--id",
            "next",
            "--title",
            "Next",
            "--depends-on",
            "base",
        ],
    );
    let blocked = agent_board(&board, &["task", "--op", "list"]);
    let next = blocked["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "next")
        .unwrap();
    assert_eq!(next["status"], "blocked");

    let saved = agent_board(
        &board,
        &[
            "task", "--op", "update", "--agent", "lead", "--id", "base", "--status", "done",
        ],
    );
    assert_eq!(saved["unblocked"], json!(["next"]));
    let after = agent_board(&board, &["task", "--op", "list"]);
    let next = after["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "next")
        .unwrap();
    assert_eq!(next["status"], "pending");

    let cycle = Command::new(agent_board_bin())
        .args([
            "task",
            "--op",
            "create",
            "--agent",
            "lead",
            "--id",
            "base",
            "--title",
            "Base",
            "--depends-on",
            "next",
            "--board-db",
        ])
        .arg(&board)
        .env_remove("HOME")
        .env_remove("HUNT_BOARD_DB")
        .output()
        .unwrap();
    assert!(!cycle.status.success(), "a cycle must be rejected");
    assert!(
        String::from_utf8_lossy(&cycle.stderr).contains("cycle"),
        "{cycle:?}"
    );
}

/// Only the coordinator, the target, or the spawning agent may kill a member.
#[test]
fn kill_enforces_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let board = dir.path().join("shared.db");
    agent_board(
        &board,
        &[
            "join",
            "--agent",
            "lead",
            "--harness",
            "shell",
            "--role",
            "lead",
        ],
    );
    agent_board(
        &board,
        &[
            "join",
            "--agent",
            "worker",
            "--harness",
            "shell",
            "--role",
            "worker",
            "--spawned-by",
            "lead",
        ],
    );
    agent_board(
        &board,
        &[
            "join",
            "--agent",
            "bystander",
            "--harness",
            "shell",
            "--role",
            "worker",
        ],
    );

    let refused = Command::new(agent_board_bin())
        .args([
            "kill",
            "--authority",
            "bystander",
            "--target",
            "worker",
            "--board-db",
        ])
        .arg(&board)
        .env_remove("HOME")
        .env_remove("HUNT_BOARD_DB")
        .output()
        .unwrap();
    assert!(!refused.status.success(), "a bystander cannot kill");
    let still = agent_board(&board, &["roster"]);
    let worker = still["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["agent"] == "worker")
        .unwrap();
    assert_ne!(worker["state"], "killed");

    let killed = agent_board(
        &board,
        &["kill", "--authority", "lead", "--target", "worker"],
    );
    assert_eq!(killed["agent"], "worker");
    let after = agent_board(&board, &["roster"]);
    let worker = after["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["agent"] == "worker")
        .unwrap();
    assert_eq!(worker["state"], "killed");
}

/// A silent board with an expired lease is reported as stalled.
#[test]
fn check_stall_reports_silence_and_stale_claims() {
    let dir = tempfile::tempdir().unwrap();
    let board = dir.path().join("shared.db");
    agent_board(
        &board,
        &[
            "join",
            "--agent",
            "lead",
            "--harness",
            "shell",
            "--role",
            "lead",
        ],
    );
    agent_board(
        &board,
        &[
            "claim",
            "--agent",
            "lead",
            "--resource",
            "task:schema",
            "--ttl-secs",
            "1",
        ],
    );
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let report = agent_board(
        &board,
        &["monitor", "--silence-secs", "1", "--mention-secs", "1"],
    );
    let stall = &report["report"];
    assert_eq!(stall["silent"], true);
    assert_eq!(stall["stale_claims"][0]["resource"], "task:schema");
    assert!(stall["recommendation"].is_object(), "{report}");
}

/// The standalone `agent-board mcp` server answers one stdio JSON-RPC call.
#[test]
fn standalone_mcp_stdio_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let board = dir.path().join("shared.db");
    agent_board(
        &board,
        &[
            "join",
            "--agent",
            "lead",
            "--harness",
            "mcp",
            "--role",
            "lead",
        ],
    );
    let mut child = Command::new(agent_board_bin())
        .args(["mcp", "--board-db", board.to_str().unwrap()])
        .env_remove("HOME")
        .env_remove("HUNT_BOARD_DB")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
    let request = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "board_status", "arguments": {}}
    });
    std::io::Write::write_all(&mut stdin, format!("{request}\n").as_bytes()).unwrap();
    drop(stdin);
    let mut line = String::new();
    std::io::BufRead::read_line(&mut stdout, &mut line).unwrap();
    let response: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(response["id"], 1);
    assert_eq!(response["result"]["isError"], false);
    let payload: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["agents"][0]["agent"], "lead");
    let _ = child.wait();
}

/// The same channel name, `@#` extraction, and visibility cases run through
/// the Rust protocol and the vendored native `channels.mjs`, and both sides must agree.
#[test]
fn channel_rules_match_channels_mjs() {
    let script = r#"
import { pathToFileURL } from 'node:url';
const channels = await import(pathToFileURL(process.argv[1]).href);
const names = ['parser', 'ui', 'a1', 'Parser', '1parser', 'main', 'all', 'here', 'parser_ui', ''];
const texts = [
  'see @#Parser and @#ui, then @#parser again',
  'ask @#main',
  'x@#parser',
  '@#all @#here',
  '@#parser is the AST stable?',
];
const roles = [
  ['coordinator', 'lead'],
  ['narrator', 'voice'],
  ['monitor', 'watch'],
  ['worker', 'narrator-2'],
  ['worker', 'parser'],
  ['', 'monitor'],
];
const grammar = /^[a-z][a-z0-9-]{0,23}$/;
const reserved = new Set(['main', 'all', 'here']);
process.stdout.write(JSON.stringify({
  names: names.map((name) => ({
    name,
    grammar: grammar.test(name),
    creatable: grammar.test(name) && !reserved.has(name),
  })),
  mentions: texts.map((text) => channels.channelMentions(text)),
  roles: roles.map(([role, name]) => ({
    role,
    name,
    all: channels.effectiveChannels(role, null, name).includes('*'),
  })),
  calls: [
    channels.mentionsIn('@#parser ready', 'parser', ['parser'], (c) => c === 'parser'),
    channels.mentionsIn('@#parser ready', 'ui', [], (c) => c === 'parser'),
    channels.mentionsIn('@#parser ready', 'lead', ['*'], (c) => c === 'parser'),
    channels.mentionsIn('@#main', 'lead', ['*'], () => true),
    channels.mentionsIn('@#parser ready', 'parser', ['parser'], () => false),
  ],
  sees: [
    channels.seesIn('reader', [], { channel: 'main', agent: 'writer', text: 'hi' }, () => true),
    channels.seesIn('reader', [], { channel: 'parser', agent: 'writer', text: 'hi' }, () => true),
    channels.seesIn('reader', ['parser'], { channel: 'parser', agent: 'writer', text: 'hi' }, () => true),
    channels.seesIn('reader', ['*'], { channel: 'parser', agent: 'writer', text: 'hi' }, () => true),
    channels.seesIn('reader', [], { channel: 'parser', agent: 'reader', text: 'hi' }, () => true),
    channels.seesIn('parser', ['parser'], { channel: 'main', agent: 'ui', text: '@#parser ready' }, (c) => c === 'parser'),
  ],
}));
"#;
    let source =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/channels.mjs");
    assert!(
        source.is_file(),
        "vendored channels.mjs fixture is missing: {}",
        source.display()
    );
    let out = Command::new("node")
        .args([
            "--input-type=module",
            "-e",
            script,
            source.to_str().expect("utf-8 fixture path"),
        ])
        .output()
        .expect("node on PATH");
    assert!(
        out.status.success(),
        "channels.mjs interop failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let js: Value = serde_json::from_slice(&out.stdout).expect("channels.mjs json");

    for case in js["names"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        assert_eq!(
            agent_board::channel_name_grammar(name),
            case["grammar"].as_bool().unwrap(),
            "grammar {name}"
        );
        assert_eq!(
            agent_board::ChannelName::parse(name).is_ok(),
            case["creatable"].as_bool().unwrap(),
            "creatable {name}"
        );
    }
    let texts = [
        "see @#Parser and @#ui, then @#parser again",
        "ask @#main",
        "x@#parser",
        "@#all @#here",
        "@#parser is the AST stable?",
    ];
    for (index, text) in texts.iter().enumerate() {
        let expected: Vec<String> = js["mentions"][index]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(agent_board::channel_mentions(text), expected, "{text}");
    }
    for case in js["roles"].as_array().unwrap() {
        assert_eq!(
            agent_board::sees_every_channel(
                case["role"].as_str().unwrap(),
                case["name"].as_str().unwrap()
            ),
            case["all"].as_bool().unwrap()
        );
    }
    let calls = [
        agent_board::channel_mention_calls("@#parser ready", &["parser".into()], false, |name| {
            name == "parser"
        }),
        agent_board::channel_mention_calls("@#parser ready", &[], false, |name| name == "parser"),
        agent_board::channel_mention_calls("@#parser ready", &[], true, |name| name == "parser"),
        agent_board::channel_mention_calls("@#main", &[], true, |_| true),
        agent_board::channel_mention_calls("@#parser ready", &["parser".into()], false, |_| false),
    ];
    for (index, rust) in calls.iter().enumerate() {
        assert_eq!(*rust, js["calls"][index].as_bool().unwrap(), "call {index}");
    }
    let sight = |reader, role, sender, recipient, channel, seq, subscribed_seq, mentioned| {
        agent_board::ChannelSight {
            reader,
            role,
            sender,
            recipient,
            channel,
            seq,
            subscribed_seq,
            mentioned,
        }
    };
    let sees = [
        agent_board::default_channel_visible(sight(
            "reader", "worker", "writer", None, "main", 2, None, false,
        )),
        agent_board::default_channel_visible(sight(
            "reader", "worker", "writer", None, "parser", 2, None, false,
        )),
        agent_board::default_channel_visible(sight(
            "reader",
            "worker",
            "writer",
            None,
            "parser",
            3,
            Some(2),
            false,
        )),
        agent_board::default_channel_visible(sight(
            "reader",
            "coordinator",
            "writer",
            None,
            "parser",
            2,
            None,
            false,
        )),
        agent_board::default_channel_visible(sight(
            "reader", "worker", "reader", None, "parser", 2, None, false,
        )),
        agent_board::default_channel_visible(sight(
            "parser", "worker", "ui", None, "main", 2, None, true,
        )),
    ];
    for (index, rust) in sees.iter().enumerate() {
        assert_eq!(*rust, js["sees"][index].as_bool().unwrap(), "sees {index}");
    }
}

/// The protocol crate builds for wasm32 with the store compiled out.
#[test]
fn protocol_crate_builds_for_wasm32_without_default_features() {
    // Cargo only accepts feature flags in the package's own workspace.
    let metadata = Command::new("cargo")
        .args(["metadata", "--locked", "--format-version", "1"])
        .output()
        .expect("cargo on PATH");
    assert!(
        metadata.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&metadata.stderr)
    );
    let graph: Value = serde_json::from_slice(&metadata.stdout).expect("Cargo metadata JSON");
    let manifest = graph["packages"]
        .as_array()
        .expect("resolved packages")
        .iter()
        .find(|package| package["name"] == "agent-board")
        .and_then(|package| package["manifest_path"].as_str())
        .expect("locked agent-board manifest");
    let target = std::env::temp_dir().join(format!("board-interop-wasm-{}", std::process::id()));
    let out = Command::new("cargo")
        .args([
            "build",
            "--manifest-path",
            manifest,
            "--locked",
            "--no-default-features",
            "--target",
            "wasm32-unknown-unknown",
        ])
        .env("CARGO_TARGET_DIR", &target)
        .output()
        .expect("cargo on PATH");
    assert!(
        out.status.success(),
        "wasm32 build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
