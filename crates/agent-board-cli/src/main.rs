#![forbid(unsafe_code)]

use agent_board::{BoardReply, BoardStore};
use agent_board_cli::{parse, Action};
use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

const HELP: &str = "agent-board init [--no-add]  Set up the current Cargo package
agent-board join --agent ID --harness NAME --role ROLE [--state active|waiting]
agent-board brief --agent ID --worker ID --role ROLE --body TEXT
agent-board post --from ID --topic NAME --body TEXT [--to ID] [--kind note|request | --reply-to SEQ] [--dedupe-key KEY]
agent-board read --agent ID [--topic NAME | --ack-through SEQ] [--limit N]
agent-board claim --agent ID --resource KEY ... [--ttl-secs N] [--note TEXT]
agent-board release --agent ID --resource KEY ...
agent-board reap --agent ID --resource KEY ...
agent-board status
agent-board graph
agent-board export

Board actions accept --board-db PATH or HUNT_BOARD_DB instead of the nearest initialized board.
Denied claims return exit code 2. Other errors return 1.";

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
            .args(["add", "agent-board@0.1"])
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
            Action::Board { db_path, command } => {
                let path = match db_path {
                    Some(path) => path,
                    None => locate()?,
                };
                let reply = BoardStore::open(path)?.execute(*command)?;
                println!("{}", serde_json::to_string(&reply)?);
                if matches!(reply, BoardReply::ClaimDenied { .. }) {
                    return Ok(ExitCode::from(2));
                }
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
