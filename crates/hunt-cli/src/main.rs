#![forbid(unsafe_code)]

use std::env;
use std::process::ExitCode;

use hunt_cli::{execute, parse_args, CommandOutcome};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let command = match parse_args(&args) {
        Ok(cmd) => cmd,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(1);
        }
    };

    match execute(command) {
        Ok(CommandOutcome::Ok(output)) => {
            println!("{output}");
            ExitCode::SUCCESS
        }
        Ok(CommandOutcome::PolicyBlocked(message) | CommandOutcome::ClaimDenied(message)) => {
            println!("{message}");
            ExitCode::from(2)
        }
        Ok(CommandOutcome::Incomplete(output)) => {
            println!("{output}");
            ExitCode::from(3)
        }
        Err(
            hunt_cli::CliError::Csp { message }
            | hunt_cli::CliError::Pii { message }
            | hunt_cli::CliError::CiScope { message }
            | hunt_cli::CliError::WasmParity { message },
        ) => {
            // Gate lines were already written. A read failure still needs its text.
            if !message.is_empty() {
                eprintln!("{message}");
            }
            ExitCode::from(1)
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(1)
        }
    }
}
