#![forbid(unsafe_code)]

use std::env;
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use hunt_mcp::McpServer;

struct LaunchOptions {
    db_path: Option<PathBuf>,
    board_path: Option<PathBuf>,
    fact_graph_path: Option<PathBuf>,
    show_help: bool,
}

fn parse_cli(args: &[String]) -> Result<LaunchOptions, String> {
    let mut db_path: Option<PathBuf> = None;
    let mut fact_graph_path: Option<PathBuf> = None;
    let mut board_path = None;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--stdio" => {}
            "--db" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --db".to_owned())?;
                db_path = Some(PathBuf::from(val));
                i += 1;
            }
            "--board-db" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --board-db".to_owned())?;
                board_path = Some(PathBuf::from(val));
                i += 1;
            }
            "--fact-graph" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --fact-graph".to_owned())?;
                fact_graph_path = Some(PathBuf::from(val));
                i += 1;
            }
            "-h" | "--help" => {
                return Ok(LaunchOptions {
                    db_path: None,
                    board_path: None,
                    fact_graph_path: None,
                    show_help: true,
                });
            }
            other => return Err(format!("unknown argument: {other}")),
        }
        i += 1;
    }

    Ok(LaunchOptions {
        db_path,
        board_path,
        fact_graph_path,
        show_help: false,
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let opts = match parse_cli(&args) {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("error: {err}");
            eprintln!("Usage: hunt-mcp [--stdio] [--db <path|:memory:>] [--fact-graph <path>] [--board-db <path>]");
            return ExitCode::from(1);
        }
    };

    if opts.show_help {
        println!("Usage: hunt-mcp [--stdio] [--db <path|:memory:>] [--fact-graph <path>] [--board-db <path>]");
        return ExitCode::SUCCESS;
    }

    let mut server = match McpServer::open_with_board(
        opts.db_path.as_deref(),
        opts.fact_graph_path.as_deref(),
        opts.board_path.as_deref(),
    ) {
        Ok(server) => server,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(1);
        }
    };

    let stdin = io::stdin();
    let stdout = io::stdout();
    if let Err(err) = server.serve_stdio(stdin.lock(), stdout.lock()) {
        eprintln!("error: {err}");
        return ExitCode::from(1);
    }

    ExitCode::SUCCESS
}
