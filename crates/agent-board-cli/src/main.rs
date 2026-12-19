#![forbid(unsafe_code)]

use agent_board::{BoardReply, BoardStore};
use agent_board_cli::{doctor, mcp, parse, runtime, setup, wait, Action};
use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

const HELP: &str = "agent-board init [--no-add]  Set up the current Cargo package
agent-board setup [--all | --target NAME ...] [--scope project|user] [--dry-run] [--yes]
agent-board doctor  Check the binary, the board, and IDE registrations
agent-board join --agent ID --harness NAME --role ROLE [--state active|waiting]
agent-board brief --agent ID (--worker ID | --tasks ID,ID | --worker NAME --n K) --role ROLE --body TEXT
agent-board post --from ID --topic NAME --body TEXT [--to ID] [--kind note|request | --reply-to SEQ] [--dedupe-key KEY] [--channel NAME]
agent-board read --agent ID [--topic NAME | --ack-through SEQ | --since SEQ | --seqs SEQ,SEQ] [--mentions-only] [--limit N] [--channel NAME|*]
agent-board channel --agent ID --op create|subscribe|unsubscribe|list|archive [--channel NAME] [--topic TEXT] [--member ID]
agent-board wait --agent ID --since SEQ [--mentions-only | --all] [--timeout-secs N]
agent-board claim --agent ID --resource KEY ... [--ttl-secs N] [--note TEXT]
agent-board release --agent ID --resource KEY ...
agent-board reap --agent ID --resource KEY ...
agent-board title --title TEXT
agent-board model --authority ID --target ID --model NAME
agent-board kill --authority ID --target ID
agent-board roster
agent-board monitor [--silence-secs N] [--mention-secs N]
agent-board task --op create|claim|update|list|dag ...
agent-board overview --op set-goal|upsert-group|add-artifact|show ...
agent-board spawn --agent ID --harness NAME --prompt TEXT [--workspace inherit|share|branch] [--run true|false]
agent-board worktree --op kill --repo PATH --worktree PATH --branch NAME [--base REV] [--force]
agent-board status
agent-board graph
agent-board export
agent-board mcp [--board-db PATH]

Board actions accept --board-db PATH or HUNT_BOARD_DB instead of the nearest initialized board.
mcp starts only from --board-db PATH or HUNT_BOARD_DB.
Denied claims return exit code 2. Other errors return 1.
spawn prints a harness command and does not start one unless --run true. --run true starts only claude --print or codex exec. worktree kill refuses a dirty or unmerged worktree unless --force.";

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn init(no_add: bool) -> Result<()> {
    let manifest = Path::new("Cargo.toml").canonicalize()?;
    let metadata = Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .output()?;
    if !metadata.status.success() {
        return Err("cargo metadata failed; check the current Cargo.toml".into());
    }
    let data: serde_json::Value = serde_json::from_slice(&metadata.stdout)?;
    let package = data["packages"]
        .as_array()
        .and_then(|packages| {
            packages.iter().find(|p| {
                p["manifest_path"].as_str().is_some_and(|path| {
                    Path::new(path)
                        .canonicalize()
                        .is_ok_and(|candidate| candidate == manifest)
                })
            })
        })
        .ok_or("run init in a Cargo package, not a virtual workspace root")?;
    let has_board = package["dependencies"]
        .as_array()
        .ok_or("missing Cargo dependency list")?
        .iter()
        .any(|d| d["name"] == "agent-board" && d["kind"].is_null());
    let dir = Path::new(".agent-board");
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(dir) {
        Ok(()) => (),
        Err(e)
            if e.kind() == std::io::ErrorKind::AlreadyExists
                && dir.symlink_metadata()?.is_dir() => {}
        Err(e) => return Err(e.into()),
    }
    let ignore = dir.join(".gitignore");
    match fs::File::create_new(&ignore) {
        Ok(mut file) => {
            use std::io::Write;
            file.write_all(b"*\n")?;
        }
        Err(e)
            if e.kind() == std::io::ErrorKind::AlreadyExists
                && ignore.symlink_metadata()?.is_file()
                && fs::read_to_string(&ignore)?.trim_end_matches(['\r', '\n']) == "*" => {}
        Err(e) => {
            return Err(
                format!("cannot ensure .agent-board/.gitignore contains only '*': {e}").into(),
            )
        }
    }
    if !no_add
        && !has_board
        && !Command::new("cargo")
            .args(["add", "agent-board@0.2"])
            .status()?
            .success()
    {
        return Err("cargo add failed; retry init after resolving the Cargo error".into());
    }
    let path = dir.join("board.db");
    BoardStore::open(&path)?;
    println!("Board ready: {}", path.canonicalize()?.display());
    Ok(())
}

