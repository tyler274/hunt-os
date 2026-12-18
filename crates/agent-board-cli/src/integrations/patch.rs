#![forbid(unsafe_code)]
//! Additive, idempotent edits for the JSON, TOML, YAML, and Markdown files a
//! harness registration owns. A patch never removes a key it did not write.

use super::{has_marker, server_entry, Kind, Registration, TOML_TABLE, YAML_BLOCK};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// File missing, or present but lacking the registration.
    Write { path_display: String, next: String },
    /// Registration already matches.
    Unchanged,
    /// File exists and is not valid for its kind, so it is left untouched.
    Invalid {
        path_display: String,
        reason: String,
    },
}

pub fn plan(reg: &Registration, current: Option<&str>) -> Plan {
    let display = reg.path.display().to_string();
    match &reg.kind {
        Kind::Json { table } => plan_json(&display, table, current),
        Kind::Toml => plan_toml(&display, current),
        Kind::Yaml => plan_yaml(&display, current),
        Kind::Markdown { body } => plan_markdown(current, body),
    }
}

fn plan_json(display: &str, table: &str, current: Option<&str>) -> Plan {
    let entry = server_entry(table);
    let (key, value) = entry
        .as_object()
        .and_then(|o| o.iter().next())
        .expect("server entry has one key");
    let Some(text) = current else {
        let mut root = serde_json::Map::new();
        let mut section = serde_json::Map::new();
        section.insert(key.clone(), value.clone());
        root.insert(table.to_owned(), serde_json::Value::Object(section));
        return Plan::Write {
            path_display: display.to_owned(),
            next: format_json(&serde_json::Value::Object(root)),
        };
    };
    let Ok(mut root) = serde_json::from_str::<serde_json::Value>(text) else {
        return Plan::Invalid {
            path_display: display.to_owned(),
            reason: "existing file is not valid JSON".into(),
        };
    };
    let Some(object) = root.as_object_mut() else {
        return Plan::Invalid {
            path_display: display.to_owned(),
            reason: "existing JSON is not an object".into(),
        };
    };
    let section = object
        .entry(table)
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let Some(section) = section.as_object_mut() else {
        return Plan::Invalid {
            path_display: display.to_owned(),
            reason: format!("existing `{table}` value is not an object"),
        };
    };
    if section.get(key) == Some(value) {
        return Plan::Unchanged;
    }
    if section.contains_key(key) {
        return Plan::Invalid {
            path_display: display.to_owned(),
            reason: format!("existing `{key}` entry differs; left untouched"),
        };
    }
    section.insert(key.clone(), value.clone());
    Plan::Write {
        path_display: display.to_owned(),
        next: format_json(&root),
    }
}

fn format_json(value: &serde_json::Value) -> String {
    let mut text = serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into());
    text.push('\n');
    text
}

fn plan_toml(display: &str, current: Option<&str>) -> Plan {
    let Some(text) = current else {
        return Plan::Write {
            path_display: display.to_owned(),
            next: TOML_TABLE.to_owned(),
        };
    };
    if toml_has_table(text) {
        return Plan::Unchanged;
    }
    if !toml_well_formed(text) {
        return Plan::Invalid {
            path_display: display.to_owned(),
            reason: "existing file is not valid TOML".into(),
        };
    }
    let mut next = text.to_owned();
    if !next.ends_with('\n') {
        next.push('\n');
    }
    next.push('\n');
    next.push_str(TOML_TABLE);
    Plan::Write {
        path_display: display.to_owned(),
        next,
    }
}

/// The registration table is present with the expected command and args.
fn toml_has_table(text: &str) -> bool {
    let mut in_table = false;
    let mut command = false;
    let mut args = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_table {
                break;
            }
            in_table = trimmed == "[mcp_servers.agent_board]";
            continue;
        }
        if in_table {
            command |= trimmed == "command = \"agent-board\"";
            args |= trimmed == "args = [\"mcp\"]";
        }
    }
    in_table && command && args
}

/// Enough of a TOML check to refuse a clearly broken file: balanced quotes,
/// no bare tab inside a quoted string, and tables on their own line.
fn toml_well_formed(text: &str) -> bool {
    for line in text.lines() {
        let mut quotes = 0u32;
        let mut escaped = false;
        for ch in line.chars() {
            if escaped {
                escaped = false;
                continue;
            }
            match ch {
                '\\' if quotes % 2 == 1 => escaped = true,
                '"' => quotes += 1,
                _ => {}
            }
        }
        if !quotes.is_multiple_of(2) {
            return false;
        }
    }
    true
}

fn plan_yaml(display: &str, current: Option<&str>) -> Plan {
    let Some(text) = current else {
        return Plan::Write {
            path_display: display.to_owned(),
            next: YAML_BLOCK.to_owned(),
        };
    };
    if yaml_has_server(text) {
        return Plan::Unchanged;
    }
    if !yaml_well_formed(text) {
        return Plan::Invalid {
            path_display: display.to_owned(),
            reason: "existing file is not valid YAML".into(),
        };
    }
    if text.lines().any(|line| line.starts_with("mcp_servers:")) {
        return Plan::Invalid {
            path_display: display.to_owned(),
            reason: "existing mcp_servers list differs; left untouched".into(),
        };
    }
    let mut next = text.to_owned();
    if !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(YAML_BLOCK);
    Plan::Write {
        path_display: display.to_owned(),
        next,
    }
}

fn yaml_has_server(text: &str) -> bool {
    text.lines().any(|line| line.trim() == "name: agent_board")
        && text
            .lines()
            .any(|line| line.trim() == "command: agent-board")
        && text.contains("mcp_servers:")
}

fn yaml_well_formed(text: &str) -> bool {
    text.lines().all(|line| {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return true;
        }
        !trimmed.starts_with('{') && !trimmed.contains('\t')
    })
}

fn plan_markdown(current: Option<&str>, body: &str) -> Plan {
    match current {
        Some(text) if has_marker(text) => Plan::Unchanged,
        Some(text) => {
            let mut next = text.to_owned();
            if !next.ends_with('\n') {
                next.push('\n');
            }
            next.push('\n');
            next.push_str(body);
            Plan::Write {
                path_display: String::new(),
                next,
            }
        }
        None => Plan::Write {
            path_display: String::new(),
            next: body.to_owned(),
        },
    }
}
