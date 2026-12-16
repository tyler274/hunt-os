#![forbid(unsafe_code)]

//! Normalizes saved Gmail JSON (Gmail MCP exports, Gmail API messages or sanitized
//! `RawInboundMessage` fixtures) into `RawInboundMessage`s. Pure and WASM-safe: the caller
//! reads the file, so this module never needs Gmail credentials.

use std::collections::BTreeMap;
use std::fmt;

use hunt_domain::CalendarDate;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::classifier::RawInboundMessage;

const SECS_PER_DAY: i64 = 86_400;

/// Errors raised while normalizing saved Gmail JSON.
#[derive(Debug, Error)]
pub enum GmailParseError {
    #[error("invalid Gmail JSON: {0}")]
    Json(#[source] serde_json::Error),
    #[error("expected a message, an array, or an object with a `messages` or `threads` array")]
    UnexpectedShape,
    #[error("message #{index} is not a valid RawInboundMessage: {source}")]
    InvalidRawMessage {
        index: usize,
        #[source]
        source: serde_json::Error,
    },
    #[error("message #{index} has no {field}")]
    MissingField { index: usize, field: &'static str },
    #[error("message #{index} has an unreadable date {value:?}")]
    InvalidDate { index: usize, value: String },
    #[error("invalid Gmail account {value:?} (expected local@domain)")]
    InvalidAccount { value: String },
    #[error("message #{index} comes from Gmail but no mailbox account was given; pass --account")]
    MissingAccount { index: usize },
}

/// Validated, lowercase mailbox address that owns a Gmail message ID.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct GmailAccount(String);

impl GmailAccount {
    pub fn parse(raw: &str) -> Result<Self, GmailParseError> {
        let normalized = raw.trim().to_ascii_lowercase();
        let valid = match normalized.split_once('@') {
            Some((local, domain)) => {
                !local.is_empty()
                    && domain.contains('.')
                    && !domain.contains('@')
                    && !normalized.contains(|c: char| c.is_whitespace() || c == ':')
            }
            None => false,
        };
        if valid {
            Ok(Self(normalized))
        } else {
            Err(GmailParseError::InvalidAccount {
                value: raw.to_owned(),
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for GmailAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for GmailAccount {
    type Error = GmailParseError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<GmailAccount> for String {
    fn from(value: GmailAccount) -> Self {
        value.0
    }
}

/// Canonical ingestion key shared by CLI and MCP inputs: `gmail:<account>:<gmail message id>`.
pub fn gmail_dedupe_key(account: &GmailAccount, gmail_message_id: &str) -> String {
    format!("gmail:{account}:{}", gmail_message_id.trim())
}

impl RawInboundMessage {
    /// Gmail message ID when `message_id` is a canonical `gmail:<account>:<id>` key.
    pub fn gmail_message_id(&self) -> Option<&str> {
        let rest = self.message_id.trim().strip_prefix("gmail:")?;
        let (account, id) = rest.split_once(':')?;
        (GmailAccount::parse(account).is_ok() && !id.is_empty()).then_some(id)
    }

    /// Every ID this message may already be stored under, canonical key first. Earlier ingestion
    /// stored the RFC 822 `Message-ID` header when present, else the bare Gmail message ID.
    pub fn dedupe_aliases(&self) -> Vec<String> {
        let mut aliases = Vec::new();
        let mut push = |id: &str| {
            let id = id.trim();
            if !id.is_empty() && !aliases.iter().any(|a: &String| a == id) {
                aliases.push(id.to_owned());
            }
        };
        push(&self.message_id);
        if let Some(id) = self.gmail_message_id() {
            push(id);
        }
        if let Some(id) = header_ci(&self.headers, "message-id") {
            push(id);
        }
        aliases
    }
}

/// Parses saved Gmail JSON into messages keyed by `account` plus Gmail message ID.
///
/// Accepts a single message, an array, `{ "messages": [...] }`, Gmail MCP `{ "threads": [...] }`
/// pages, or arrays of those pages. Gmail-format messages need `account` (or a per-message
/// `account` field); sanitized `RawInboundMessage` fixtures pass through unchanged.
pub fn parse_gmail_messages(
    raw_json: &str,
    account: Option<&GmailAccount>,
) -> Result<Vec<RawInboundMessage>, GmailParseError> {
    let root: Value = serde_json::from_str(raw_json).map_err(GmailParseError::Json)?;
    let mut items = Vec::new();
    collect_messages(&root, &mut items)?;
    items
        .into_iter()
        .enumerate()
        .map(|(index, item)| normalize_message(index, item, account))
        .collect()
}

fn collect_messages<'a>(value: &'a Value, out: &mut Vec<&'a Value>) -> Result<(), GmailParseError> {
    match value {
        Value::Array(items) => items
            .iter()
            .try_for_each(|item| collect_messages(item, out)),
        Value::Object(map) => {
            let mut is_container = false;
            for key in ["threads", "messages"] {
                if let Some(Value::Array(items)) = map.get(key) {
                    is_container = true;
                    for item in items {
                        collect_messages(item, out)?;
                    }
                }
            }
            if !is_container {
                out.push(value);
            }
            Ok(())
        }
        _ => Err(GmailParseError::UnexpectedShape),
    }
}

fn normalize_message(
    index: usize,
    item: &Value,
    account: Option<&GmailAccount>,
) -> Result<RawInboundMessage, GmailParseError> {
    if item.get("message_id").is_some() && item.get("from_address").is_some() {
        return serde_json::from_value(item.clone())
            .map_err(|source| GmailParseError::InvalidRawMessage { index, source });
    }

    let headers = payload_headers(item);
    let account = match str_field(item, &["account"]) {
        Some(raw) => GmailAccount::parse(raw)?,
        None => account
            .cloned()
            .ok_or(GmailParseError::MissingAccount { index })?,
    };
    let gmail_id = str_field(item, &["messageId", "id"])
        .ok_or(GmailParseError::MissingField { index, field: "id" })?;
    let sender = header_ci(&headers, "from")
        .or_else(|| str_field(item, &["sender", "from"]))
        .ok_or(GmailParseError::MissingField {
            index,
            field: "sender",
        })?;
    let from_address = with_display_name(sender, item);
    let reply_to = header_ci(&headers, "reply-to")
        .or_else(|| str_field(item, &["replyTo", "reply_to"]))
        .map(str::to_owned);
    let subject = header_ci(&headers, "subject")
        .or_else(|| str_field(item, &["subject"]))
        .unwrap_or("")
        .to_owned();
    let snippet = unescape_html(str_field(item, &["snippet"]).unwrap_or(""));
    let body_text = str_field(item, &["plaintextBody", "body_text"])
        .map(str::to_owned)
        .or_else(|| extract_payload_body(item.get("payload")))
        .unwrap_or_else(|| snippet.clone());

    let epoch = received_epoch(index, item, &headers)?;
    Ok(RawInboundMessage {
        message_id: gmail_dedupe_key(&account, gmail_id),
        from_address,
        reply_to,
        subject,
        snippet,
        body_text,
        received_at: format_utc_timestamp(epoch),
        received_at_epoch: epoch,
        headers,
    })
}

fn str_field<'a>(item: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .filter_map(|key| item.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .find(|value| !value.is_empty())
}

fn payload_headers(item: &Value) -> BTreeMap<String, String> {
    let mut headers = BTreeMap::new();
    let entries = item
        .get("payload")
        .and_then(|p| p.get("headers"))
        .and_then(Value::as_array);
    for header in entries.into_iter().flatten() {
        if let (Some(name), Some(value)) = (
            header.get("name").and_then(Value::as_str),
            header.get("value").and_then(Value::as_str),
        ) {
            headers.insert(name.to_owned(), value.to_owned());
        }
    }
    headers
}

fn header_ci<'a>(headers: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
}

/// Gmail MCP gives a bare `sender` plus `addressDisplayNames`; rebuild `Name <addr>` so the
/// classifier can read company names from ATS relay display names.
fn with_display_name(sender: &str, item: &Value) -> String {
    if sender.contains('<') {
        return sender.to_owned();
    }
    let display = item
        .get("addressDisplayNames")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|entry| {
            entry
                .get("emailAddress")
                .and_then(Value::as_str)
                .is_some_and(|addr| addr.trim().eq_ignore_ascii_case(sender))
        })
        .and_then(|entry| entry.get("displayName").and_then(Value::as_str))
        .map(str::trim)
        .filter(|name| !name.is_empty());
    match display {
        Some(name) => format!("{name} <{sender}>"),
        None => sender.to_owned(),
    }
}

fn received_epoch(
    index: usize,
    item: &Value,
    headers: &BTreeMap<String, String>,
) -> Result<u64, GmailParseError> {
    if let Some(internal) = item.get("internalDate") {
        let millis = internal
            .as_u64()
            .or_else(|| internal.as_str().and_then(|s| s.trim().parse::<u64>().ok()));
        return millis
            .map(|ms| ms / 1_000)
            .ok_or_else(|| GmailParseError::InvalidDate {
                index,
                value: internal.to_string(),
            });
    }
    if let Some(epoch) = item.get("received_at_epoch").and_then(Value::as_u64) {
        return Ok(epoch);
    }
    let raw = str_field(item, &["date", "received_at"])
        .or_else(|| header_ci(headers, "date"))
        .ok_or(GmailParseError::MissingField {
            index,
            field: "date",
        })?;
    parse_timestamp_epoch(raw)
        .and_then(|secs| u64::try_from(secs).ok())
        .ok_or_else(|| GmailParseError::InvalidDate {
            index,
            value: raw.to_owned(),
        })
}

/// Parses an RFC 3339 (`2026-12-15T17:14:00Z`, offsets, fractions) or RFC 2822
/// (`Tue, 15 Dec 2026 10:14:00 -0700`) timestamp into Unix seconds.
pub fn parse_timestamp_epoch(raw: &str) -> Option<i64> {
    parse_rfc3339(raw.trim()).or_else(|| parse_rfc2822(raw.trim()))
}

/// Formats Unix seconds as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn format_utc_timestamp(epoch: u64) -> String {
    let secs = i64::try_from(epoch).unwrap_or(i64::MAX);
    let date = CalendarDate::from_days_since_epoch(secs.div_euclid(SECS_PER_DAY));
    let in_day = secs.rem_euclid(SECS_PER_DAY);
    format!(
        "{date}T{:02}:{:02}:{:02}Z",
        in_day / 3_600,
        in_day % 3_600 / 60,
        in_day % 60
    )
}

fn parse_rfc3339(raw: &str) -> Option<i64> {
    let (date, rest) = raw.split_once(['T', 't'])?;
    let days = CalendarDate::parse(date).ok()?.days_since_epoch();
    let (clock, offset) = if let Some(clock) = rest.strip_suffix(['Z', 'z']) {
        (clock, 0)
    } else {
        let sign_at = rest.rfind(['+', '-'])?;
        (&rest[..sign_at], parse_offset(&rest[sign_at..])?)
    };
    let clock = clock.split('.').next()?;
    Some(days * SECS_PER_DAY + parse_clock(clock)? - offset)
}

fn parse_rfc2822(raw: &str) -> Option<i64> {
    let without_comment = raw.split('(').next()?.trim();
    let body = without_comment
        .split_once(',')
        .map_or(without_comment, |(_, rest)| rest.trim());
    let parts: Vec<&str> = body.split_whitespace().collect();
    let [day, month, year, clock, zone] = parts.as_slice() else {
        return None;
    };
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let month_lower = month.to_ascii_lowercase();
    let month = MONTHS.iter().position(|m| *m == month_lower)? + 1;
    let day: u8 = day.parse().ok()?;
    let year: u16 = year.parse().ok()?;
    let date = CalendarDate::parse(&format!("{year:04}-{month:02}-{day:02}")).ok()?;
    let offset = match zone.to_ascii_uppercase().as_str() {
        "GMT" | "UT" | "UTC" | "Z" => 0,
        other => parse_offset(other)?,
    };
    Some(date.days_since_epoch() * SECS_PER_DAY + parse_clock(clock)? - offset)
}

fn parse_clock(clock: &str) -> Option<i64> {
    let mut parts = clock.split(':');
    let hour: i64 = parts.next()?.parse().ok()?;
    let minute: i64 = parts.next()?.parse().ok()?;
    let second: i64 = match parts.next() {
        Some(raw) => raw.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some()
        || !(0..24).contains(&hour)
        || !(0..60).contains(&minute)
        || !(0..61).contains(&second)
    {
        return None;
    }
    Some(hour * 3_600 + minute * 60 + second)
}

/// Parses `+HH:MM`, `+HHMM` or `-HHMM` into seconds east of UTC.
fn parse_offset(raw: &str) -> Option<i64> {
    let sign = match raw.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let digits: String = raw[1..].chars().filter(|c| *c != ':').collect();
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hours: i64 = digits[..2].parse().ok()?;
    let minutes: i64 = digits[2..].parse().ok()?;
    Some(sign * (hours * 3_600 + minutes * 60))
}

fn unescape_html(raw: &str) -> String {
    raw.replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn extract_payload_body(payload: Option<&Value>) -> Option<String> {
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
    payload
        .get("parts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find_map(|part| extract_payload_body(Some(part)))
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
            bytes.push(u8::try_from(buf >> bits).ok()?);
            buf &= (1_u32 << bits) - 1;
        }
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ASHBY_NOREPLY: &str = concat!("no-reply", "@", "ashbyhq.com");

    fn account() -> GmailAccount {
        GmailAccount::parse(concat!("Candidate", "@", "Example.test")).expect("account")
    }

    #[test]
    fn gmail_mcp_thread_pages_normalize_with_canonical_keys() {
        let pages = json!([{
            "threads": [{
                "id": "thread-a",
                "messages": [{
                    "id": "msg-a1",
                    "threadId": "thread-a",
                    "sender": ASHBY_NOREPLY,
                    "addressDisplayNames": [
                        { "emailAddress": ASHBY_NOREPLY, "displayName": "Acme Robotics Hiring Team" }
                    ],
                    "subject": "Thanks for applying",
                    "snippet": "We&#39;ve received your application",
                    "plaintextBody": "Thank you for applying to Acme Robotics.",
                    "date": "2026-12-15T17:14:00Z",
                    "internalDate": "1797354840000"
                }]
            }],
            "nextPageToken": "page-2"
        }, {
            "messages": [{
                "messageId": "msg-b1",
                "sender": "no-reply@example.org",
                "subject": "Thank you for applying to Beta Labs",
                "date": "2026-12-16T06:59:59-00:00"
            }]
        }]);
        let messages =
            parse_gmail_messages(&pages.to_string(), Some(&account())).expect("parse pages");
        assert_eq!(messages.len(), 2);

        let first = &messages[0];
        assert_eq!(first.message_id, "gmail:candidate@example.test:msg-a1");
        assert_eq!(
            first.from_address,
            format!("Acme Robotics Hiring Team <{ASHBY_NOREPLY}>")
        );
        assert_eq!(first.snippet, "We've received your application");
        assert_eq!(first.body_text, "Thank you for applying to Acme Robotics.");
        assert_eq!(first.received_at, "2026-12-15T17:14:00Z");
        assert_eq!(first.received_at_epoch, 1_797_354_840);
        assert_eq!(first.gmail_message_id(), Some("msg-a1"));

        let second = &messages[1];
        assert_eq!(second.message_id, "gmail:candidate@example.test:msg-b1");
        assert_eq!(second.received_at, "2026-12-16T06:59:59Z");
        assert_eq!(second.body_text, "");
    }

    #[test]
    fn gmail_api_messages_keep_legacy_ids_as_aliases() {
        let api = json!({
            "id": "api-1",
            "internalDate": "1797354000000",
            "snippet": "Thanks for applying",
            "payload": {
                "headers": [
                    { "name": "From", "value": "Recruiting <jobs@example.org>" },
                    { "name": "Subject", "value": "Application received" },
                    { "name": "Message-ID", "value": "<rfc-1@example.org>" }
                ],
                "body": { "data": "VGhhbmtzIGZvciBhcHBseWluZw" }
            }
        });
        let messages = parse_gmail_messages(&api.to_string(), Some(&account())).expect("parse");
        let msg = &messages[0];
        assert_eq!(msg.message_id, "gmail:candidate@example.test:api-1");
        assert_eq!(msg.body_text, "Thanks for applying");
        assert_eq!(
            msg.dedupe_aliases(),
            vec![
                "gmail:candidate@example.test:api-1",
                "api-1",
                "<rfc-1@example.org>"
            ]
        );
    }

    #[test]
    fn missing_or_unreadable_dates_are_errors_not_defaults() {
        let missing = json!([{ "id": "m1", "sender": "a@example.org", "subject": "Hi" }]);
        assert!(matches!(
            parse_gmail_messages(&missing.to_string(), Some(&account())),
            Err(GmailParseError::MissingField {
                index: 0,
                field: "date"
            })
        ));
        let garbled = json!([{ "id": "m1", "sender": "a@example.org", "date": "yesterday" }]);
        assert!(matches!(
            parse_gmail_messages(&garbled.to_string(), Some(&account())),
            Err(GmailParseError::InvalidDate { index: 0, .. })
        ));
    }

    #[test]
    fn gmail_messages_require_an_account_and_sender() {
        let msg =
            json!([{ "id": "m1", "sender": "a@example.org", "date": "2026-12-15T00:00:00Z" }]);
        assert!(matches!(
            parse_gmail_messages(&msg.to_string(), None),
            Err(GmailParseError::MissingAccount { index: 0 })
        ));
        let no_sender = json!([{ "id": "m1", "date": "2026-12-15T00:00:00Z" }]);
        assert!(matches!(
            parse_gmail_messages(&no_sender.to_string(), Some(&account())),
            Err(GmailParseError::MissingField {
                field: "sender",
                ..
            })
        ));
        assert!(GmailAccount::parse("not-an-address").is_err());
        assert!(GmailAccount::parse("a:b@example.org").is_err());
        let fixture = RawInboundMessage {
            message_id: "legacy-1".to_owned(),
            from_address: String::new(),
            reply_to: None,
            subject: String::new(),
            snippet: String::new(),
            body_text: String::new(),
            received_at: String::new(),
            received_at_epoch: 0,
            headers: BTreeMap::new(),
        };
        assert_eq!(fixture.gmail_message_id(), None);
        assert_eq!(fixture.dedupe_aliases(), vec!["legacy-1"]);
    }

    #[test]
    fn timestamps_parse_rfc3339_and_rfc2822() {
        let utc = parse_timestamp_epoch("2026-12-15T17:14:00Z").expect("utc");
        assert_eq!(utc, 1_797_354_840);
        assert_eq!(
            parse_timestamp_epoch("2026-12-15T10:14:00.250-07:00"),
            Some(utc)
        );
        assert_eq!(
            parse_timestamp_epoch("Tue, 15 Dec 2026 10:14:00 -0700 (MST)"),
            Some(utc)
        );
        assert_eq!(parse_timestamp_epoch("15 Dec 2026 17:14:00 GMT"), Some(utc));
        assert_eq!(parse_timestamp_epoch("2026-12-15"), None);
        assert_eq!(format_utc_timestamp(1_797_354_840), "2026-12-15T17:14:00Z");
    }
}
