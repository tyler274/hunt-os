#![forbid(unsafe_code)]

use agent_board::{
    format_iso8601_utc, project_narrator_view, render_narrator_html, AgentId, AgentState,
    BoardAgent, BoardCommand, BoardMessage, BoardReply, BoardStore, ChannelInfo, MessageKind, Task,
    TaskId, TaskStatus, Topic, ViewerSnapshot, MAIN_CHANNEL,
};
use agent_board_cli::{doctor, mcp, parse, runtime, setup, wait, Action};
use std::{
    collections::BTreeMap,
    env,
    error::Error,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

const HELP: &str = "agent-board init [--no-add]  Set up the current Cargo package
agent-board setup [--all | --target NAME ...] [--scope project|user] [--dry-run] [--yes]
agent-board doctor  Check the binary, the board, IDE registrations, and the shipped VS Code extension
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
agent-board monitor [--watch] [--interval-secs N] [--once] [--silence-secs N] [--mention-secs N]
agent-board task --op create|claim|update|list|dag ...
agent-board overview --op set-goal|set-plan|upsert-group|add-artifact|show|view|html ...
agent-board swarm --json (--watch SWARM_ID | --roster-only SWARM_ID ...) [--db PATH]
agent-board spawn --agent ID --harness NAME --prompt TEXT [--workspace inherit|share|branch] [--run true|false]
agent-board worktree --op kill --repo PATH --worktree PATH --branch NAME [--base REV] [--force]
agent-board status
agent-board graph
agent-board export
agent-board mcp [--board-db PATH]

Board actions accept --board-db PATH or HUNT_BOARD_DB instead of the nearest initialized board.
swarm also accepts --db PATH. It only reads the board.
mcp starts only from --board-db PATH or HUNT_BOARD_DB.
Denied claims return exit code 2. Other errors return 1.
spawn prints a harness command and does not start one unless --run true. --run true starts claude --print, codex exec, opencode run, gemini -p, agy -p, or hermes -z. orca stays plan-only because it has no documented one-shot argv. worktree kill refuses a dirty or unmerged worktree unless --force.";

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
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.symlink_metadata()?.is_dir() => {}
        Err(e) => return Err(e.into()),
    }
    let ignore = dir.join(".gitignore");
    match fs::File::create_new(&ignore) {
        Ok(mut file) => {
            use std::io::Write;
            file.write_all(b"*\n")?;
        }
        Err(e)
            if e.kind() == io::ErrorKind::AlreadyExists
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

fn execute(path: &Path, command: BoardCommand) -> Result<BoardReply> {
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
                let stdin = io::stdin();
                let stdout = io::stdout();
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
            Action::MonitorWatch {
                db_path,
                silence_secs,
                mention_secs,
                interval_secs,
                once,
            } => {
                let path = resolve(db_path)?;
                loop {
                    monitor_tick(&path, silence_secs, mention_secs)?;
                    if once {
                        break;
                    }
                    thread::sleep(Duration::from_secs(interval_secs));
                }
            }
            Action::NarratorView { db_path } => {
                let path = resolve(db_path)?;
                let store = BoardStore::open(&path)?;
                let BoardReply::Export {
                    agents,
                    stale_claims,
                    messages,
                    tasks,
                    overview,
                    head,
                    ..
                } = store.execute(BoardCommand::Export)?
                else {
                    return Err("export did not return the board".into());
                };
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_secs() as i64)
                    .unwrap_or(0);
                let view = project_narrator_view(
                    &overview,
                    &tasks,
                    &stale_claims,
                    &agents,
                    &messages,
                    head,
                    now,
                );
                println!("{}", serde_json::to_string(&view)?);
            }
            Action::NarratorHtml { db_path } => {
                let path = resolve(db_path)?;
                let store = BoardStore::open(&path)?;
                let BoardReply::Export {
                    agents,
                    stale_claims,
                    messages,
                    tasks,
                    overview,
                    head,
                    ..
                } = store.execute(BoardCommand::Export)?
                else {
                    return Err("export did not return the board".into());
                };
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_secs() as i64)
                    .unwrap_or(0);
                let view = project_narrator_view(
                    &overview,
                    &tasks,
                    &stale_claims,
                    &agents,
                    &messages,
                    head,
                    now,
                );
                print!("{}", render_narrator_html(&view));
            }
            Action::Swarm {
                db_path,
                watch,
                roster_only,
                swarm_ids,
            } => {
                let path = resolve(db_path)?;
                if !path.is_file() {
                    return Err(format!("board database does not exist: {}", path.display()).into());
                }
                if roster_only {
                    return swarm_roster(&path, &swarm_ids);
                }
                if watch {
                    let swarm_id = swarm_ids
                        .first()
                        .ok_or("swarm --watch requires exactly one swarm id")?;
                    return swarm_watch(&path, swarm_id);
                }
                return Err("swarm requires --watch or --roster-only".into());
            }
        },
    }
    Ok(ExitCode::SUCCESS)
}

