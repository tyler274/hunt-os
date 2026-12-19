#![forbid(unsafe_code)]

mod board;
pub mod ci_scope;
pub mod cred;
pub mod csp;
pub mod demo;
mod pii;
mod prep_guide;
pub mod receipt_report;
pub mod server;
pub mod studio;
pub mod sync_gmail;
mod wasm_host;
mod wasm_parity;
mod work_style;
mod worktree;

use std::collections::BTreeSet;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use std::time::Duration;

use hunt_ats::{
    check_ashby_readiness, discover_opportunities, inspect_pdf_file, verify_one_page_resume,
    AtsError, CandidateFacts, DiscoveryFilter, DiscoveryTarget, HttpTransport, ReadinessSummary,
    ReadinessTarget, ResumeVerificationError, UreqTransport, WatchlistScanOutcome,
    WatchlistScanner, WatchlistTarget, DEFAULT_ASHBY_REQUEST_INTERVAL,
};
use hunt_comms::render_interview_pack_markdown;
use hunt_domain::{
    ApplicationStatus, AtsPlatform, CalendarDate, CompanySlug, DomainError, OpportunityId,
    OpportunityKind,
};
use hunt_store::{
    campaign_today, AnswerStatus, SqliteStore, StoreError, TrackerLedgerFile,
    UpsertDiscoveredPosting, UpsertOutcome,
};
use thiserror::Error;

pub use demo::{
    export_demo_bundle, run_demo, seed_demo_store, start_demo_server, DemoExportSummary,
    DemoOptions, DemoSeedSummary, DEMO_CAP_COMPANY, DEMO_INTERVIEW_OPP_ID,
    DEMO_RECRUITER_LOCK_COMPANY, DEMO_VAULT_PASSPHRASE,
};
pub use receipt_report::{run_receipt_report, ReceiptReportOptions};
pub use server::{
    serve_blocking, start_local_server, DemoServerInfo, LocalServerConfig, LocalServerHandle,
    DEFAULT_SERVE_PORT,
};
pub use sync_gmail::{
    parse_messages_json, run_sync_gmail, SyncGmailOptions, SyncGmailSummary, DEFAULT_GMAIL_QUERY,
};

pub(crate) const DEFAULT_DAILY_GOAL: u16 = 100;
pub(crate) const DEFAULT_CAMPAIGN_NAME: &str = "Systems, GPU, AI Infra & Health-AI Job Search";
pub(crate) const DEFAULT_UPDATED_AT: &str = "2026-12-14T23:59:00Z";

/// Typed CLI parsing and execution errors.
#[derive(Debug, Error)]
pub enum CliError {
    #[error("invalid arguments: {0}")]
    InvalidArgs(String),
    /// `check-ui-csp` already wrote each violation. `main` prints `message` as-is.
    #[error("{message}")]
    Csp { message: String },
    /// `check-pii` already wrote each finding. `main` prints `message` as-is.
    #[error("{message}")]
    Pii { message: String },
    /// `ci-scope` writes the exact failure line. `main` prints `message` as-is.
    #[error("{message}")]
    CiScope { message: String },
    /// `check-wasm-parity` already wrote each mismatch. `main` prints `message` as-is.
    #[error("{message}")]
    WasmParity { message: String },
    #[error("board argument error: {0}")]
    Board(#[from] agent_board::BoardError),
    #[error(transparent)]
    BoardStore(#[from] agent_board::StoreError),
    #[error("failed to serialize board reply: {0}")]
    BoardJson(#[from] serde_json::Error),
    #[error("failed to read file {path}: {source}")]
    ReadFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Gmail JSON: {0}")]
    Gmail(#[from] hunt_comms::GmailParseError),
    #[error("invalid tracker ledger {path}: {source}")]
    ReceiptLedger {
        path: PathBuf,
        #[source]
        source: StoreError,
    },
    #[error("failed to encode receipt report JSON: {0}")]
    EncodeReceiptReport(#[source] serde_json::Error),
    #[error("domain validation error: {0}")]
    Domain(#[from] DomainError),
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("ATS discovery error: {0}")]
    Ats(#[from] AtsError),
    #[error("resume verification failed: {0}")]
    ResumeVerification(#[from] ResumeVerificationError),
    #[error("resume studio: {0}")]
    Studio(#[from] studio::StudioError),
    #[error("invalid tracker ledger {path}: {source}")]
    Ledger {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("invalid candidate profile {path}: {source}")]
    Profile {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("failed to encode report JSON: {0}")]
    EncodeReport(#[source] serde_json::Error),
    #[error("credential: {0}")]
    Credential(#[from] hunt_credentials::CredentialError),
    #[error("invalid credential argument: {0}")]
    CredentialId(#[from] hunt_domain::CredentialIdError),
}

/// Action for the `hunt migrate` CLI subcommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrateAction {
    Up,
    Status,
}

/// Action for the `hunt watchlist` CLI subcommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchlistAction {
    Sync,
    Scan { limit: usize },
}

/// Shape of a fundraising import file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FundraisingImportFormat {
    /// `schema_version` 1 firm import.
    Firms,
    /// Researched investor brief, mapped onto the firm import.
    Brief,
}

/// Parsed CLI subcommand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Board {
        db_path: PathBuf,
        command: Box<agent_board::BoardCommand>,
    },
    /// Claim a linked git worktree, run a command confined to it, or remove it.
    BoardWorktree(worktree::WorktreeAction),
    Import {
        json_path: PathBuf,
        db_path: PathBuf,
    },
    FundraisingImport {
        json_path: PathBuf,
        db_path: PathBuf,
        format: FundraisingImportFormat,
    },
    Stats {
        db_path: PathBuf,
        daily_goal: u16,
        campaign_name: String,
        today: Option<CalendarDate>,
    },
    CheckPolicy {
        db_path: PathBuf,
        company: CompanySlug,
        opportunity: OpportunityId,
    },
    Contracts {
        db_path: PathBuf,
    },
    PublishPages {
        db_path: PathBuf,
        out_dir: PathBuf,
        ui_dir: Option<PathBuf>,
        encrypt_passphrase_env: Option<String>,
        daily_goal: u16,
        campaign_name: String,
        updated_at: String,
    },
    CompileResume {
        source: PathBuf,
        output: PathBuf,
    },
    TailorResume {
        source: PathBuf,
        jd: PathBuf,
    },
    VerifyResume {
        pdf_path: PathBuf,
    },
    Discover {
        target: DiscoveryTarget,
        filter: DiscoveryFilter,
        db_path: Option<PathBuf>,
    },
    Threads {
        db_path: PathBuf,
    },
    Prep {
        db_path: PathBuf,
        opportunity: OpportunityId,
    },
    SyncGmail(SyncGmailOptions),
    ReceiptReport(ReceiptReportOptions),
    Serve(LocalServerConfig),
    /// Checks one built dashboard HTML file against the Leptos shell CSP.
    CheckUiCsp {
        html_path: PathBuf,
    },
    /// Scans the git checkout for personal contact details and token prefixes.
    CheckPii {
        root: PathBuf,
    },
    /// Selects CI DAG jobs or verifies that the selected jobs passed.
    CiScope(ci_scope::CiScopeAction),
    /// Compares the demo ledger fixture with the native golden the WASM bundle must match.
    CheckWasmParity(wasm_parity::WasmParityOptions),
    Demo(DemoOptions),
    Migrate {
        db_path: PathBuf,
        action: MigrateAction,
    },
    Watchlist {
        db_path: PathBuf,
        action: WatchlistAction,
    },
    AshbyReadiness(AshbyReadinessOptions),
    Cred(cred::CredOptions),
    Help,
}

/// Which tracker rows `hunt ashby-readiness` checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AshbySelection {
    /// Exactly these tracker IDs, in order, whatever their status.
    Ids(Vec<String>),
    /// Every Ashby row whose status is in this set.
    Statuses(BTreeSet<ApplicationStatus>),
}

/// Options for `hunt ashby-readiness`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AshbyReadinessOptions {
    pub ledger_path: PathBuf,
    pub selection: AshbySelection,
    pub interval: Duration,
    /// Store whose verified answers and sibling profile say which questions are answerable.
    /// Without it, every question that needs a candidate fact is `needs_human`.
    pub db_path: Option<PathBuf>,
}

/// Outcome of executing a CLI command, mapping cleanly to shell exit codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandOutcome {
    /// Successful execution (`exit 0`).
    Ok(String),
    /// Submission blocked by a domain policy (`exit 2`).
    PolicyBlocked(String),
    /// Board resources held by another agent (`exit 2`).
    ClaimDenied(String),
    /// Output is complete but some checks failed and need a retry (`exit 3`).
    Incomplete(String),
}

pub fn usage_text() -> &'static str {
    "Usage:
  hunt import <json_path> --db <db_path>
  hunt fundraising import <json_path> --db <db_path> [--brief]
  hunt stats --db <db_path> [--daily-goal <N>] [--campaign-name <NAME>] [--today <YYYY-MM-DD>]
  hunt check-policy --db <db_path> --company <slug> --opportunity <id>
  hunt contracts --db <db_path>
  hunt publish-pages --db <db_path> --out <dir> [--ui-dir <apps/ui/static>] [--encrypt-passphrase-env <ENV_VAR>] [--daily-goal <N>] [--campaign-name <NAME>] [--updated-at <ISO>]
  hunt resume compile <source.tex> <new.pdf>
  hunt resume tailor <source.tex> <jd.txt>  (prints LaTeX to stdout)
  hunt verify-resume <pdf_path>
  hunt discover --ats <greenhouse|ashby|lever|smartrecruiters|workday|usajobs> --board <slug> [--query <kw>] [--location <loc>...] [--exclude-req <id>...] [--verify-liveness] [--db <db_path>] [--limit <N>]
  hunt threads --db <db_path>
  hunt prep --db <db_path> --opportunity <id>
  hunt sync-gmail --db <db_path> [--account <acct>]... [--query <q>] [--dry-run] [--input-json <fixture_path>]
  hunt receipt-report --ledger <applications.json> --input-json <gmail.json> --account <acct> [--day <YYYY-MM-DD>] [--json]
  hunt serve --db <db_path> [--ui-dir <apps/ui/static>] [--port <8787>]
  hunt check-ui-csp <index.html>
  hunt check-pii [<root>]
  hunt check-wasm-parity [<root>] [--bench]
  hunt ci-scope <select|result>
  hunt demo [--port <8787>] [--ui-dir <apps/ui/static>] [--db <db_path>] [--export-only <out_dir>]
  hunt migrate [--db <db_path>] [up|status]
  hunt watchlist <sync|scan> --db <db_path> [--limit <20>]
  hunt board join --agent ID --harness NAME --role ROLE [--state active|waiting]
  hunt board brief --agent ID --worker ID --role ROLE --body TEXT
  hunt board post --from ID --topic TOPIC [--to ID] [--kind note|request | --reply-to SEQ] --body TEXT [--dedupe-key KEY] [--channel NAME]
  hunt board read --agent ID [--topic TOPIC | --ack-through SEQ] [--limit N] [--channel NAME|*]
  hunt board channel --agent ID --op create|subscribe|unsubscribe|list|archive [--channel NAME] [--topic TEXT] [--member ID]
  hunt board claim --agent ID --resource KEY [--resource KEY ...] [--ttl-secs N] [--note TEXT]
  hunt board release --agent ID --resource KEY [--resource KEY ...]
  hunt board reap --agent ID --resource KEY [--resource KEY ...]
  hunt board status
  hunt board graph
  hunt board export
  hunt board worktree add --agent ID --path WORKTREE [--ttl-secs N]
  hunt board worktree run --agent ID --path WORKTREE -- COMMAND [ARG ...]
  hunt board worktree remove --agent ID --path WORKTREE
  All board actions accept [--board-db PATH] (default: HUNT_BOARD_DB or ~/.hunt-os/board.db).
  Board replies are JSON; a denied claim exits 2.
  hunt ashby-readiness --ledger <applications.json> [--db <db_path>] [--id <tracker_id>...] [--status <status>...] [--interval-secs <3>]
  hunt cred status
  hunt cred get --site <domain> [--reveal]
  hunt cred create --site <domain> --username <email> --operator-approved
  hunt cred audit [--site <domain>] [--limit <50>]
  Cred actions accept [--db <db_path>] [--agent <id>] (default: HUNT_AGENT_ID or hunt-cli).
  The operator unlocks the vault: umask 077; bw unlock --raw > ~/.config/bw-session
  Without --reveal, get prints the username and whether a password exists; with --reveal it
  prints only the password, to stdout. Every get and create is written to the credential audit log.
"
}

fn next_flag_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, CliError> {
    let Some(val) = args.get(*index + 1) else {
        return Err(CliError::InvalidArgs(format!(
            "missing value for flag {flag}"
        )));
    };
    *index += 1;
    Ok(val.clone())
}

fn parse_u16_flag(raw: &str, flag: &str) -> Result<u16, CliError> {
    raw.parse::<u16>()
        .map_err(|err| CliError::InvalidArgs(format!("invalid {flag} value {raw:?}: {err}")))
}

fn parse_usize_flag(raw: &str, flag: &str) -> Result<usize, CliError> {
    let value = raw
        .parse::<usize>()
        .map_err(|err| CliError::InvalidArgs(format!("invalid {flag} value {raw:?}: {err}")))?;
    if value == 0 {
        return Err(CliError::InvalidArgs(format!("{flag} must be at least 1")));
    }
    Ok(value)
}

/// Parses command-line arguments (excluding `argv[0]`) into a typed `Command`.
pub fn parse_args(args: &[String]) -> Result<Command, CliError> {
    let Some(subcmd) = args.first().map(String::as_str) else {
        return Ok(Command::Help);
    };
    if matches!(subcmd, "-h" | "--help" | "help") {
        return Ok(Command::Help);
    }

    let rest = &args[1..];
    match subcmd {
        "board" => board::parse(rest),
        "import" => parse_import(rest),
        "fundraising" => match rest.split_first() {
            Some((action, args)) if action == "import" => parse_fundraising_import(args),
            _ => Err(CliError::InvalidArgs(
                "expected fundraising import <json_path> --db <db_path> [--brief]".into(),
            )),
        },
        "stats" => parse_stats(rest),
        "check-policy" => parse_check_policy(rest),
        "contracts" => parse_contracts(rest),
        "publish-pages" => parse_publish_pages(rest),
        "resume" => match rest {
            [action, source, output] if action == "compile" => Ok(Command::CompileResume { source: source.into(), output: output.into() }),
            [action, source, jd] if action == "tailor" => Ok(Command::TailorResume { source: source.into(), jd: jd.into() }),
            _ => Err(CliError::InvalidArgs("expected resume compile <source.tex> <new.pdf> or resume tailor <source.tex> <jd.txt>".into())),
        },
        "verify-resume" => parse_verify_resume(rest),
        "discover" => parse_discover(rest),
        "threads" => parse_threads(rest),
        "prep" => parse_prep(rest),
        "sync-gmail" => parse_sync_gmail(rest),
        "receipt-report" => receipt_report::parse_receipt_report(rest),
        "serve" => parse_serve(rest),
        "check-ui-csp" => parse_check_ui_csp(rest),
        "check-pii" => parse_check_pii(rest),
        "check-wasm-parity" => parse_check_wasm_parity(rest),
        "ci-scope" => parse_ci_scope(rest),
        "demo" => parse_demo(rest),
        "migrate" => parse_migrate(rest),
        "watchlist" => parse_watchlist(rest),
        "ashby-readiness" => parse_ashby_readiness(rest),
        "cred" => cred::parse(rest),
        other => Err(CliError::InvalidArgs(format!(
            "unknown subcommand {other:?}\n{}",
            usage_text()
        ))),
    }
}

fn parse_import(args: &[String]) -> Result<Command, CliError> {
    let mut json_path: Option<PathBuf> = None;
    let mut db_path: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => db_path = Some(PathBuf::from(next_flag_value(args, &mut i, "--db")?)),
            "-h" | "--help" => return Ok(Command::Help),
            flag if flag.starts_with('-') => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown flag for import: {flag}"
                )));
            }
            positional => {
                if json_path.is_some() {
                    return Err(CliError::InvalidArgs(format!(
                        "unexpected extra positional argument: {positional}"
                    )));
                }
                json_path = Some(PathBuf::from(positional));
            }
        }
        i += 1;
    }

    let json_path =
        json_path.ok_or_else(|| CliError::InvalidArgs("import requires <json_path>".to_owned()))?;
    let db_path = db_path
        .ok_or_else(|| CliError::InvalidArgs("import requires --db <db_path>".to_owned()))?;

    Ok(Command::Import { json_path, db_path })
}

