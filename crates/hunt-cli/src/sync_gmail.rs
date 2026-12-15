#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use hunt_comms::{
    classify_inbound_message, is_self_sent_message, reconcile_inbound_message_with_config,
    RawInboundMessage, ReconcileConfig, ReconcileOutcome,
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
    pub accounts: Vec<String>,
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
            parse_messages_json(&raw)?
        }
        None => fetch_live_gmail_messages(&opts.accounts, &opts.query)?,
    };

    let self_addresses: BTreeSet<String> = opts
        .accounts
        .iter()
        .map(|a| a.trim().to_ascii_lowercase())
        .filter(|a| !a.is_empty())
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
            if !msg.message_id.trim().is_empty() && store.has_email_message_id(&msg.message_id)? {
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

/// Parses sanitized fixture JSON into `Vec<RawInboundMessage>`, accepting either direct
/// `RawInboundMessage` objects or raw Gmail API JSON messages (`id`, `payload.headers`, `snippet`).
pub fn parse_messages_json(raw_json: &str) -> Result<Vec<RawInboundMessage>, CliError> {
    let parsed: Value = serde_json::from_str(raw_json)
        .map_err(|err| CliError::InvalidArgs(format!("invalid sync-gmail JSON: {err}")))?;

    let items = if let Some(arr) = parsed.as_array() {
        arr.as_slice()
    } else if let Some(arr) = parsed.get("messages").and_then(Value::as_array) {
        arr.as_slice()
    } else {
        return Err(CliError::InvalidArgs(
            "expected JSON array of messages or object with 'messages' array".to_owned(),
        ));
    };

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(normalize_message_value(item)?);
    }
    Ok(out)
}

fn fetch_live_gmail_messages(
    accounts: &[String],
    query: &str,
) -> Result<Vec<RawInboundMessage>, CliError> {
    let account_slots: Vec<Option<&str>> = if accounts.is_empty() {
        vec![None]
    } else {
        accounts.iter().map(|s| Some(s.as_str())).collect()
    };

    let mut all_messages = Vec::new();
    for account in account_slots {
        let search_out = run_gmail_cli(account, &["readonly", "search", "--json", query])?;
        let search_val: Value = serde_json::from_str(&search_out).map_err(|err| {
            CliError::InvalidArgs(format!("failed to parse gmail search JSON: {err}"))
        })?;

        let ids = extract_message_ids(&search_val);
        for id in ids {
            let get_out = run_gmail_cli(account, &["readonly", "get", "--json", &id])?;
            let get_val: Value = serde_json::from_str(&get_out).map_err(|err| {
                CliError::InvalidArgs(format!("failed to parse gmail get JSON for {id}: {err}"))
            })?;
            all_messages.push(normalize_message_value(&get_val)?);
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

fn normalize_message_value(item: &Value) -> Result<RawInboundMessage, CliError> {
    if item.get("message_id").is_some() && item.get("from_address").is_some() {
        return serde_json::from_value::<RawInboundMessage>(item.clone()).map_err(|err| {
            CliError::InvalidArgs(format!("invalid RawInboundMessage JSON: {err}"))
        });
    }

    // Raw Gmail API message JSON (`id`, `snippet`, `internalDate`, `payload.headers`, `payload.body`)
    let mut headers = BTreeMap::new();
    if let Some(hdr_arr) = item
        .get("payload")
        .and_then(|p| p.get("headers"))
        .and_then(Value::as_array)
    {
        for h in hdr_arr {
            if let (Some(name), Some(value)) = (
                h.get("name").and_then(Value::as_str),
                h.get("value").and_then(Value::as_str),
            ) {
                headers.insert(name.to_owned(), value.to_owned());
            }
        }
    }

    let message_id = header_ci(&headers, "message-id")
        .map(str::to_owned)
        .or_else(|| item.get("id").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default();

    let from_address = header_ci(&headers, "from")
        .or_else(|| item.get("from").and_then(Value::as_str))
        .unwrap_or("")
        .to_owned();
    let reply_to = header_ci(&headers, "reply-to")
        .or_else(|| item.get("reply_to").and_then(Value::as_str))
        .map(str::to_owned);
    let subject = header_ci(&headers, "subject")
        .or_else(|| item.get("subject").and_then(Value::as_str))
        .unwrap_or("")
        .to_owned();
    let snippet = item
        .get("snippet")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let received_at = header_ci(&headers, "date")
        .or_else(|| item.get("received_at").and_then(Value::as_str))
        .unwrap_or("2026-12-15T00:00:00Z")
        .to_owned();

    let received_at_epoch = item
        .get("received_at_epoch")
        .and_then(Value::as_u64)
        .or_else(|| {
            item.get("internalDate")
                .and_then(Value::as_str)
                .and_then(|ms| ms.parse::<u64>().ok())
                .map(|ms| ms / 1000)
        })
        .unwrap_or(0);

    let body_text = item
        .get("body_text")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| extract_gmail_body(item.get("payload")))
        .unwrap_or_else(|| snippet.clone());

    Ok(RawInboundMessage {
        message_id,
        from_address,
        reply_to,
        subject,
        snippet,
        body_text,
        received_at,
        received_at_epoch,
        headers,
    })
}

fn header_ci<'a>(headers: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

fn extract_gmail_body(payload: Option<&Value>) -> Option<String> {
    let payload = payload?;
    if let Some(data) = payload
        .get("body")
        .and_then(|b| b.get("data"))
        .and_then(Value::as_str)
    {
        if let Some(decoded) = decode_base64url_utf8(data) {
            if !decoded.trim().is_empty() {
                return Some(decoded);
            }
        }
    }
    if let Some(parts) = payload.get("parts").and_then(Value::as_array) {
        for part in parts {
            if let Some(text) = extract_gmail_body(Some(part)) {
                return Some(text);
            }
        }
    }
    None
}

fn decode_base64url_utf8(encoded: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(encoded.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in encoded.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((buf >> bits) as u8);
            buf &= (1_u32 << bits) - 1;
        }
    }
    String::from_utf8(bytes).ok()
}
