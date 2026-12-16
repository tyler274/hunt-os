#![forbid(unsafe_code)]

//! `hunt receipt-report`: read-only comparison of a tracker ledger with saved Gmail JSON.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use hunt_comms::{parse_gmail_messages, reconcile_receipts, GmailAccount, ReceiptReport};
use hunt_domain::{CalendarDate, CampaignTimeZone};
use hunt_store::{StoreError, TrackerLedgerFile};

use crate::{next_flag_value, CliError, Command};

/// Options for `hunt receipt-report`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptReportOptions {
    pub ledger_path: PathBuf,
    pub input_json: PathBuf,
    pub account: GmailAccount,
    pub day: Option<CalendarDate>,
    pub json: bool,
}

pub(crate) fn parse_receipt_report(args: &[String]) -> Result<Command, CliError> {
    let mut ledger_path = None;
    let mut input_json = None;
    let mut account = None;
    let mut day = None;
    let mut json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--ledger" => ledger_path = Some(next_flag_value(args, &mut i, "--ledger")?.into()),
            "--input-json" => {
                input_json = Some(next_flag_value(args, &mut i, "--input-json")?.into());
            }
            "--account" => {
                account = Some(GmailAccount::parse(&next_flag_value(
                    args,
                    &mut i,
                    "--account",
                )?)?);
            }
            "--day" => {
                day = Some(CalendarDate::parse(&next_flag_value(
                    args, &mut i, "--day",
                )?)?)
            }
            "--json" => json = true,
            "-h" | "--help" => return Ok(Command::Help),
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown argument for receipt-report: {other}"
                )));
            }
        }
        i += 1;
    }
    let missing = |flag: &str| CliError::InvalidArgs(format!("receipt-report requires {flag}"));
    Ok(Command::ReceiptReport(ReceiptReportOptions {
        ledger_path: ledger_path.ok_or_else(|| missing("--ledger <applications.json>"))?,
        input_json: input_json.ok_or_else(|| missing("--input-json <gmail.json>"))?,
        account: account.ok_or_else(|| missing("--account <acct>"))?,
        day,
        json,
    }))
}

/// Builds the receipt report from files on disk. Reads only; writes nothing.
pub fn run_receipt_report(opts: &ReceiptReportOptions) -> Result<String, CliError> {
    let ledger_raw = read(&opts.ledger_path)?;
    let ledger: TrackerLedgerFile =
        serde_json::from_str(&ledger_raw).map_err(|source| CliError::ReceiptLedger {
            path: opts.ledger_path.clone(),
            source: StoreError::Json(source),
        })?;
    let opportunities = ledger
        .into_opportunities()
        .map_err(|source| CliError::ReceiptLedger {
            path: opts.ledger_path.clone(),
            source: StoreError::Domain(source),
        })?;
    let messages = parse_gmail_messages(&read(&opts.input_json)?, Some(&opts.account))?;
    let zone = CampaignTimeZone::AmericaPhoenix;
    let day = opts
        .day
        .clone()
        .unwrap_or_else(|| zone.date_at(now_unix_secs()));
    let report = reconcile_receipts(&opportunities, &messages, &day, zone);
    if opts.json {
        return serde_json::to_string_pretty(&report).map_err(CliError::EncodeReceiptReport);
    }
    Ok(render_text(&report))
}

fn read(path: &Path) -> Result<String, CliError> {
    fs::read_to_string(path).map_err(|source| CliError::ReadFile {
        path: path.to_path_buf(),
        source,
    })
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn render_text(report: &ReceiptReport) -> String {
    let c = report.counts;
    let mut out = format!(
        "RECEIPT REPORT {} ({}): records={} receipts={} with_receipt={} (paired={} by_count={}) \
         missing_receipt={} orphan_receipts={} ambiguous_receipts={} ambiguous_records={}\n",
        report.campaign_day,
        report.time_zone,
        c.records,
        c.receipts,
        c.matched + c.matched_by_count,
        c.matched,
        c.matched_by_count,
        c.missing_receipt,
        c.orphan_receipts,
        c.ambiguous_receipts,
        c.ambiguous_records,
    );
    for row in &report.missing_receipt {
        let _ = writeln!(
            out,
            "  NO RECEIPT  {} | {} | {} | {}",
            row.opportunity_id, row.company, row.role, row.ats
        );
    }
    for group in &report.matched_by_count {
        let ids: Vec<&str> = group
            .records
            .iter()
            .map(|r| r.opportunity_id.as_str())
            .collect();
        let _ = writeln!(
            out,
            "  BY COUNT    {} receipts for {}",
            group.receipts.len(),
            ids.join(", ")
        );
    }
    for receipt in &report.ambiguous {
        let ids: Vec<&str> = receipt.candidate_ids.iter().map(|id| id.as_str()).collect();
        let _ = writeln!(
            out,
            "  AMBIGUOUS   {} | {} | candidates: {}",
            receipt.receipt.received_at,
            receipt.receipt.subject,
            ids.join(", ")
        );
    }
    for receipt in &report.orphan_receipts {
        let _ = writeln!(
            out,
            "  NO RECORD   {} | {} | {}",
            receipt.received_at, receipt.subject, receipt.sender
        );
    }
    out.trim_end().to_owned()
}