fn parse_fundraising_import(args: &[String]) -> Result<Command, CliError> {
    let mut json_path: Option<PathBuf> = None;
    let mut db_path: Option<PathBuf> = None;
    let mut format = FundraisingImportFormat::Firms;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => db_path = Some(PathBuf::from(next_flag_value(args, &mut i, "--db")?)),
            "--brief" => format = FundraisingImportFormat::Brief,
            "-h" | "--help" => return Ok(Command::Help),
            flag if flag.starts_with('-') => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown flag for fundraising import: {flag}"
                )));
            }
            positional if json_path.is_none() => json_path = Some(PathBuf::from(positional)),
            positional => {
                return Err(CliError::InvalidArgs(format!(
                    "unexpected extra positional argument: {positional}"
                )));
            }
        }
        i += 1;
    }
    let json_path = json_path.ok_or_else(|| {
        CliError::InvalidArgs("fundraising import requires <json_path>".to_owned())
    })?;
    let db_path = db_path.ok_or_else(|| {
        CliError::InvalidArgs("fundraising import requires --db <db_path>".to_owned())
    })?;
    Ok(Command::FundraisingImport {
        json_path,
        db_path,
        format,
    })
}

fn parse_stats(args: &[String]) -> Result<Command, CliError> {
    let mut db_path: Option<PathBuf> = None;
    let mut daily_goal = DEFAULT_DAILY_GOAL;
    let mut campaign_name = DEFAULT_CAMPAIGN_NAME.to_owned();
    let mut today = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => db_path = Some(PathBuf::from(next_flag_value(args, &mut i, "--db")?)),
            "--daily-goal" => {
                let raw = next_flag_value(args, &mut i, "--daily-goal")?;
                daily_goal = parse_u16_flag(&raw, "--daily-goal")?;
            }
            "--campaign-name" => {
                campaign_name = next_flag_value(args, &mut i, "--campaign-name")?;
            }
            "--today" => {
                let raw = next_flag_value(args, &mut i, "--today")?;
                today = Some(CalendarDate::parse(&raw)?);
            }
            "-h" | "--help" => return Ok(Command::Help),
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown argument for stats: {other}"
                )));
            }
        }
        i += 1;
    }

    let db_path =
        db_path.ok_or_else(|| CliError::InvalidArgs("stats requires --db <db_path>".to_owned()))?;
    Ok(Command::Stats {
        db_path,
        daily_goal,
        campaign_name,
        today,
    })
}

fn parse_check_policy(args: &[String]) -> Result<Command, CliError> {
    let mut db_path: Option<PathBuf> = None;
    let mut company_raw: Option<String> = None;
    let mut opportunity_raw: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => db_path = Some(PathBuf::from(next_flag_value(args, &mut i, "--db")?)),
            "--company" => company_raw = Some(next_flag_value(args, &mut i, "--company")?),
            "--opportunity" => {
                opportunity_raw = Some(next_flag_value(args, &mut i, "--opportunity")?);
            }
            "-h" | "--help" => return Ok(Command::Help),
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown argument for check-policy: {other}"
                )));
            }
        }
        i += 1;
    }

    let db_path = db_path
        .ok_or_else(|| CliError::InvalidArgs("check-policy requires --db <db_path>".to_owned()))?;
    let company = CompanySlug::parse(company_raw.ok_or_else(|| {
        CliError::InvalidArgs("check-policy requires --company <slug>".to_owned())
    })?)?;
    let opportunity = OpportunityId::parse(opportunity_raw.ok_or_else(|| {
        CliError::InvalidArgs("check-policy requires --opportunity <id>".to_owned())
    })?)?;

    Ok(Command::CheckPolicy {
        db_path,
        company,
        opportunity,
    })
}