fn locate() -> Result<PathBuf> {
    if let Some(path) = env::var_os("HUNT_BOARD_DB").filter(|p| !p.is_empty()) {
        return Ok(path.into());
    }
    for root in env::current_dir()?.ancestors() {
        let path = root.join(".agent-board/board.db");
        if path.try_exists()? {
            return Ok(path);
        }
    }
    Err("no board found; run agent-board init or pass --board-db PATH".into())
}

fn resolve(db_path: Option<PathBuf>) -> Result<PathBuf> {
    match db_path {
        Some(path) => Ok(path),
        None => locate(),
    }
}

/// MCP does not search for a nearby board. The harness must pass the path.
fn mcp_board_path(db_path: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = db_path {
        return Ok(path);
    }
    if let Some(path) = env::var_os("HUNT_BOARD_DB").filter(|path| !path.is_empty()) {
        return Ok(path.into());
    }
    Err("mcp requires --board-db PATH or HUNT_BOARD_DB".into())
}

fn execute(path: &Path, command: agent_board::BoardCommand) -> Result<BoardReply> {
    Ok(BoardStore::open(path)?.execute(command)?)
}

fn finish(reply: BoardReply) -> Result<ExitCode> {
    println!("{}", serde_json::to_string(&reply)?);
    if matches!(reply, BoardReply::ClaimDenied { .. }) {
        Ok(ExitCode::from(2))
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

fn run() -> Result<ExitCode> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("init") => match &args[1..] {
            [] => init(false)?,
            [flag] if flag == "--no-add" => init(true)?,
            [flag] if flag == "--help" || flag == "-h" => println!("{HELP}"),
            _ => return Err("usage: agent-board init [--no-add]".into()),
        },
        Some("--version" | "-V") => println!("agent-board {}", env!("CARGO_PKG_VERSION")),
        None => println!("{HELP}"),
        _ => match parse(&args)? {
            Action::Help => println!("{HELP}"),
            Action::Setup => {
                let project = env::current_dir()?;
                let home = env::var_os("HOME")
                    .or_else(|| env::var_os("USERPROFILE"))
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("."));
                let request = setup::parse_setup(&args[1..], project, home)
                    .map_err(|error| -> Box<dyn Error> { error.to_string().into() })?;
                let report = setup::run(&request)?;
                for line in &report.lines {
                    println!("{line}");
                }
            }
            Action::Doctor => {
                let project = env::current_dir()?;
                let home = env::var_os("HOME")
                    .or_else(|| env::var_os("USERPROFILE"))
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("."));
                let binary = env::current_exe()?;
                let report = doctor::run(&binary, &project, &home);
                println!("{}", report.render());
                if !report.ok() {
                    return Ok(ExitCode::from(1));
                }
            }
            Action::Board { db_path, command } => {
                return finish(execute(&resolve(db_path)?, *command)?);
            }
            Action::Batch { db_path, commands } => {
                let path = resolve(db_path)?;
                let mut replies = Vec::with_capacity(commands.len());
                for command in commands {
                    replies.push(execute(&path, command)?);
                }
                println!("{}", serde_json::to_string(&replies)?);
            }
            Action::Wait { db_path, request } => {
                let result = wait::wait(&resolve(db_path)?, &request)?;
                println!("{}", serde_json::to_string(&result.reply)?);
            }
            Action::Spawn { request, run } => {
                let mut plan = runtime::plan_spawn(&request)?;
                if run {
                    runtime::execute_spawn(&plan, request.harness)?;
                    plan.ran = true;
                }
                println!(
                    "{}",
                    serde_json::json!({
                        "workspace": request.mode.as_str(),
                        "path": plan.workspace.path,
                        "branch": plan.workspace.branch,
                        "program": plan.launch.program,
                        "args": plan.launch.args,
                        "env": plan.launch.env,
                        "ran": plan.ran,
                    })
                );
            }
            Action::Mcp { db_path } => {
                let path = mcp_board_path(db_path)?;
                let stdin = std::io::stdin();
                let stdout = std::io::stdout();
                mcp::serve(&path, stdin.lock(), stdout.lock())?;
            }
            Action::KillWorktree {
                repo,
                worktree,
                branch,
                base,
                force,
            } => {
                runtime::kill_worktree(&repo, &worktree, &branch, &base, force)?;
                println!("{{\"removed\":true}}");
            }
        },
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    run().unwrap_or_else(|error| {
        eprintln!("agent-board: {error}");
        ExitCode::FAILURE
    })
}
