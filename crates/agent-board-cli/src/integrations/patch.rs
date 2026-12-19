#![forbid(unsafe_code)]
//! Additive, idempotent edits for the JSON, TOML, YAML, and Markdown files a
//! harness registration owns. A patch never removes a key it did not write.

use std::path::Path;

use super::{
    has_marker, registration_lacks_board, server_entry, toml_table, yaml_block, Kind, Registration,
};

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

pub fn plan(reg: &Registration, current: Option<&str>, board_db: &Path) -> Plan {
    let display = reg.path.display().to_string();
    match &reg.kind {
        Kind::Json { table } => plan_json(&display, table, current, board_db),
        Kind::Toml => plan_toml(&display, current, board_db),
        Kind::Yaml => plan_yaml(&display, current, board_db),
        Kind::Markdown { body } => plan_markdown(current, body),
    }
}

fn plan_json(display: &str, table: &str, current: Option<&str>, board_db: &Path) -> Plan {
    let entry = server_entry(table, board_db);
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
    if let Some(existing) = section.get(key) {
        let rendered = existing.to_string();
        if !registration_lacks_board(&rendered) {
            return Plan::Invalid {
                path_display: display.to_owned(),
                reason: format!("existing `{key}` entry differs; left untouched"),
            };
        }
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

fn plan_toml(display: &str, current: Option<&str>, board_db: &Path) -> Plan {
    let table = toml_table(board_db);
    let Some(text) = current else {
        return Plan::Write {
            path_display: display.to_owned(),
            next: table,
        };
    };
    if toml_has_table(text, board_db) {
        return Plan::Unchanged;
    }
    if !toml_well_formed(text) {
        return Plan::Invalid {
            path_display: display.to_owned(),
            reason: "existing file is not valid TOML".into(),
        };
    }
    if text.contains("[mcp_servers.agent_board]") {
        if registration_lacks_board(text) {
            return Plan::Write {
                path_display: display.to_owned(),
                next: replace_toml_table(text, &table),
            };
        }
        return Plan::Invalid {
            path_display: display.to_owned(),
            reason: "existing mcp_servers.agent_board table differs; left untouched".into(),
        };
    }
    let mut next = text.to_owned();
    if !next.ends_with('\n') {
        next.push('\n');
    }
    next.push('\n');
    next.push_str(&table);
    Plan::Write {
        path_display: display.to_owned(),
        next,
    }
}

fn replace_toml_table(text: &str, table: &str) -> String {
    let mut next = String::new();
    let mut skipping = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            skipping = trimmed == "[mcp_servers.agent_board]"
                || trimmed.starts_with("[mcp_servers.agent_board.");
        }
        if !skipping {
            next.push_str(line);
            next.push('\n');
        }
    }
    if !next.ends_with('\n') && !next.is_empty() {
        next.push('\n');
    }
    if !next.is_empty() && !next.ends_with("\n\n") {
        next.push('\n');
    }
    next.push_str(table);
    next
}

/// The registration table names the board path setup writes.
fn toml_has_table(text: &str, board_db: &Path) -> bool {
    let path = board_db.to_string_lossy();
    text.contains("[mcp_servers.agent_board]")
        && text.contains("command = \"agent-board\"")
        && text.contains("--board-db")
        && text.contains(path.as_ref())
        && text.contains("HUNT_BOARD_DB")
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

fn plan_yaml(display: &str, current: Option<&str>, board_db: &Path) -> Plan {
    let block = yaml_block(board_db);
    let Some(text) = current else {
        return Plan::Write {
            path_display: display.to_owned(),
            next: block,
        };
    };
    if yaml_has_server(text, board_db) {
        return Plan::Unchanged;
    }
    if yaml_has_server_name(text) && registration_lacks_board(text) {
        return Plan::Write {
            path_display: display.to_owned(),
            next: replace_yaml_server(text, &block),
        };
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
    next.push_str(&block);
    Plan::Write {
        path_display: display.to_owned(),
        next,
    }
}

fn yaml_has_server_name(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim();
        trimmed == "name: agent_board" || trimmed == "- name: agent_board"
    }) && text.contains("mcp_servers:")
}

fn yaml_has_server(text: &str, board_db: &Path) -> bool {
    let path = board_db.to_string_lossy();
    yaml_has_server_name(text)
        && text
            .lines()
            .any(|line| line.trim() == "command: agent-board")
        && text.contains("--board-db")
        && text.contains(path.as_ref())
        && text.contains("HUNT_BOARD_DB")
}

/// Replace only the `agent_board` list item. Other servers under `mcp_servers` stay.
fn replace_yaml_server(text: &str, block: &str) -> String {
    let item: Vec<&str> = block.lines().skip(1).collect();
    let mut next = String::new();
    let mut item_indent: Option<usize> = None;
    let mut replaced = false;
    for line in text.lines() {
        let indent = line.len() - line.trim_start().len();
        if let Some(start) = item_indent {
            let nested = indent > start || line.trim().is_empty();
            if nested {
                continue;
            }
            item_indent = None;
        }
        if line.trim() == "- name: agent_board" {
            if !replaced {
                for item_line in &item {
                    next.push_str(item_line);
                    next.push('\n');
                }
                replaced = true;
            }
            item_indent = Some(indent);
            continue;
        }
        next.push_str(line);
        next.push('\n');
    }
    if !replaced {
        if !next.is_empty() && !next.ends_with('\n') {
            next.push('\n');
        }
        next.push_str(block);
    }
    next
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