fn parse_contracts(args: &[String]) -> Result<Command, CliError> {
    let mut db_path: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => db_path = Some(PathBuf::from(next_flag_value(args, &mut i, "--db")?)),
            "-h" | "--help" => return Ok(Command::Help),
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown argument for contracts: {other}"
                )));
            }
        }
        i += 1;
    }

    let db_path = db_path
        .ok_or_else(|| CliError::InvalidArgs("contracts requires --db <db_path>".to_owned()))?;
    Ok(Command::Contracts { db_path })
}

fn parse_publish_pages(args: &[String]) -> Result<Command, CliError> {
    let mut db_path: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut ui_dir: Option<PathBuf> = None;
    let mut encrypt_passphrase_env: Option<String> = None;
    let mut daily_goal = DEFAULT_DAILY_GOAL;
    let mut campaign_name = DEFAULT_CAMPAIGN_NAME.to_owned();
    let mut updated_at = DEFAULT_UPDATED_AT.to_owned();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => db_path = Some(PathBuf::from(next_flag_value(args, &mut i, "--db")?)),
            "--out" => out_dir = Some(PathBuf::from(next_flag_value(args, &mut i, "--out")?)),
            "--ui-dir" => {
                ui_dir = Some(PathBuf::from(next_flag_value(args, &mut i, "--ui-dir")?));
            }
            "--encrypt-passphrase-env" => {
                let var = next_flag_value(args, &mut i, "--encrypt-passphrase-env")?;
                if var.trim().is_empty() {
                    return Err(CliError::InvalidArgs(
                        "--encrypt-passphrase-env must name a non-empty environment variable"
                            .to_owned(),
                    ));
                }
                encrypt_passphrase_env = Some(var.trim().to_owned());
            }
            "--daily-goal" => {
                let raw = next_flag_value(args, &mut i, "--daily-goal")?;
                daily_goal = parse_u16_flag(&raw, "--daily-goal")?;
            }
            "--campaign-name" => {
                campaign_name = next_flag_value(args, &mut i, "--campaign-name")?;
            }
            "--updated-at" => {
                updated_at = next_flag_value(args, &mut i, "--updated-at")?;
            }
            "-h" | "--help" => return Ok(Command::Help),
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown argument for publish-pages: {other}"
                )));
            }
        }
        i += 1;
    }

    let db_path = db_path
        .ok_or_else(|| CliError::InvalidArgs("publish-pages requires --db <db_path>".to_owned()))?;
    let out_dir = out_dir
        .ok_or_else(|| CliError::InvalidArgs("publish-pages requires --out <dir>".to_owned()))?;

    Ok(Command::PublishPages {
        db_path,
        out_dir,
        ui_dir,
        encrypt_passphrase_env,
        daily_goal,
        campaign_name,
        updated_at,
    })
}

fn parse_ashby_readiness(args: &[String]) -> Result<Command, CliError> {
    let mut ledger_path: Option<PathBuf> = None;
    let mut db_path: Option<PathBuf> = None;
    let mut ids = Vec::new();
    let mut statuses = BTreeSet::new();
    let mut interval = DEFAULT_ASHBY_REQUEST_INTERVAL;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--ledger" => ledger_path = Some(next_flag_value(args, &mut i, "--ledger")?.into()),
            "--db" => db_path = Some(next_flag_value(args, &mut i, "--db")?.into()),
            "--id" => ids.push(next_flag_value(args, &mut i, "--id")?),
            "--status" => {
                let raw = next_flag_value(args, &mut i, "--status")?;
                statuses.insert(ApplicationStatus::parse_tracker_str(&raw)?);
            }
            "--interval-secs" => {
                let raw = next_flag_value(args, &mut i, "--interval-secs")?;
                interval = Duration::from_secs(u64::from(parse_u16_flag(&raw, "--interval-secs")?));
            }
            "-h" | "--help" => return Ok(Command::Help),
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown argument for ashby-readiness: {other}"
                )));
            }
        }
        i += 1;
    }
    let ledger_path = ledger_path.ok_or_else(|| {
        CliError::InvalidArgs("ashby-readiness requires --ledger <applications.json>".to_owned())
    })?;
    let selection = match (ids.is_empty(), statuses.is_empty()) {
        (false, false) => {
            return Err(CliError::InvalidArgs(
                "ashby-readiness takes --id or --status, not both".to_owned(),
            ));
        }
        (false, true) => AshbySelection::Ids(ids),
        (true, false) => AshbySelection::Statuses(statuses),
        (true, true) => AshbySelection::Statuses(BTreeSet::from([
            ApplicationStatus::Queued,
            ApplicationStatus::ReadyToSubmit,
        ])),
    };
    Ok(Command::AshbyReadiness(AshbyReadinessOptions {
        ledger_path,
        selection,
        interval,
        db_path,
    }))
}

/// Reads which question kinds the candidate can answer, opening the store read-only.
fn load_candidate_facts(db_path: Option<&Path>) -> Result<CandidateFacts, CliError> {
    let Some(db_path) = db_path else {
        return Ok(CandidateFacts::default());
    };
    let store = SqliteStore::open_read_only(db_path)?;
    let (verified, _) = store.list_candidate_answers(None, Some(AnswerStatus::Verified))?;
    let profile_path = server::resolve_apply_profile_path(db_path);
    let linkedin_url = match fs::read_to_string(&profile_path) {
        Ok(raw) => serde_json::from_str::<serde_json::Value>(&raw)
            .map_err(|source| CliError::Profile {
                path: profile_path.clone(),
                source,
            })?
            .get("linkedin_url")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(source) => {
            return Err(CliError::ReadFile {
                path: profile_path,
                source,
            })
        }
    };
    Ok(CandidateFacts::from_sources(
        verified.iter().map(|a| a.question_pattern.as_str()),
        linkedin_url.as_deref(),
    ))
}

/// Resolves the selected Ashby rows of a tracker ledger into readiness targets.
fn select_ashby_targets(
    ledger: &TrackerLedgerFile,
    selection: &AshbySelection,
) -> Result<Vec<ReadinessTarget>, CliError> {
    let is_ashby = |ats: &str| matches!(AtsPlatform::parse(ats), Ok(AtsPlatform::Ashby));
    let to_target = |row: &hunt_store::TrackerApplicationRow| ReadinessTarget {
        tracker_id: row.id.clone(),
        company: row.company.clone(),
        tracker_role: row.role.clone(),
        tracker_status: row.status.clone(),
        url: row.url.clone(),
    };
    match selection {
        AshbySelection::Ids(ids) => ids
            .iter()
            .map(|id| {
                let row = ledger
                    .applications
                    .iter()
                    .find(|row| &row.id == id)
                    .ok_or_else(|| CliError::InvalidArgs(format!("tracker id {id:?} not found")))?;
                if !is_ashby(&row.ats) {
                    return Err(CliError::InvalidArgs(format!(
                        "tracker id {id:?} uses ATS {:?}, not Ashby",
                        row.ats
                    )));
                }
                Ok(to_target(row))
            })
            .collect(),
        AshbySelection::Statuses(statuses) => Ok(ledger
            .applications
            .iter()
            .filter(|row| is_ashby(&row.ats))
            .filter(|row| {
                ApplicationStatus::parse_tracker_str(&row.status)
                    .is_ok_and(|status| statuses.contains(&status))
            })
            .map(to_target)
            .collect()),
    }
}

fn parse_verify_resume(args: &[String]) -> Result<Command, CliError> {
    let mut pdf_path: Option<PathBuf> = None;
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            flag if flag.starts_with('-') => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown flag for verify-resume: {flag}"
                )));
            }
            positional => {
                if pdf_path.is_some() {
                    return Err(CliError::InvalidArgs(format!(
                        "unexpected extra positional argument: {positional}"
                    )));
                }
                pdf_path = Some(PathBuf::from(positional));
            }
        }
    }

    let pdf_path = pdf_path
        .ok_or_else(|| CliError::InvalidArgs("verify-resume requires <pdf_path>".to_owned()))?;
    Ok(Command::VerifyResume { pdf_path })
}

fn parse_discover(args: &[String]) -> Result<Command, CliError> {
    let mut ats_raw: Option<String> = None;
    let mut board_raw: Option<String> = None;
    let mut query: Option<String> = None;
    let mut locations: Vec<String> = Vec::new();
    let mut excluded_req_ids: BTreeSet<String> = BTreeSet::new();
    let mut db_path: Option<PathBuf> = None;
    let mut limit: Option<usize> = None;
    let mut remote_only = false;
    let mut verify_liveness = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--ats" => ats_raw = Some(next_flag_value(args, &mut i, "--ats")?),
            "--board" => board_raw = Some(next_flag_value(args, &mut i, "--board")?),
            "--query" => query = Some(next_flag_value(args, &mut i, "--query")?),
            "--location" => locations.push(next_flag_value(args, &mut i, "--location")?),
            "--exclude-req" => {
                let raw = next_flag_value(args, &mut i, "--exclude-req")?;
                for item in raw.split(',') {
                    let trimmed = item.trim();
                    if !trimmed.is_empty() {
                        excluded_req_ids.insert(trimmed.to_owned());
                    }
                }
            }
            "--db" => db_path = Some(PathBuf::from(next_flag_value(args, &mut i, "--db")?)),
            "--limit" => {
                let raw = next_flag_value(args, &mut i, "--limit")?;
                limit = Some(parse_usize_flag(&raw, "--limit")?);
            }
            "--remote-only" => remote_only = true,
            "--verify-liveness" => verify_liveness = true,
            "-h" | "--help" => return Ok(Command::Help),
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown argument for discover: {other}"
                )));
            }
        }
        i += 1;
    }

    let ats = ats_raw
        .ok_or_else(|| {
            CliError::InvalidArgs(
                "discover requires --ats <greenhouse|ashby|lever|smartrecruiters|workday|usajobs>"
                    .to_owned(),
            )
        })?
        .trim()
        .to_ascii_lowercase();

    let api_limit = limit.unwrap_or(20).min(100) as u16;
    let target = match ats.as_str() {
        "greenhouse" => {
            let board = require_board(board_raw, "greenhouse")?;
            DiscoveryTarget::Greenhouse { board }
        }
        "ashby" => {
            let board = require_board(board_raw, "ashby")?;
            DiscoveryTarget::Ashby { board }
        }
        "lever" => {
            let board = require_board(board_raw, "lever")?;
            DiscoveryTarget::Lever { board }
        }
        "smartrecruiters" => {
            let board = require_board(board_raw, "smartrecruiters")?;
            DiscoveryTarget::SmartRecruiters {
                board,
                query: query.clone(),
                limit: api_limit,
                offset: 0,
            }
        }
        "workday" => {
            let board = require_board(board_raw, "workday")?;
            DiscoveryTarget::parse_workday_board(
                &board,
                query.clone().unwrap_or_default(),
                api_limit,
            )?
        }
        "usajobs" => {
            let q = query
                .clone()
                .or(board_raw)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    CliError::InvalidArgs("discover --ats usajobs requires --query <kw>".to_owned())
                })?;
            DiscoveryTarget::Usajobs {
                query: q,
                location: locations.first().cloned(),
                results_per_page: api_limit,
            }
        }
        other => {
            return Err(CliError::InvalidArgs(format!(
                "unsupported --ats provider {other:?}; expected greenhouse, ashby, lever, smartrecruiters, workday, or usajobs"
            )));
        }
    };

    let filter = DiscoveryFilter {
        query,
        locations,
        remote_only,
        excluded_req_ids,
        limit,
        verify_liveness,
        ..DiscoveryFilter::default()
    };

    Ok(Command::Discover {
        target,
        filter,
        db_path,
    })
}