fn monitor_tick(path: &Path, silence_secs: u32, mention_secs: u32) -> Result<()> {
    let store = BoardStore::open(path)?;
    let BoardReply::Status { agents, .. } = store.execute(BoardCommand::Status)? else {
        return Err("status did not return the roster".into());
    };
    let registered = agents
        .iter()
        .any(|agent| agent.agent.as_str() == "monitor" && agent.state != AgentState::Killed);
    if !registered {
        return Err("monitor agent is not registered".into());
    }
    let stall = store.execute(BoardCommand::CheckStall {
        silence_secs,
        mention_secs,
    })?;
    println!("{}", serde_json::to_string(&stall)?);
    let BoardReply::Export {
        agents,
        messages,
        tasks,
        ..
    } = store.execute(BoardCommand::Export)?
    else {
        return Err("export did not return the board".into());
    };
    let mut nudges = Vec::new();
    for task in &tasks {
        let Some(owner) = task.owner.as_ref() else {
            continue;
        };
        if owner.as_str() == "monitor" || task_finished(task.status) {
            continue;
        }
        let Some(agent) = agents.iter().find(|agent| agent.agent == *owner) else {
            continue;
        };
        if !matches!(agent.state, AgentState::Waiting | AgentState::Stopped) {
            continue;
        }
        if nudges
            .iter()
            .any(|(seen, _): &(AgentId, TaskId)| seen == owner)
        {
            continue;
        }
        if already_nudged(&messages, owner, &task.id) {
            continue;
        }
        nudges.push((owner.clone(), task.id.clone()));
    }
    nudges.sort_by(|left, right| left.0.as_str().cmp(right.0.as_str()));
    for (owner, task_id) in nudges {
        let status = tasks
            .iter()
            .find(|task| task.id == task_id)
            .map(|task: &Task| task.status.as_str())
            .unwrap_or("pending");
        store.execute(BoardCommand::Post {
            from: AgentId::parse("monitor")?,
            topic: Topic::parse("stall")?,
            body: format!(
                "@{} [stall] task {} is {status}",
                owner.as_str(),
                task_id.as_str()
            ),
            to: Some(owner),
            kind: MessageKind::Note,
            dedupe_key: None,
            channel: None,
        })?;
    }
    Ok(())
}

fn task_finished(status: TaskStatus) -> bool {
    matches!(
        status,
        TaskStatus::Done | TaskStatus::Failed | TaskStatus::Canceled
    )
}

/// Skip a repeat while the latest post about this member and task is still that nudge.
fn already_nudged(messages: &[BoardMessage], owner: &AgentId, task: &TaskId) -> bool {
    let mention = format!("@{}", owner.as_str());
    let prefix = format!("{mention} [stall]");
    for message in messages.iter().rev() {
        let addressed = message.to.as_ref() == Some(owner) || message.body.contains(&mention);
        if !addressed || !message.body.contains(task.as_str()) {
            continue;
        }
        return message.from.as_str() == "monitor" && message.body.starts_with(&prefix);
    }
    false
}

/// One board file is one swarm. Each requested id is echoed with this roster.
fn swarm_roster(path: &Path, swarm_ids: &[String]) -> Result<ExitCode> {
    let store = BoardStore::open(path)?;
    let snapshot = store.viewer_snapshot()?;
    let members = swarm_members(&snapshot);
    let title = snapshot.title.unwrap_or_default();
    let mut stdout = io::stdout().lock();
    for swarm_id in swarm_ids {
        writeln!(
            stdout,
            "{}",
            serde_json::to_string(&serde_json::json!({
                "swarm_id": swarm_id,
                "title": title,
                "members": members,
            }))?
        )?;
    }
    stdout.flush()?;
    Ok(ExitCode::SUCCESS)
}

