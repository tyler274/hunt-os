#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use hunt_comms::{
    classify_inbound_message, is_self_sent_message, parse_gmail_messages,
    reconcile_inbound_message_with_config, GmailAccount, RawInboundMessage, ReconcileConfig,
    ReconcileOutcome,
};
use hunt_domain::ApplicationStatus;
use hunt_store::SqliteStore;
use serde_json::Value;

use crate::CliError;

pub const DEFAULT_GMAIL_QUERY: &str = "in:inbox newer_than:14d";

/// Configuration for `hunt sync-gmail`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncGmailOptions {
    pub db_path: PathBuf,
    pub accounts: Vec<GmailAccount>,
    pub query: String,
    pub dry_run: bool,
    pub input_json: Option<PathBuf>,
}

/// Summary counters returned by `run_sync_gmail`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncGmailSummary {
    pub scanned: usize,
    pub reconciled: usize,
    pub duplicates: usize,
    pub filtered: usize,
    pub interviews: usize,
    pub threads: usize,
    pub dry_run: bool,
}

impl SyncGmailSummary {
    pub fn format_line(self) -> String {
        let prefix = if self.dry_run {
            "SYNC DRY-RUN"
        } else {
            "SYNC OK"
        };
        let mut line = format!(
            "{prefix}: scanned={} reconciled={} duplicates={} interviews={} threads={}",
            self.scanned, self.reconciled, self.duplicates, self.interviews, self.threads
        );
        if self.filtered > 0 {
            use std::fmt::Write as _;
            let _ = write!(line, " filtered={}", self.filtered);
        }
        line
    }
}

/// Runs `hunt sync-gmail` against either a sanitized JSON fixture (`--input-json`) or the local
/// `gmail` CLI (`readonly search` + `readonly get`, injecting `AGY_ACCOUNT` per `--account`).
pub fn run_sync_gmail(opts: &SyncGmailOptions) -> Result<SyncGmailSummary, CliError> {
    let messages = match opts.input_json.as_ref() {
        Some(path) => {
            let raw = fs::read_to_string(path).map_err(|source| CliError::ReadFile {
                path: path.clone(),
                source,
            })?;
            parse_messages_json(&raw, &opts.accounts)?
        }
        None => fetch_live_gmail_messages(&opts.accounts, &opts.query)?,
    };

    let self_addresses: BTreeSet<String> = opts
        .accounts
        .iter()
        .map(|a| a.as_str().to_owned())
        .collect();
    let reconcile_config = ReconcileConfig {
        self_addresses: self_addresses.clone(),
        ..ReconcileConfig::default()
    };

    let mut store = SqliteStore::open(&opts.db_path)?;
    let mut summary = SyncGmailSummary {
        scanned: messages.len(),
        dry_run: opts.dry_run,
        ..SyncGmailSummary::default()
    };

    if opts.dry_run {
        for msg in &messages {
            if store.has_any_email_message_id(&msg.dedupe_aliases())? {
                summary.duplicates += 1;
                continue;
            }
            if is_self_sent_message(msg, &self_addresses) {
                summary.filtered += 1;
                continue;
            }
            let classified = classify_inbound_message(msg);
            if classified.is_automated_bulk {
                summary.filtered += 1;
                continue;
            }
            summary.reconciled += 1;
            if classified.event.suggested_status() == Some(ApplicationStatus::Interview) {
                summary.interviews += 1;
            }
            if classified.is_recruiter_thread {
                summary.threads += 1;
            }
        }
        return Ok(summary);
    }

    for msg in &messages {
        match reconcile_inbound_message_with_config(&mut store, msg, &reconcile_config)
            .map_err(|err| CliError::InvalidArgs(format!("reconciliation failed: {err}")))?
        {
            ReconcileOutcome::DuplicateIgnored { .. } => {
                summary.duplicates += 1;
            }
            ReconcileOutcome::FilteredIgnored { .. } => {
                summary.filtered += 1;
            }
            ReconcileOutcome::Reconciled {
                updated_status,
                thread_id,
                interview_pack_generated,
                ..
            } => {
                summary.reconciled += 1;
                if interview_pack_generated || updated_status == Some(ApplicationStatus::Interview)
                {
                    summary.interviews += 1;
                }
                if thread_id.is_some() {
                    summary.threads += 1;
                }
            }
        }
    }

    Ok(summary)
}

/// Parses saved Gmail JSON (Gmail MCP pages, Gmail API messages or `RawInboundMessage`
/// fixtures) for `accounts`. Gmail-format messages are keyed by account plus Gmail message ID, so
/// exactly one account is needed unless each message carries its own `account` field.
pub fn parse_messages_json(
    raw_json: &str,
    accounts: &[GmailAccount],
) -> Result<Vec<RawInboundMessage>, CliError> {
    let account = match accounts {
        [only] => Some(only),
        _ => None,
    };
    Ok(parse_gmail_messages(raw_json, account)?)
}

fn fetch_live_gmail_messages(
    accounts: &[GmailAccount],
    query: &str,
) -> Result<Vec<RawInboundMessage>, CliError> {
    if accounts.is_empty() {
        return Err(CliError::InvalidArgs(
            "sync-gmail needs --account to key live messages by account and Gmail message ID"
                .to_owned(),
        ));
    }

    let mut all_messages = Vec::new();
    for account in accounts {
        let account_env = Some(account.as_str());
        let search_out = run_gmail_cli(account_env, &["readonly", "search", "--json", query])?;
        let search_val: Value = serde_json::from_str(&search_out).map_err(|err| {
            CliError::InvalidArgs(format!("failed to parse gmail search JSON: {err}"))
        })?;

        let ids = extract_message_ids(&search_val);
        for id in ids {
            let get_out = run_gmail_cli(account_env, &["readonly", "get", "--json", &id])?;
            all_messages.extend(parse_gmail_messages(&get_out, Some(account))?);
        }
    }
    Ok(all_messages)
}

fn run_gmail_cli(account: Option<&str>, args: &[&str]) -> Result<String, CliError> {
    let mut cmd = Command::new("gmail");
    cmd.args(args);
    if let Some(acct) = account {
        cmd.env("AGY_ACCOUNT", acct);
    }
    let output = cmd.output().map_err(|err| {
        CliError::InvalidArgs(format!(
            "failed to invoke local 'gmail' CLI ({err}); pass --input-json for offline fixtures"
        ))
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(CliError::InvalidArgs(format!(
            "gmail CLI failed (exit={:?}): {}",
            output.status.code(),
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn extract_message_ids(val: &Value) -> Vec<String> {
    let list = val
        .as_array()
        .or_else(|| val.get("messages").and_then(Value::as_array));
    let Some(items) = list else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            item.get("id")
                .and_then(Value::as_str)
                .or_else(|| item.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .collect()
}