fn require_board(board: Option<String>, ats: &str) -> Result<String, CliError> {
    board
        .map(|b| b.trim().to_owned())
        .filter(|b| !b.is_empty())
        .ok_or_else(|| {
            CliError::InvalidArgs(format!("discover --ats {ats} requires --board <slug>"))
        })
}

fn parse_threads(args: &[String]) -> Result<Command, CliError> {
    let mut db_path: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => db_path = Some(PathBuf::from(next_flag_value(args, &mut i, "--db")?)),
            "-h" | "--help" => return Ok(Command::Help),
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown argument for threads: {other}"
                )));
            }
        }
        i += 1;
    }
    let db_path = db_path
        .ok_or_else(|| CliError::InvalidArgs("threads requires --db <db_path>".to_owned()))?;
    Ok(Command::Threads { db_path })
}

fn parse_prep(args: &[String]) -> Result<Command, CliError> {
    let mut db_path: Option<PathBuf> = None;
    let mut opp_raw: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => db_path = Some(PathBuf::from(next_flag_value(args, &mut i, "--db")?)),
            "--opportunity" => {
                opp_raw = Some(next_flag_value(args, &mut i, "--opportunity")?);
            }
            "-h" | "--help" => return Ok(Command::Help),
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown argument for prep: {other}"
                )));
            }
        }
        i += 1;
    }
    let db_path =
        db_path.ok_or_else(|| CliError::InvalidArgs("prep requires --db <db_path>".to_owned()))?;
    let opportunity =
        OpportunityId::parse(opp_raw.ok_or_else(|| {
            CliError::InvalidArgs("prep requires --opportunity <id>".to_owned())
        })?)?;
    Ok(Command::Prep {
        db_path,
        opportunity,
    })
}

fn parse_sync_gmail(args: &[String]) -> Result<Command, CliError> {
    let mut db_path: Option<PathBuf> = None;
    let mut accounts = Vec::new();
    let mut query = DEFAULT_GMAIL_QUERY.to_owned();
    let mut dry_run = false;
    let mut input_json: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => db_path = Some(PathBuf::from(next_flag_value(args, &mut i, "--db")?)),
            "--account" => {
                let raw = next_flag_value(args, &mut i, "--account")?;
                for acct in raw.split(',').map(str::trim).filter(|a| !a.is_empty()) {
                    accounts.push(hunt_comms::GmailAccount::parse(acct)?);
                }
            }
            "--query" => query = next_flag_value(args, &mut i, "--query")?,
            "--dry-run" => dry_run = true,
            "--input-json" => {
                input_json = Some(PathBuf::from(next_flag_value(
                    args,
                    &mut i,
                    "--input-json",
                )?));
            }
            "-h" | "--help" => return Ok(Command::Help),
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown argument for sync-gmail: {other}"
                )));
            }
        }
        i += 1;
    }

    let db_path = db_path
        .ok_or_else(|| CliError::InvalidArgs("sync-gmail requires --db <db_path>".to_owned()))?;
    Ok(Command::SyncGmail(SyncGmailOptions {
        db_path,
        accounts,
        query,
        dry_run,
        input_json,
    }))
}

fn parse_check_ui_csp(args: &[String]) -> Result<Command, CliError> {
    let mut html_path: Option<PathBuf> = None;
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            flag if flag.starts_with('-') => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown flag for check-ui-csp: {flag}"
                )));
            }
            positional => {
                if html_path.is_some() {
                    return Err(CliError::InvalidArgs(format!(
                        "unexpected extra positional argument: {positional}"
                    )));
                }
                html_path = Some(PathBuf::from(positional));
            }
        }
    }
    let html_path = html_path
        .ok_or_else(|| CliError::InvalidArgs("usage: check-ui-csp <index.html>".to_owned()))?;
    Ok(Command::CheckUiCsp { html_path })
}

fn parse_check_pii(args: &[String]) -> Result<Command, CliError> {
    let mut root: Option<PathBuf> = None;
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            flag if flag.starts_with('-') => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown flag for check-pii: {flag}"
                )));
            }
            positional => {
                if root.is_some() {
                    return Err(CliError::InvalidArgs(format!(
                        "unexpected extra positional argument: {positional}"
                    )));
                }
                root = Some(PathBuf::from(positional));
            }
        }
    }
    let root = match root {
        Some(path) => path,
        None => env::current_dir().map_err(|source| {
            CliError::InvalidArgs(format!(
                "check-pii: cannot resolve the working directory: {source}"
            ))
        })?,
    };
    Ok(Command::CheckPii { root })
}

fn parse_check_wasm_parity(args: &[String]) -> Result<Command, CliError> {
    let mut root: Option<PathBuf> = None;
    let mut bench = false;
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--bench" => bench = true,
            flag if flag.starts_with('-') => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown flag for check-wasm-parity: {flag}"
                )));
            }
            positional => {
                if root.is_some() {
                    return Err(CliError::InvalidArgs(format!(
                        "unexpected extra positional argument: {positional}"
                    )));
                }
                root = Some(PathBuf::from(positional));
            }
        }
    }
    let root = match root {
        Some(path) => path,
        None => env::current_dir().map_err(|source| {
            CliError::InvalidArgs(format!(
                "check-wasm-parity: cannot resolve the working directory: {source}"
            ))
        })?,
    };
    Ok(Command::CheckWasmParity(wasm_parity::WasmParityOptions {
        root,
        bench,
    }))
}

fn parse_ci_scope(args: &[String]) -> Result<Command, CliError> {
    let mut action: Option<ci_scope::CiScopeAction> = None;
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "select" if action.is_none() => action = Some(ci_scope::CiScopeAction::Select),
            "result" if action.is_none() => action = Some(ci_scope::CiScopeAction::Result),
            flag if flag.starts_with('-') => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown flag for ci-scope: {flag}"
                )));
            }
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "usage: hunt ci-scope <select|result> (got {other})"
                )));
            }
        }
    }
    let action = action
        .ok_or_else(|| CliError::InvalidArgs("usage: hunt ci-scope <select|result>".to_owned()))?;
    Ok(Command::CiScope(action))
}

fn parse_serve(args: &[String]) -> Result<Command, CliError> {
    let mut db_path: Option<PathBuf> = None;
    let mut ui_dir: Option<PathBuf> = None;
    let mut port = DEFAULT_SERVE_PORT;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => db_path = Some(PathBuf::from(next_flag_value(args, &mut i, "--db")?)),
            "--ui-dir" => {
                ui_dir = Some(PathBuf::from(next_flag_value(args, &mut i, "--ui-dir")?));
            }
            "--port" => {
                let raw = next_flag_value(args, &mut i, "--port")?;
                port = parse_u16_flag(&raw, "--port")?;
            }
            "-h" | "--help" => return Ok(Command::Help),
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown argument for serve: {other}"
                )));
            }
        }
        i += 1;
    }

    let db_path =
        db_path.ok_or_else(|| CliError::InvalidArgs("serve requires --db <db_path>".to_owned()))?;
    Ok(Command::Serve(LocalServerConfig::new(
        db_path, ui_dir, port,
    )))
}

fn parse_demo(args: &[String]) -> Result<Command, CliError> {
    let mut opts = DemoOptions::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" => {
                let raw = next_flag_value(args, &mut i, "--port")?;
                opts.port = parse_u16_flag(&raw, "--port")?;
            }
            "--ui-dir" => {
                opts.ui_dir = Some(PathBuf::from(next_flag_value(args, &mut i, "--ui-dir")?));
            }
            "--db" => {
                opts.db_path = Some(PathBuf::from(next_flag_value(args, &mut i, "--db")?));
            }
            "--export-only" => {
                opts.export_only = Some(PathBuf::from(next_flag_value(
                    args,
                    &mut i,
                    "--export-only",
                )?));
            }
            "-h" | "--help" => return Ok(Command::Help),
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown argument for demo: {other}"
                )));
            }
        }
        i += 1;
    }
    Ok(Command::Demo(opts))
}

fn default_hunt_db_path() -> PathBuf {
    match env::var_os("HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home).join(".hunt-os").join("hunt.db"),
        _ => PathBuf::from("hunt.db"),
    }
}

fn parse_migrate(args: &[String]) -> Result<Command, CliError> {
    let mut db_path: Option<PathBuf> = None;
    let mut action: Option<MigrateAction> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => db_path = Some(PathBuf::from(next_flag_value(args, &mut i, "--db")?)),
            "-h" | "--help" => return Ok(Command::Help),
            "up" => {
                if action.is_some() {
                    return Err(CliError::InvalidArgs(
                        "migrate accepts at most one action (up|status)".to_owned(),
                    ));
                }
                action = Some(MigrateAction::Up);
            }
            "status" => {
                if action.is_some() {
                    return Err(CliError::InvalidArgs(
                        "migrate accepts at most one action (up|status)".to_owned(),
                    ));
                }
                action = Some(MigrateAction::Status);
            }
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown argument for migrate: {other} (expected --db <path> and up|status)"
                )));
            }
        }
        i += 1;
    }
    Ok(Command::Migrate {
        db_path: db_path.unwrap_or_else(default_hunt_db_path),
        action: action.unwrap_or(MigrateAction::Up),
    })
}

