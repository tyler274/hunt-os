#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use hunt_domain::{CompanySlug, DomainError, OpportunityId, OpportunityKind};
use hunt_store::{SqliteStore, StoreError};
use thiserror::Error;

const DEFAULT_DAILY_GOAL: u16 = 100;
const DEFAULT_CAMPAIGN_NAME: &str = "Systems, GPU, AI Infra & Health-AI Job Search";
const DEFAULT_UPDATED_AT: &str = "2026-12-14T23:59:00Z";

/// Typed CLI parsing and execution errors.
#[derive(Debug, Error)]
pub enum CliError {
    #[error("invalid arguments: {0}")]
    InvalidArgs(String),
    #[error("failed to read file {path}: {source}")]
    ReadFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("domain validation error: {0}")]
    Domain(#[from] DomainError),
    #[error("store error: {0}")]
    Store(#[from] StoreError),
}

/// Parsed CLI subcommand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Import {
        json_path: PathBuf,
        db_path: PathBuf,
    },
    Stats {
        db_path: PathBuf,
        daily_goal: u16,
        campaign_name: String,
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
        daily_goal: u16,
        campaign_name: String,
        updated_at: String,
    },
    Help,
}

/// Outcome of executing a CLI command, mapping cleanly to shell exit codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandOutcome {
    /// Successful execution (`exit 0`).
    Ok(String),
    /// Submission blocked by a domain policy (`exit 2`).
    PolicyBlocked(String),
}

pub fn usage_text() -> &'static str {
    "Usage:
  hunt import <json_path> --db <db_path>
  hunt stats --db <db_path> [--daily-goal <N>] [--campaign-name <NAME>]
  hunt check-policy --db <db_path> --company <slug> --opportunity <id>
  hunt contracts --db <db_path>
  hunt publish-pages --db <db_path> --out <dir> [--daily-goal <N>] [--campaign-name <NAME>] [--updated-at <ISO>]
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
        "import" => parse_import(rest),
        "stats" => parse_stats(rest),
        "check-policy" => parse_check_policy(rest),
        "contracts" => parse_contracts(rest),
        "publish-pages" => parse_publish_pages(rest),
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

fn parse_stats(args: &[String]) -> Result<Command, CliError> {
    let mut db_path: Option<PathBuf> = None;
    let mut daily_goal = DEFAULT_DAILY_GOAL;
    let mut campaign_name = DEFAULT_CAMPAIGN_NAME.to_owned();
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
    let mut daily_goal = DEFAULT_DAILY_GOAL;
    let mut campaign_name = DEFAULT_CAMPAIGN_NAME.to_owned();
    let mut updated_at = DEFAULT_UPDATED_AT.to_owned();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => db_path = Some(PathBuf::from(next_flag_value(args, &mut i, "--db")?)),
            "--out" => out_dir = Some(PathBuf::from(next_flag_value(args, &mut i, "--out")?)),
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
        daily_goal,
        campaign_name,
        updated_at,
    })
}

/// Executes a parsed `Command` against `SqliteStore`.
pub fn execute(command: Command) -> Result<CommandOutcome, CliError> {
    match command {
        Command::Help => Ok(CommandOutcome::Ok(usage_text().to_owned())),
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
        Command::Stats {
            db_path,
            daily_goal,
            campaign_name,
        } => {
            let store = SqliteStore::open(&db_path)?;
            let stats = store.compute_stats(daily_goal, &campaign_name, DEFAULT_UPDATED_AT)?;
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
                "Statuses: interview={} submitted={} ready_to_submit={} action_needed={} already_applied_prior={} queued={} declined={}",
                stats.totals.interviews,
                stats.totals.submitted.saturating_sub(stats.totals.interviews),
                stats.totals.ready_to_submit,
                stats.totals.action_needed,
                stats.totals.already_applied_prior,
                stats.totals.queued,
                stats.totals.declined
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
            match store.check_submission_policy(&company, &opportunity) {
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
            daily_goal,
            campaign_name,
            updated_at,
        } => {
            let store = SqliteStore::open(&db_path)?;
            let report =
                store.export_public_snapshot(&out_dir, daily_goal, &campaign_name, &updated_at)?;
            Ok(CommandOutcome::Ok(format!(
                "PUBLISH OK: validated_zero_pii_records={} applications={} stats={}",
                report.records_exported,
                report.applications_path.display(),
                report.stats_path.display()
            )))
        }
    }
}
