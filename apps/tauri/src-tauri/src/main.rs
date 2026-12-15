#![forbid(unsafe_code)]

use std::env;
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use hunt_desktop::HuntDesktopHost;
use serde_json::json;

enum Mode {
    Help,
    Healthcheck,
    StdioIpc,
    Ui,
}

struct CliOptions {
    db_path: Option<PathBuf>,
    mode: Mode,
}

fn usage() -> &'static str {
    "Usage:
  hunt-desktop --db <path|:memory:> --stdio-ipc
  hunt-desktop [--db <path|:memory:>] --healthcheck
  hunt-desktop --db <path> --ui
"
}

fn parse_args(args: &[String]) -> Result<CliOptions, String> {
    let mut db_path: Option<PathBuf> = None;
    let mut mode = Mode::Help;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--db" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --db".to_owned())?;
                db_path = Some(PathBuf::from(val));
                i += 1;
            }
            "--stdio-ipc" => mode = Mode::StdioIpc,
            "--healthcheck" => mode = Mode::Healthcheck,
            "--ui" => mode = Mode::Ui,
            "-h" | "--help" => {
                return Ok(CliOptions {
                    db_path: None,
                    mode: Mode::Help,
                });
            }
            other => return Err(format!("unknown argument: {other}")),
        }
        i += 1;
    }

    Ok(CliOptions { db_path, mode })
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let opts = match parse_args(&args) {
        Ok(o) => o,
        Err(err) => {
            eprintln!("error: {err}\n{}", usage());
            return ExitCode::from(1);
        }
    };

    match opts.mode {
        Mode::Help => {
            print!("{}", usage());
            ExitCode::SUCCESS
        }
        Mode::Healthcheck => match HuntDesktopHost::open(opts.db_path.as_deref()) {
            Ok(host) => {
                let db_label = opts
                    .db_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| ":memory:".to_owned());
                let version = host.store().schema_version().unwrap_or(0);
                println!(
                    "{}",
                    json!({
                        "ok": true,
                        "host": "hunt-desktop",
                        "db": db_label,
                        "schema_version": version
                    })
                );
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::from(1)
            }
        },
        Mode::StdioIpc => {
            let mut host = match HuntDesktopHost::open(opts.db_path.as_deref()) {
                Ok(h) => h,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
            };
            let stdin = io::stdin();
            let stdout = io::stdout();
            if let Err(err) = host.serve_stdio_ipc(stdin.lock(), stdout.lock()) {
                eprintln!("error: {err}");
                return ExitCode::from(1);
            }
            ExitCode::SUCCESS
        }
        Mode::Ui => {
            #[cfg(feature = "webview")]
            {
                if let Err(err) = hunt_desktop::run_desktop_shell(opts.db_path) {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
                ExitCode::SUCCESS
            }
            #[cfg(not(feature = "webview"))]
            {
                let _ = opts;
                eprintln!(
                    "error: the embedded browser is built with `cargo build -p hunt-desktop --features webview`"
                );
                ExitCode::from(1)
            }
        }
    }
}