fn parse_watchlist(args: &[String]) -> Result<Command, CliError> {
    let mut db_path: Option<PathBuf> = None;
    let mut action_name: Option<&str> = None;
    let mut limit: usize = 20;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => db_path = Some(PathBuf::from(next_flag_value(args, &mut i, "--db")?)),
            "--limit" => {
                let raw = next_flag_value(args, &mut i, "--limit")?;
                limit = parse_usize_flag(&raw, "--limit")?;
            }
            "-h" | "--help" => return Ok(Command::Help),
            "sync" => {
                if action_name.is_some() {
                    return Err(CliError::InvalidArgs(
                        "watchlist accepts one action (sync|scan)".to_owned(),
                    ));
                }
                action_name = Some("sync");
            }
            "scan" => {
                if action_name.is_some() {
                    return Err(CliError::InvalidArgs(
                        "watchlist accepts one action (sync|scan)".to_owned(),
                    ));
                }
                action_name = Some("scan");
            }
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown argument for watchlist: {other} (expected sync|scan --db <path> [--limit <N>])"
                )));
            }
        }
        i += 1;
    }

    let action = match action_name {
        Some("sync") => WatchlistAction::Sync,
        Some("scan") => WatchlistAction::Scan { limit },
        _ => {
            return Err(CliError::InvalidArgs(
                "watchlist requires an action: sync or scan".to_owned(),
            ));
        }
    };

    Ok(Command::Watchlist {
        db_path: db_path.unwrap_or_else(default_hunt_db_path),
        action,
    })
}

/// Executes a parsed `Command` against `SqliteStore` and live `UreqTransport`.
pub fn execute(command: Command) -> Result<CommandOutcome, CliError> {
    let transport = UreqTransport::new();
    execute_with_transport(command, &transport)
}