/// Stream one NDJSON document per change until stdin reaches EOF.
fn swarm_watch(path: &Path, swarm_id: &str) -> Result<ExitCode> {
    let store = BoardStore::open(path)?;
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        let mut buf = [0u8; 256];
        loop {
            match io::Read::read(&mut stdin, &mut buf) {
                Ok(0) | Err(_) => {
                    flag.store(true, Ordering::SeqCst);
                    break;
                }
                Ok(_) => {}
            }
        }
    });

    let mut last_head = 0;
    let mut last_members = serde_json::Value::Null;
    let mut last_channels = serde_json::Value::Null;
    let mut first = true;
    let mut stdout = io::stdout().lock();
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let snapshot = store.viewer_snapshot()?;
        let head = snapshot.head.map(|seq| seq.get()).unwrap_or(0);
        let members = swarm_members(&snapshot);
        let channels = swarm_channels(&snapshot.channels);
        let changed =
            first || head != last_head || members != last_members || channels != last_channels;
        if changed {
            let since = if first { 0 } else { last_head };
            let messages = swarm_messages(&snapshot.messages, since);
            writeln!(
                stdout,
                "{}",
                serde_json::to_string(&serde_json::json!({
                    "version": 1,
                    "swarm_id": swarm_id,
                    "title": snapshot.title.unwrap_or_default(),
                    "head": head,
                    "since": since,
                    "members": members,
                    "messages": messages,
                    "channels": channels,
                }))?
            )?;
            stdout.flush()?;
            last_head = head;
            last_members = members;
            last_channels = channels;
            first = false;
        }
        if stop.load(Ordering::SeqCst) {
            break;
        }
        thread::sleep(Duration::from_millis(200));
    }
    Ok(ExitCode::SUCCESS)
}

fn swarm_members(snapshot: &ViewerSnapshot) -> serde_json::Value {
    let node_id = swarm_node_id();
    let head = snapshot.head.map(|seq| seq.get()).unwrap_or(0);
    let mut members = BTreeMap::new();
    for agent in &snapshot.agents {
        members.insert(
            agent.agent.as_str().to_owned(),
            swarm_member(agent, &node_id, head),
        );
    }
    serde_json::Value::Object(members.into_iter().collect())
}

fn swarm_member(agent: &BoardAgent, node_id: &str, head: i64) -> serde_json::Value {
    let last_read_seq = agent.last_read_seq.map(|seq| seq.get()).unwrap_or(0);
    let owner_kind = if agent.harness == "shell" || agent.role == "coordinator" {
        "HUMAN"
    } else {
        "AGENT"
    };
    let phase = match agent.state {
        AgentState::Active => "RUNNING",
        AgentState::Waiting => "WAITING",
        AgentState::Stopped => "STOPPED",
        AgentState::Killed => "KILLED",
    };
    let desired_state = match agent.state {
        AgentState::Active => "ACTIVE",
        AgentState::Waiting => "WAITING",
        AgentState::Stopped => "STOPPED",
        AgentState::Killed => "KILLED",
    };
    serde_json::json!({
        "node_id": node_id,
        "owner_kind": owner_kind,
        "owner_label": format!("{}@{node_id}", agent.agent.as_str())
            .chars()
            .take(32)
            .collect::<String>(),
        "updated_at": format_iso8601_utc(agent.last_seen),
        "phase": phase,
        "desired_state": desired_state,
        "conversation_id": "",
        "role": agent.role,
        "model": agent.model.clone().unwrap_or_default(),
        "wake_mode": "",
        "wait_since": 0,
        "last_read_seq": last_read_seq,
        "unread": (head - last_read_seq).max(0),
        "last_nudged_seq": 0,
        "last_park_blocked_seq": 0,
        "killed": agent.state == AgentState::Killed,
    })
}

fn swarm_channels(channels: &[ChannelInfo]) -> serde_json::Value {
    serde_json::Value::Array(
        channels
            .iter()
            .filter(|channel| channel.name != MAIN_CHANNEL)
            .map(|channel| {
                serde_json::json!({
                    "name": channel.name,
                    "topic": channel.topic,
                    "created_by": channel.created_by,
                    "archived": channel.archived,
                })
            })
            .collect(),
    )
}

fn swarm_messages(messages: &[BoardMessage], since: i64) -> serde_json::Value {
    serde_json::Value::Array(
        messages
            .iter()
            .filter(|message| message.seq.get() > since)
            .map(|message| {
                serde_json::json!({
                    "seq": message.seq.get(),
                    "agent": message.from.as_str(),
                    "text": message.body,
                    "time": format_iso8601_utc(message.created_at),
                    "channel": message.channel,
                })
            })
            .collect(),
    )
}

fn swarm_node_id() -> String {
    env::var("HOSTNAME")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| env::var("HOST").ok().filter(|value| !value.is_empty()))
        .unwrap_or_else(|| "local".into())
}

fn main() -> ExitCode {
    run().unwrap_or_else(|error| {
        eprintln!("agent-board: {error}");
        ExitCode::FAILURE
    })
}