/// Executes a parsed `Command` using a caller-supplied `HttpTransport` (enabling deterministic offline tests).
pub fn execute_with_transport(
    command: Command,
    transport: &dyn HttpTransport,
) -> Result<CommandOutcome, CliError> {
    match command {
        Command::Help => Ok(CommandOutcome::Ok(usage_text().to_owned())),
        Command::Board { db_path, command } => board::execute(db_path, *command),
        Command::BoardWorktree(action) => worktree::execute(action),
        Command::Cred(opts) => cred::execute(opts),
        Command::AshbyReadiness(opts) => {
            let raw =
                fs::read_to_string(&opts.ledger_path).map_err(|source| CliError::ReadFile {
                    path: opts.ledger_path.clone(),
                    source,
                })?;
            let ledger: TrackerLedgerFile =
                serde_json::from_str(&raw).map_err(|source| CliError::Ledger {
                    path: opts.ledger_path.clone(),
                    source,
                })?;
            let targets = select_ashby_targets(&ledger, &opts.selection)?;
            let facts = load_candidate_facts(opts.db_path.as_deref())?;
            let total = targets.len();
            let mut done = 0_usize;
            let reports =
                check_ashby_readiness(transport, &targets, &facts, opts.interval, &mut |r| {
                    done += 1;
                    eprintln!("[{done}/{total}] {} {:?}", r.tracker_id, r.verdict);
                });
            let summary = ReadinessSummary::from_reports(&reports);
            let body = serde_json::json!({ "summary": summary, "reports": reports });
            let rendered = serde_json::to_string_pretty(&body).map_err(CliError::EncodeReport)?;
            Ok(if summary.error > 0 {
                CommandOutcome::Incomplete(rendered)
            } else {
                CommandOutcome::Ok(rendered)
            })
        }
        Command::Import { json_path, db_path } => {
            let raw_json = fs::read_to_string(&json_path).map_err(|source| CliError::ReadFile {
                path: json_path.clone(),
                source,
            })?;
            let mut store = SqliteStore::open(&db_path)?;
            let report = store.import_tracker_json(&raw_json)?;
            let total_in_db = store.list_opportunities()?.len();
            Ok(CommandOutcome::Ok(format!(
                "IMPORT OK: inserted={} updated={} skipped_duplicates={} total={} (source_records={})",
                report.inserted,
                report.updated,
                report.skipped_duplicates,
                total_in_db,
                report.total_in_file
            )))
        }
        Command::FundraisingImport {
            json_path,
            db_path,
            format,
        } => {
            let raw_json = fs::read_to_string(&json_path).map_err(|source| CliError::ReadFile {
                path: json_path.clone(),
                source,
            })?;
            let mut store = SqliteStore::open(&db_path)?;
            let report = match format {
                FundraisingImportFormat::Firms => store.import_fundraising_json(&raw_json)?,
                FundraisingImportFormat::Brief => store.import_fundraising_brief_json(&raw_json)?,
            };
            let total = store.list_fundraising_firms()?.len();
            Ok(CommandOutcome::Ok(format!(
                "FUNDRAISING IMPORT OK: firms_in_file={} inserted={} updated={} unchanged={} \
                 contacts_added={} drafts_added={} drafts_kept={} total={total} sent=0",
                report.firms_in_file,
                report.inserted,
                report.updated,
                report.unchanged,
                report.contacts_added,
                report.drafts_added,
                report.drafts_kept,
            )))
        }
        Command::Stats {
            db_path,
            daily_goal,
            campaign_name,
            today,
        } => {
            let store = SqliteStore::open(&db_path)?;
            let today = today.unwrap_or_else(campaign_today);
            let stats =
                store.compute_stats(daily_goal, &campaign_name, DEFAULT_UPDATED_AT, &today)?;
            let mut out = String::new();
            let _ = writeln!(
                out,
                "Total: {} opportunities across {} unique companies",
                stats.totals.all, stats.totals.unique_companies_total
            );
            let _ = writeln!(
                out,
                "Kind Split: W-2 Full-Time={} (submitted={}) | B2B Contract={} (submitted={})",
                stats.by_kind.full_time_total,
                stats.by_kind.full_time_submitted,
                stats.by_kind.contract_b2b_total,
                stats.by_kind.contract_b2b_submitted
            );
            let _ = writeln!(
                out,
                "Campaign Progress: submitted={} active_submitted={} interviews={} today={}/{} ({})",
                stats.totals.submitted_campaign,
                stats.totals.submitted,
                stats.totals.interviews,
                stats.totals.submitted_today,
                stats.totals.daily_goal,
                stats.totals.today_date
            );
            let _ = writeln!(
                out,
                "Statuses: interview={} submitted={} ready_to_submit={} action_needed={} already_applied_prior={} queued={} declined={} closed={}",
                stats.totals.interviews,
                stats.totals.submitted.saturating_sub(stats.totals.interviews),
                stats.totals.ready_to_submit,
                stats.totals.action_needed,
                stats.totals.already_applied_prior,
                stats.totals.queued,
                stats.totals.declined,
                stats.totals.closed
            );
            let _ = writeln!(out, "Tracks:");
            for track in &stats.by_track {
                let _ = writeln!(
                    out,
                    "  - {}: total={} submitted={} queued={}",
                    track.track, track.total, track.submitted, track.queued
                );
            }
            Ok(CommandOutcome::Ok(out.trim_end().to_owned()))
        }
        Command::CheckPolicy {
            db_path,
            company,
            opportunity,
        } => {
            let store = SqliteStore::open(&db_path)?;
            match store.check_submission_policy(&company, &opportunity, &campaign_today()) {
                Ok(()) => Ok(CommandOutcome::Ok(format!(
                    "ALLOW: {company} / {opportunity}"
                ))),
                Err(StoreError::Policy(violation)) => {
                    Ok(CommandOutcome::PolicyBlocked(format!("BLOCK: {violation}")))
                }
                Err(other) => Err(CliError::Store(other)),
            }
        }
        Command::Contracts { db_path } => {
            let store = SqliteStore::open(&db_path)?;
            let opps = store.list_opportunities()?;
            let mut lines = Vec::new();
            for opp in opps {
                if let OpportunityKind::ContractB2B {
                    billing_entity,
                    rate_range,
                    engagement_model,
                    sow_stage,
                } = opp.kind
                {
                    let rate = rate_range.as_deref().unwrap_or("unlisted");
                    lines.push(format!(
                        "{} | {} — {} | entity={} | rate={} | model={:?} | sow={:?} | status={}",
                        opp.id,
                        opp.company_name,
                        opp.role,
                        billing_entity,
                        rate,
                        engagement_model,
                        sow_stage,
                        opp.status.as_tracker_str()
                    ));
                }
            }
            if lines.is_empty() {
                Ok(CommandOutcome::Ok(
                    "CONTRACTS: 0 ContractB2B opportunities recorded.".to_owned(),
                ))
            } else {
                Ok(CommandOutcome::Ok(format!(
                    "CONTRACTS ({}):\n{}",
                    lines.len(),
                    lines.join("\n")
                )))
            }
        }
        Command::PublishPages {
            db_path,
            out_dir,
            ui_dir,
            encrypt_passphrase_env,
            daily_goal,
            campaign_name,
            updated_at,
        } => {
            let passphrase = match encrypt_passphrase_env.as_deref() {
                Some(var_name) => {
                    let val = env::var(var_name).map_err(|err| {
                        CliError::InvalidArgs(format!(
                            "environment variable {var_name:?} for --encrypt-passphrase-env is not set ({err})"
                        ))
                    })?;
                    if val.is_empty() {
                        return Err(CliError::InvalidArgs(format!(
                            "environment variable {var_name:?} for --encrypt-passphrase-env must be non-empty"
                        )));
                    }
                    Some(val)
                }
                None => None,
            };

            let store = SqliteStore::open(&db_path)?;

            // Fail-closed zero-PII export into `<out>/data/` BEFORE writing any static UI or vault files.
            let data_dir = out_dir.join("data");
            let data_report =
                store.export_public_snapshot(&data_dir, daily_goal, &campaign_name, &updated_at)?;

            // Preserve top-level `<out>/applications.json` & `<out>/stats.json` for backward compatibility.
            let root_report =
                store.export_public_snapshot(&out_dir, daily_goal, &campaign_name, &updated_at)?;

            // Copy static UI bundle (including nested `assets/...`) if `--ui-dir` was explicitly
            // provided OR `apps/ui/static` exists.
            let ui_files_copied = copy_ui_bundle(&out_dir, ui_dir.as_deref())?;

            let mut vault_note = String::new();
            if let Some(ref secret) = passphrase {
                let vault_path = data_dir.join("encrypted-vault.json");
                let vault_report = store.export_encrypted_vault(
                    &vault_path,
                    secret,
                    daily_goal,
                    &campaign_name,
                    &updated_at,
                )?;
                let _ = write!(
                    vault_note,
                    " encrypted_vault={} (opps={} threads={} packs={})",
                    vault_report.output_path.display(),
                    vault_report.opportunities_count,
                    vault_report.threads_count,
                    vault_report.interview_packs_count
                );
            }

            Ok(CommandOutcome::Ok(format!(
                "PUBLISH OK: validated_zero_pii_records={} applications={} stats={} data_dir={} ui_assets_copied={}{}",
                root_report.records_exported,
                root_report.applications_path.display(),
                root_report.stats_path.display(),
                data_report.applications_path.parent().unwrap_or(&data_dir).display(),
                ui_files_copied,
                vault_note
            )))
        }
        Command::CompileResume { source, output } => {
            let latex = fs::read_to_string(&source).map_err(|err| CliError::ReadFile {
                path: source,
                source: err,
            })?;
            let result = studio::TectonicResumeCompiler::compile(&latex, &output)?;
            Ok(CommandOutcome::Ok(format!(
                "PASS: 1 page, SHA-256 {}",
                result.sha256
            )))
        }
        Command::TailorResume { source, jd } => {
            let read = |path: PathBuf| {
                fs::read_to_string(&path).map_err(|source| CliError::ReadFile { path, source })
            };
            Ok(CommandOutcome::Ok(
                studio::tailor(&read(source)?, &read(jd)?)?.latex,
            ))
        }
        Command::VerifyResume { pdf_path } => {
            let inspection = inspect_pdf_file(&pdf_path)?;
            verify_one_page_resume(&inspection.report).map_err(ResumeVerificationError::from)?;
            Ok(CommandOutcome::Ok(format!(
                "VERIFY RESUME PASS: path={} pages={} dimensions={}x{}pts chars={} bytes={} sha256={}",
                inspection.path.display(),
                inspection.report.page_count,
                inspection.report.dimensions.width,
                inspection.report.dimensions.height,
                inspection.report.extracted_chars,
                inspection.file_bytes,
                inspection.sha256
            )))
        }
        Command::Discover {
            target,
            filter,
            db_path,
        } => {
            let report = discover_opportunities(transport, &target, &filter)?;
            let mut db_summary = String::new();
            if let Some(ref db_path) = db_path {
                let mut store = SqliteStore::open(db_path)?;
                let mut inserted = 0_usize;
                let mut updated = 0_usize;
                for opp in &report.opportunities {
                    match store.upsert_opportunity(opp)? {
                        UpsertOutcome::Inserted => inserted += 1,
                        UpsertOutcome::Updated => updated += 1,
                    }
                }
                let _ = write!(
                    db_summary,
                    " | db_upserted: inserted={inserted} updated={updated}"
                );
            }

            let mut out = String::new();
            let _ = writeln!(
                out,
                "DISCOVER OK: ats={} matched={} fetched={} excluded_req={} excluded_filter={} excluded_liveness={}{}",
                report.provider.as_str(),
                report.opportunities.len(),
                report.fetched_raw,
                report.excluded_by_req_id,
                report.excluded_by_filter,
                report.excluded_by_liveness,
                db_summary
            );
            for opp in &report.opportunities {
                let _ = writeln!(
                    out,
                    "  - {} | req={} | {} | {} | {}",
                    opp.id, opp.req_id, opp.role, opp.location, opp.url
                );
            }
            Ok(CommandOutcome::Ok(out.trim_end().to_owned()))
        }
        Command::Threads { db_path } => {
            let store = SqliteStore::open(&db_path)?;
            let threads = store.list_recruiter_threads()?;
            if threads.is_empty() {
                return Ok(CommandOutcome::Ok(
                    "THREADS: 0 recruiter threads recorded.".to_owned(),
                ));
            }
            let mut out = String::new();
            let _ = writeln!(out, "THREADS ({}):", threads.len());
            for thread in &threads {
                let latest_state = thread
                    .latest_message()
                    .map(|m| m.approval_state.state_label())
                    .unwrap_or("empty");
                let opp_label = thread
                    .opportunity_id
                    .as_ref()
                    .map(OpportunityId::as_str)
                    .unwrap_or("-");
                let _ = writeln!(
                    out,
                    "  - {} | company={} | channel={} | counterpart={} | opp={} | msgs={} | latest_state={} | unapproved_drafts={}",
                    thread.thread_id,
                    thread.company_slug,
                    thread.channel.as_str(),
                    thread.counterpart_label,
                    opp_label,
                    thread.messages.len(),
                    latest_state,
                    thread.has_unapproved_drafts()
                );
            }
            Ok(CommandOutcome::Ok(out.trim_end().to_owned()))
        }
        Command::Prep {
            db_path,
            opportunity,
        } => {
            let store = SqliteStore::open(&db_path)?;
            let pack = store.get_interview_pack(&opportunity)?;
            let opp = store.get_opportunity(&opportunity).ok();
            let rendered = render_interview_pack_markdown(&pack, opp.as_ref());
            Ok(CommandOutcome::Ok(rendered))
        }
        Command::SyncGmail(opts) => {
            let summary = run_sync_gmail(&opts)?;
            Ok(CommandOutcome::Ok(summary.format_line()))
        }
        Command::ReceiptReport(opts) => Ok(CommandOutcome::Ok(run_receipt_report(&opts)?)),
        Command::Serve(config) => {
            serve_blocking(config)?;
            Ok(CommandOutcome::Ok("HUNT SERVE: stopped".to_owned()))
        }
        Command::CheckUiCsp { html_path } => match csp::run_check_ui_csp(&html_path) {
            Ok(report) => Ok(CommandOutcome::Ok(format!(
                "check-ui-csp: OK ({})",
                report.policy
            ))),
            Err(csp::CspCheckError::Violations) => Err(CliError::Csp {
                message: String::new(),
            }),
            Err(err) => Err(CliError::Csp {
                message: err.to_string(),
            }),
        },
        Command::CheckPii { root } => match pii::run_check_pii(&root) {
            Ok(report) => Ok(CommandOutcome::Ok(report.format_line())),
            Err(pii::PiiCheckError::Findings) => Err(CliError::Pii {
                message: String::new(),
            }),
            Err(err) => Err(CliError::Pii {
                message: err.to_string(),
            }),
        },
        Command::CiScope(action) => match ci_scope::run(action) {
            Ok(message) => Ok(CommandOutcome::Ok(message)),
            Err(message) => Err(CliError::CiScope { message }),
        },
        Command::CheckWasmParity(opts) => match wasm_parity::run_check_wasm_parity(&opts) {
            Ok(report) => Ok(CommandOutcome::Ok(report.format())),
            Err(err @ wasm_parity::WasmParityError::Mismatch { .. }) => {
                // The failing lines were already written to stderr.
                let _ = err.to_string();
                Err(CliError::WasmParity {
                    message: String::new(),
                })
            }
            Err(err) => Err(CliError::WasmParity {
                message: err.to_string(),
            }),
        },
        Command::Demo(opts) => Ok(CommandOutcome::Ok(run_demo(&opts)?)),
        Command::Migrate { db_path, action } => {
            let store = SqliteStore::open(&db_path)?;
            if matches!(action, MigrateAction::Up) {
                store.migrate_up()?;
            }
            let version = store.schema_version()?;
            let statuses = store.migration_status()?;
            let applied = statuses
                .iter()
                .filter(|(_, st)| st.eq_ignore_ascii_case("applied"))
                .count();
            let header = match action {
                MigrateAction::Up => "MIGRATE UP OK",
                MigrateAction::Status => "MIGRATE STATUS",
            };
            let mut out = format!(
                "{header}: db={} schema_version={} applied={}/{}",
                db_path.display(),
                version,
                applied,
                statuses.len()
            );
            for (name, status) in &statuses {
                let _ = write!(out, "\n  - {name}: {status}");
            }
            Ok(CommandOutcome::Ok(out))
        }
        Command::Watchlist { db_path, action } => {
            let mut store = SqliteStore::open(&db_path)?;
            match action {
                WatchlistAction::Sync => {
                    let report = store.sync_watchlist_from_applications()?;
                    let summary = store.watchlist_summary()?;
                    Ok(CommandOutcome::Ok(format!(
                        "WATCHLIST SYNC OK: companies_created={} companies_updated={} postings_marked_applied={} total_companies={} new_postings={}",
                        report.companies_created,
                        report.companies_updated,
                        report.postings_marked_applied,
                        summary.total_companies,
                        summary.total_new
                    )))
                }
                WatchlistAction::Scan { limit } => {
                    if store.list_watched_companies()?.is_empty() {
                        let _ = store.sync_watchlist_from_applications()?;
                    }
                    let companies: Vec<_> = store
                        .list_watched_companies()?
                        .into_iter()
                        .filter(|c| c.watch_enabled)
                        .take(limit)
                        .collect();
                    let scanner = WatchlistScanner::new();
                    let scanned_at = hunt_store::today_iso_utc();
                    let mut scanned = 0_usize;
                    let mut skipped = 0_usize;
                    let mut failed = 0_usize;
                    let mut total_new = 0_usize;
                    let mut lines = Vec::new();
                    for company in &companies {
                        let target = WatchlistTarget {
                            company_id: company.id.clone(),
                            company_name: company.name.clone(),
                            ats: company.ats.as_str().to_owned(),
                            board_token: company.board_token.clone(),
                            careers_url: company.careers_url.clone(),
                            keyword_filter: company.keyword_filter.clone(),
                        };
                        match scanner.scan_one(transport, &target) {
                            WatchlistScanOutcome::Scanned { postings, .. } => {
                                let upserts: Vec<UpsertDiscoveredPosting> = postings
                                    .into_iter()
                                    .map(|p| UpsertDiscoveredPosting {
                                        req_id: p.req_id,
                                        title: p.title,
                                        location: p.location,
                                        remote_eligible: p.remote_eligible,
                                        url: p.url,
                                        ats: company.ats,
                                    })
                                    .collect();
                                let ingest = store.ingest_discovered_postings(
                                    &company.id,
                                    &upserts,
                                    &scanned_at,
                                )?;
                                scanned += 1;
                                total_new += ingest.new_count;
                                lines.push(format!(
                                    "  - {} ({}): fetched={} new={} applied={} seen={}",
                                    company.name,
                                    company.ats.as_str(),
                                    ingest.fetched_count,
                                    ingest.new_count,
                                    ingest.already_applied_count,
                                    ingest.existing_count
                                ));
                            }
                            WatchlistScanOutcome::Skipped { reason, .. } => {
                                skipped += 1;
                                lines.push(format!("  - {} (skipped): {reason}", company.name));
                            }
                            WatchlistScanOutcome::Failed { error, .. } => {
                                failed += 1;
                                lines.push(format!("  - {} (failed): {error}", company.name));
                            }
                        }
                    }
                    let summary = store.watchlist_summary()?;
                    let mut out = format!(
                        "WATCHLIST SCAN OK: targeted={} scanned={} skipped={} failed={} new_discovered={} total_new_postings={}",
                        companies.len(),
                        scanned,
                        skipped,
                        failed,
                        total_new,
                        summary.total_new
                    );
                    for line in lines {
                        let _ = write!(out, "\n{line}");
                    }
                    Ok(CommandOutcome::Ok(out))
                }
            }
        }
    }
}

/// Copies the static UI entry files (`index.html`, `styles.css`, `app.js`, and optional
/// `favicon.ico`) plus any nested `assets/` directory tree into `out_dir`.
///
/// Refuses symlinks (fail-closed) so static exports cannot leak host files outside `ui_dir`.
pub(crate) fn copy_ui_bundle(out_dir: &Path, ui_dir: Option<&Path>) -> Result<usize, CliError> {
    let effective = match ui_dir {
        Some(explicit) => {
            if !explicit.is_dir() {
                return Err(CliError::InvalidArgs(format!(
                    "--ui-dir {} does not exist or is not a directory",
                    explicit.display()
                )));
            }
            Some(explicit.to_path_buf())
        }
        None => {
            let default_ui = Path::new("apps/ui/static");
            if default_ui.is_dir() {
                Some(default_ui.to_path_buf())
            } else {
                None
            }
        }
    };

    let Some(src_dir) = effective else {
        return Ok(0);
    };

    fs::create_dir_all(out_dir).map_err(|source| CliError::ReadFile {
        path: out_dir.to_path_buf(),
        source,
    })?;

    let mut copied = 0_usize;
    for asset in ["index.html", "styles.css", "app.js", "favicon.ico"] {
        let src = src_dir.join(asset);
        let Ok(meta) = fs::symlink_metadata(&src) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            return Err(CliError::InvalidArgs(format!(
                "refusing to copy symlink in static UI directory: {}",
                src.display()
            )));
        }
        if meta.file_type().is_file() {
            let dst = out_dir.join(asset);
            fs::copy(&src, &dst).map_err(|source| CliError::ReadFile { path: src, source })?;
            copied += 1;
        }
    }

    let assets_src = src_dir.join("assets");
    if let Ok(meta) = fs::symlink_metadata(&assets_src) {
        if meta.file_type().is_symlink() {
            return Err(CliError::InvalidArgs(format!(
                "refusing to copy symlinked assets directory: {}",
                assets_src.display()
            )));
        }
        if meta.file_type().is_dir() {
            copied += copy_dir_recursive(&assets_src, &out_dir.join("assets"))?;
        }
    }

    Ok(copied)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<usize, CliError> {
    fs::create_dir_all(dst).map_err(|source| CliError::ReadFile {
        path: dst.to_path_buf(),
        source,
    })?;

    let mut entries: Vec<fs::DirEntry> = fs::read_dir(src)
        .map_err(|source| CliError::ReadFile {
            path: src.to_path_buf(),
            source,
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| CliError::ReadFile {
            path: src.to_path_buf(),
            source,
        })?;
    entries.sort_by_key(fs::DirEntry::file_name);

    let mut copied = 0_usize;
    for entry in entries {
        let src_path = entry.path();
        let file_type = entry.file_type().map_err(|source| CliError::ReadFile {
            path: src_path.clone(),
            source,
        })?;
        if file_type.is_symlink() {
            return Err(CliError::InvalidArgs(format!(
                "refusing to copy symlink in static assets: {}",
                src_path.display()
            )));
        }
        let dst_path = dst.join(entry.file_name());
        if file_type.is_dir() {
            copied += copy_dir_recursive(&src_path, &dst_path)?;
        } else if file_type.is_file() {
            fs::copy(&src_path, &dst_path).map_err(|source| CliError::ReadFile {
                path: src_path,
                source,
            })?;
            copied += 1;
        }
    }

    Ok(copied)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use hunt_ats::HttpTransport;
    use serde_json::{json, Value};

    use super::*;

    struct MockTransport {
        responses: BTreeMap<String, Value>,
    }

    impl HttpTransport for MockTransport {
        fn get_json(&self, url: &str, _headers: &[(&str, &str)]) -> Result<Value, AtsError> {
            self.responses
                .get(url)
                .cloned()
                .ok_or_else(|| AtsError::HttpStatus {
                    method: "GET",
                    url: url.to_owned(),
                    status: 404,
                })
        }

        fn post_json(
            &self,
            url: &str,
            _body: &Value,
            _headers: &[(&str, &str)],
        ) -> Result<Value, AtsError> {
            self.responses
                .get(url)
                .cloned()
                .ok_or_else(|| AtsError::HttpStatus {
                    method: "POST",
                    url: url.to_owned(),
                    status: 404,
                })
        }

        fn head_status(&self, _url: &str) -> Result<u16, AtsError> {
            Ok(200)
        }
    }

    #[test]
    fn check_ui_csp_parses_one_html_path() {
        let args = ["check-ui-csp", "apps/ui/index.html"]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let cmd = parse_args(&args).expect("parse");
        assert_eq!(
            cmd,
            Command::CheckUiCsp {
                html_path: PathBuf::from("apps/ui/index.html")
            }
        );
        let err = parse_args(&["check-ui-csp".to_owned()]).expect_err("missing path");
        assert!(err.to_string().contains("usage: check-ui-csp"));
    }

    #[test]
    fn check_ui_csp_command_reports_the_declared_policy() {
        let dir = env::temp_dir().join(format!(
            "hunt-cli-csp-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        fs::create_dir_all(&dir).expect("tmpdir");
        let html_path = dir.join("index.html");
        fs::write(
            &html_path,
            r#"<meta http-equiv="Content-Security-Policy" content="script-src 'self' 'wasm-unsafe-eval'; style-src 'self'">
<script type="module" src="./boot.js"></script>"#,
        )
        .expect("write html");

        let outcome = execute(Command::CheckUiCsp {
            html_path: html_path.clone(),
        })
        .expect("clean html passes");
        let CommandOutcome::Ok(output) = outcome else {
            panic!("expected Ok");
        };
        assert!(output.starts_with("check-ui-csp: OK ("));
        assert!(output.contains("script-src 'self' 'wasm-unsafe-eval'"));

        fs::write(&html_path, "<html><body style=\"color:red\"></body></html>").expect("rewrite");
        let err = execute(Command::CheckUiCsp { html_path }).expect_err("unsafe html fails");
        assert!(matches!(err, CliError::Csp { .. }));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_pii_parses_an_optional_root() {
        let args = ["check-pii", "/tmp/checkout"]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let cmd = parse_args(&args).expect("parse");
        assert_eq!(
            cmd,
            Command::CheckPii {
                root: PathBuf::from("/tmp/checkout")
            }
        );
        let cmd = parse_args(&["check-pii".to_owned()]).expect("default root");
        let Command::CheckPii { root } = cmd else {
            panic!("expected CheckPii");
        };
        assert!(root.is_absolute());
        let err = parse_args(&["check-pii".to_owned(), "--nope".to_owned()]).expect_err("flag");
        assert!(err.to_string().contains("unknown flag for check-pii"));
    }

    #[test]
    fn check_pii_command_fails_on_a_personal_email() {
        let dir = env::temp_dir().join(format!(
            "hunt-cli-pii-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        fs::create_dir_all(&dir).expect("tmpdir");
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .status()
            .expect("git init")
            .success());
        let email = format!("{}@personal.test", ["ada"].join(""));
        fs::write(dir.join("notes.md"), format!("operator {email}\n")).expect("write");

        let err = execute(Command::CheckPii { root: dir.clone() }).expect_err("finding");
        assert!(matches!(err, CliError::Pii { message } if message.is_empty()));

        fs::write(dir.join("notes.md"), "local only\n").expect("rewrite");
        let outcome = execute(Command::CheckPii { root: dir.clone() }).expect("clean");
        let CommandOutcome::Ok(output) = outcome else {
            panic!("expected Ok");
        };
        assert!(output.starts_with("Zero-PII check OK (1 "));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_wasm_parity_parses_an_optional_root_and_bench() {
        let args = ["check-wasm-parity", "/tmp/checkout", "--bench"]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let cmd = parse_args(&args).expect("parse");
        assert_eq!(
            cmd,
            Command::CheckWasmParity(wasm_parity::WasmParityOptions {
                root: PathBuf::from("/tmp/checkout"),
                bench: true,
            })
        );
        let cmd = parse_args(&["check-wasm-parity".to_owned()]).expect("default root");
        let Command::CheckWasmParity(opts) = cmd else {
            panic!("expected CheckWasmParity");
        };
        assert!(opts.root.is_absolute());
        assert!(!opts.bench);
        let err =
            parse_args(&["check-wasm-parity".to_owned(), "--nope".to_owned()]).expect_err("flag");
        assert!(err
            .to_string()
            .contains("unknown flag for check-wasm-parity"));
    }

    #[test]
    fn discover_subcommand_filters_exclusions_and_persists_to_sqlite() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let db_path = env::temp_dir().join(format!(
            "hunt-cli-discover-{}-{nanos}.db",
            std::process::id()
        ));

        let args: Vec<String> = [
            "discover",
            "--ats",
            "greenhouse",
            "--board",
            "anthropic",
            "--query",
            "systems",
            "--exclude-req",
            "GH-2",
            "--limit",
            "5",
            "--db",
            db_path.to_str().expect("utf8 db path"),
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();

        let cmd = parse_args(&args).expect("parse discover args");

        let mut responses = BTreeMap::new();
        responses.insert(
            "https://boards-api.greenhouse.io/v1/boards/anthropic/jobs?content=true".to_owned(),
            json!({
                "jobs": [
                    {
                        "id": 1,
                        "requisition_id": "GH-1",
                        "title": "Rust Systems Engineer",
                        "absolute_url": "https://job-boards.greenhouse.io/anthropic/jobs/1",
                        "location": { "name": "San Francisco, CA" },
                        "departments": [{ "name": "Systems" }],
                        "content": "<p>Build fast systems</p>"
                    },
                    {
                        "id": 2,
                        "requisition_id": "GH-2",
                        "title": "Duplicate Systems Engineer",
                        "absolute_url": "https://job-boards.greenhouse.io/anthropic/jobs/2",
                        "location": { "name": "San Francisco, CA" },
                        "departments": [{ "name": "Systems" }],
                        "content": "<p>Already applied</p>"
                    }
                ]
            }),
        );
        let transport = MockTransport { responses };

        let outcome = execute_with_transport(cmd, &transport).expect("execute discover");
        let CommandOutcome::Ok(output) = outcome else {
            panic!("expected Ok outcome");
        };
        assert!(output.contains("DISCOVER OK: ats=greenhouse matched=1 fetched=2 excluded_req=1"));
        assert!(output.contains("inserted=1 updated=0"));

        let store = SqliteStore::open(&db_path).expect("reopen db");
        let stored = store.list_opportunities().expect("list opps");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].req_id, "GH-1");

        let _ = fs::remove_file(&db_path);
    }

    fn ledger_row(id: &str, ats: &str, status: &str, url: &str) -> Value {
        json!({
            "id": id, "company": "Anyscale", "role": "Inference Engineer", "reqId": id,
            "ats": ats, "track": "AI Infra", "location": "SF", "remoteEligible": false,
            "compensation": "", "resume": "r.pdf", "url": url, "wave": "w",
            "status": status, "appliedDate": null, "submittedVia": "", "notes": ""
        })
    }

    #[test]
    fn ashby_readiness_selects_ledger_rows_and_emits_batch_json() {
        let posting_id = "1cf38233-8aa0-47f8-9d85-65ce27bc3047";
        let url = format!("https://jobs.ashbyhq.com/anyscale/{posting_id}");
        let ledger = json!({
            "schemaVersion": 1, "updatedAt": "2026-12-15T00:00:00Z", "dailyGoal": 100,
            "campaignName": "Fixture",
            "applications": [
                ledger_row("queued-ashby", "Ashby", "queued", &url),
                ledger_row("submitted-ashby", "Ashby", "submitted", &url),
                ledger_row("queued-gh", "Greenhouse", "queued", "https://job-boards.greenhouse.io/x/jobs/1"),
            ]
        });
        let ledger_path =
            env::temp_dir().join(format!("hunt-ashby-readiness-{}.json", std::process::id()));
        fs::write(&ledger_path, ledger.to_string()).expect("write ledger fixture");
        let ledger_arg = ledger_path.to_str().expect("utf8 path").to_owned();
        let args = |extra: &[&str]| -> Vec<String> {
            [
                "ashby-readiness",
                "--ledger",
                &ledger_arg,
                "--interval-secs",
                "0",
            ]
            .iter()
            .chain(extra)
            .map(|s| (*s).to_owned())
            .collect()
        };

        let mut responses = BTreeMap::new();
        responses.insert(
            "https://jobs.ashbyhq.com/api/non-user-graphql?op=ApiJobPosting".to_owned(),
            json!({ "data": { "jobPosting": {
                "id": posting_id, "title": "Inference Engineer", "isListed": true,
                "locationName": "San Francisco", "workplaceType": "Hybrid",
                "applicationForm": { "sections": [{ "fieldEntries": [
                    { "isRequired": true, "field": { "path": "_systemfield_name", "title": "Name", "type": "String" } },
                    { "isRequired": true, "field": { "path": "q1", "title": "Why us?", "type": "LongText" } }
                ] }] }
            } } }),
        );
        let transport = MockTransport { responses };

        let run = |cmd| match execute_with_transport(cmd, &transport).expect("execute") {
            CommandOutcome::Ok(out) => serde_json::from_str::<Value>(&out).expect("json output"),
            other => panic!("unexpected outcome {other:?}"),
        };

        let default_run = run(parse_args(&args(&[])).expect("parse"));
        assert_eq!(
            default_run["summary"]["checked"], 1,
            "only queued/ready Ashby rows"
        );
        let report = &default_run["reports"][0];
        assert_eq!(report["tracker_id"], "queued-ashby");
        assert_eq!(report["state"], "live");
        assert_eq!(report["verdict"], "needs_human");
        assert_eq!(report["title_matches_tracker"], true);
        assert_eq!(
            report["posting"]["required_fields"][1]["class"],
            "needs_human"
        );

        let by_id = run(parse_args(&args(&["--id", "submitted-ashby"])).expect("parse"));
        assert_eq!(by_id["reports"][0]["tracker_id"], "submitted-ashby");

        let non_ashby = execute_with_transport(
            parse_args(&args(&["--id", "queued-gh"])).expect("parse"),
            &transport,
        );
        assert!(matches!(non_ashby, Err(CliError::InvalidArgs(msg)) if msg.contains("not Ashby")));
        assert!(parse_args(&args(&["--id", "a", "--status", "queued"])).is_err());

        let _ = fs::remove_file(&ledger_path);
    }

    #[test]
    fn ashby_readiness_reads_vault_answers_and_profile_from_db() {
        let posting_id = "1cf38233-8aa0-47f8-9d85-65ce27bc3047";
        let dir = tempfile::tempdir().expect("tempdir");
        let ledger_path = dir.path().join("applications.json");
        let ledger = json!({
            "schemaVersion": 1, "updatedAt": "2026-12-15T00:00:00Z", "dailyGoal": 100,
            "campaignName": "Fixture",
            "applications": [ledger_row(
                "queued-ashby", "Ashby", "queued",
                &format!("https://jobs.ashbyhq.com/anyscale/{posting_id}"),
            )]
        });
        fs::write(&ledger_path, ledger.to_string()).expect("write ledger fixture");

        let db_path = dir.path().join("hunt.db");
        let mut store = SqliteStore::open(&db_path).expect("create store");
        store
            .upsert_candidate_answer(&hunt_store::CandidateAnswer {
                id: "work_auth".to_owned(),
                category: hunt_store::AnswerCategory::Compliance,
                question_pattern: "Are you authorized to work in the United States?".to_owned(),
                answer_text: "Yes".to_owned(),
                status: AnswerStatus::Verified,
                notes: String::new(),
                hit_count: 1,
                updated_at: String::new(),
            })
            .expect("seed verified answer");
        store
            .upsert_candidate_answer(&hunt_store::CandidateAnswer {
                id: "sponsorship".to_owned(),
                category: hunt_store::AnswerCategory::Compliance,
                question_pattern: "Will you require visa sponsorship?".to_owned(),
                answer_text: String::new(),
                status: AnswerStatus::NeedsInput,
                notes: String::new(),
                hit_count: 1,
                updated_at: String::new(),
            })
            .expect("seed unanswered template");
        drop(store);
        fs::write(
            dir.path().join("profile.local.json"),
            json!({ "linkedin_url": "https://linkedin.example.test/in/alex-example" }).to_string(),
        )
        .expect("write profile fixture");

        let mut responses = BTreeMap::new();
        responses.insert(
            "https://jobs.ashbyhq.com/api/non-user-graphql?op=ApiJobPosting".to_owned(),
            json!({ "data": { "jobPosting": {
                "id": posting_id, "title": "Inference Engineer", "isListed": true,
                "applicationForm": { "sections": [{ "fieldEntries": [
                    { "isRequired": true, "field": { "path": "q1", "title": "Are you legally authorized to work in the US?", "type": "Boolean" } },
                    { "isRequired": true, "field": { "path": "q2", "title": "Please include a link to your LinkedIn profile", "type": "String" } },
                    { "isRequired": true, "field": { "path": "q3", "title": "Will you now or in the future require sponsorship?", "type": "Boolean" } }
                ] }] }
            } } }),
        );
        let transport = MockTransport { responses };
        let run = |extra: &[&str]| {
            let args: Vec<String> = [
                "ashby-readiness",
                "--ledger",
                ledger_path.to_str().expect("utf8 path"),
                "--interval-secs",
                "0",
            ]
            .iter()
            .chain(extra)
            .map(|s| (*s).to_owned())
            .collect();
            let cmd = parse_args(&args).expect("parse");
            match execute_with_transport(cmd, &transport).expect("execute") {
                CommandOutcome::Ok(out) => serde_json::from_str::<Value>(&out).expect("json"),
                other => panic!("unexpected outcome {other:?}"),
            }
        };
        let classes = |report: &Value| -> Vec<String> {
            report["reports"][0]["posting"]["required_fields"]
                .as_array()
                .expect("required fields")
                .iter()
                .map(|f| f["class"].as_str().expect("class").to_owned())
                .collect()
        };

        let with_db = run(&["--db", db_path.to_str().expect("utf8 path")]);
        assert_eq!(
            classes(&with_db),
            ["profile_known", "profile_known", "needs_human"],
            "verified work auth and LinkedIn are known; the unanswered sponsorship template is not"
        );
        assert_eq!(with_db["reports"][0]["verdict"], "needs_human");

        let without_db = run(&[]);
        assert_eq!(
            classes(&without_db),
            ["needs_human", "needs_human", "needs_human"]
        );
    }
}
