//! Static check that a built dashboard shell stays inside its Content Security Policy.
//!
//! The Leptos CSR shell is served with a meta CSP that forbids inline scripts and
//! styles. This module reads one HTML file and applies the same rules the build
//! gate used to apply with shell text tools, so a regression fails before the
//! bundle is published.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Directives the dashboard shell must declare without inline or eval sources.
const REQUIRED_DIRECTIVES: [&str; 2] = ["script-src", "style-src"];

/// Source tokens that would let a document execute or style itself inline.
const FORBIDDEN_SOURCES: [&str; 2] = ["'unsafe-inline'", "'unsafe-eval'"];

/// Result of a passing CSP check: the policy text the document declared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CspReport {
    pub policy: String,
}

/// Why a dashboard HTML file failed the CSP gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CspViolation {
    MissingPolicy { path: String },
    MissingDirective { directive: String },
    UnsafeSource { directive: String, value: String },
    InlineScript { path: String },
    InlineStyleOrHandler { path: String },
}

impl CspViolation {
    pub fn message(&self) -> String {
        match self {
            Self::MissingPolicy { path } => {
                format!("check-ui-csp: {path} has no Content-Security-Policy meta tag")
            }
            Self::MissingDirective { directive } => {
                format!("check-ui-csp: missing {directive}")
            }
            Self::UnsafeSource { directive, value } => {
                format!("check-ui-csp: {directive} allows unsafe sources: {value}")
            }
            Self::InlineScript { path } => {
                format!("check-ui-csp: inline <script> body in {path}")
            }
            Self::InlineStyleOrHandler { path } => {
                format!("check-ui-csp: inline style or event handler in {path}")
            }
        }
    }
}

/// Reads `path` and checks its CSP meta tag and static markup.
///
/// A clean file returns the declared policy. Gate violations are written to
/// stderr in the same wording as the former shell gate and returned as
/// [`CspCheckError::Violations`], so the CLI does not prefix them with `error:`.
pub fn run_check_ui_csp(path: &Path) -> Result<CspReport, CspCheckError> {
    let html = std::fs::read_to_string(path).map_err(|source| CspCheckError::Read {
        path: path.to_owned(),
        source,
    })?;
    let label = path.display().to_string();
    let violations = check_ui_csp(&html, &label);
    if violations.is_empty() {
        let policy = extract_policy(&html).expect("empty violations imply a policy");
        return Ok(CspReport { policy });
    }
    let mut stderr = io::stderr().lock();
    for violation in &violations {
        let _ = writeln!(stderr, "{}", violation.message());
    }
    Err(CspCheckError::Violations)
}

/// Failure from [`run_check_ui_csp`]. Violations are already printed.
#[derive(Debug)]
pub enum CspCheckError {
    Read { path: PathBuf, source: io::Error },
    Violations,
}

impl std::fmt::Display for CspCheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read { path, source } => {
                write!(
                    f,
                    "check-ui-csp: failed to read {}: {source}",
                    path.display()
                )
            }
            Self::Violations => Ok(()),
        }
    }
}

/// Applies the CSP gate to an HTML document. `path_label` is the path printed
/// in failure messages. Returns every violation, in gate order.
pub fn check_ui_csp(html: &str, path_label: &str) -> Vec<CspViolation> {
    let mut violations = Vec::new();
    match extract_policy(html) {
        None => violations.push(CspViolation::MissingPolicy {
            path: path_label.to_owned(),
        }),
        Some(policy) => violations.extend(policy_violations(&policy)),
    }
    if has_inline_script_body(html) {
        violations.push(CspViolation::InlineScript {
            path: path_label.to_owned(),
        });
    }
    if has_inline_style_or_handler(html) {
        violations.push(CspViolation::InlineStyleOrHandler {
            path: path_label.to_owned(),
        });
    }
    violations
}

fn policy_violations(policy: &str) -> Vec<CspViolation> {
    let mut violations = Vec::new();
    for directive in REQUIRED_DIRECTIVES {
        match directive_value(policy, directive) {
            None => violations.push(CspViolation::MissingDirective {
                directive: directive.to_owned(),
            }),
            Some(value) if contains_forbidden_source(&value) => {
                violations.push(CspViolation::UnsafeSource {
                    directive: directive.to_owned(),
                    value,
                });
            }
            Some(_) => {}
        }
    }
    violations
}

/// Pulls the `content` of the first CSP meta tag, matching the shell gate's
/// double-quoted `http-equiv` / `content` attribute order.
fn extract_policy(html: &str) -> Option<String> {
    const MARKER: &str = "http-equiv=\"Content-Security-Policy\" content=\"";
    let start = html.find(MARKER)? + MARKER.len();
    let rest = html.get(start..)?;
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

fn directive_value(policy: &str, directive: &str) -> Option<String> {
    let prefix = format!("{directive} ");
    policy
        .split(';')
        .map(str::trim)
        .find(|part| part.starts_with(&prefix))
        .map(str::to_owned)
}

fn contains_forbidden_source(value: &str) -> bool {
    FORBIDDEN_SOURCES.iter().any(|token| value.contains(token))
}

/// True when a `<script` tag has a body that is not only whitespace.
/// External scripts (`<script src="..."></script>`) and module shells whose
/// body is empty or whitespace pass.
fn has_inline_script_body(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find("<script") {
        let start = search_from + rel;
        let Some(tag_end_rel) = html[start..].find('>') else {
            return false;
        };
        let body_start = start + tag_end_rel + 1;
        let Some(body_end_rel) = lower[body_start..].find("</script") else {
            return false;
        };
        let body = &html[body_start..body_start + body_end_rel];
        if body.chars().any(|ch| !ch.is_whitespace()) {
            return true;
        }
        search_from = body_start + body_end_rel;
    }
    false
}

/// True when the document has a `<style` element, a ` style="` attribute, or
/// an ` on<event>="` handler. Comparison is case-insensitive, matching the
/// shell gate.
fn has_inline_style_or_handler(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    if lower.contains("<style ") || lower.contains("<style>") {
        return true;
    }
    if lower.contains(" style=\"") {
        return true;
    }
    has_event_handler(&lower)
}

fn has_event_handler(lower_html: &str) -> bool {
    let bytes = lower_html.as_bytes();
    let mut index = 0;
    while index + 5 < bytes.len() {
        if bytes[index] == b' ' && bytes[index + 1] == b'o' && bytes[index + 2] == b'n' {
            let mut cursor = index + 3;
            let mut letters = 0;
            while cursor < bytes.len() && bytes[cursor].is_ascii_lowercase() {
                letters += 1;
                cursor += 1;
            }
            if letters > 0
                && cursor + 1 < bytes.len()
                && bytes[cursor] == b'='
                && bytes[cursor + 1] == b'"'
            {
                return true;
            }
        }
        index += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAN: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta http-equiv="Content-Security-Policy" content="default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data:">
  <link rel="stylesheet" href="./pkg/hunt_ui.css">
  <script type="module" src="./boot.js"></script>
</head>
<body></body>
</html>
"#;

    #[test]
    fn accepts_the_leptos_shell_policy() {
        assert!(check_ui_csp(CLEAN, "index.html").is_empty());
    }

    #[test]
    fn wasm_unsafe_eval_is_not_unsafe_eval() {
        let html = CLEAN.replace("'wasm-unsafe-eval'", "'wasm-unsafe-eval' 'self'");
        assert!(check_ui_csp(&html, "index.html").is_empty());
    }

    #[test]
    fn rejects_a_missing_policy() {
        let html = CLEAN.replace(
            "  <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data:\">\n",
            "",
        );
        assert_eq!(
            check_ui_csp(&html, "dist/index.html"),
            vec![CspViolation::MissingPolicy {
                path: "dist/index.html".to_owned()
            }]
        );
    }

    #[test]
    fn rejects_a_missing_script_src() {
        let html = CLEAN.replace(" script-src 'self' 'wasm-unsafe-eval';", "");
        assert_eq!(
            check_ui_csp(&html, "index.html"),
            vec![CspViolation::MissingDirective {
                directive: "script-src".to_owned()
            }]
        );
    }

    #[test]
    fn rejects_unsafe_inline_and_unsafe_eval() {
        let html = CLEAN.replace("style-src 'self'", "style-src 'self' 'unsafe-inline'");
        let violations = check_ui_csp(&html, "index.html");
        assert_eq!(violations.len(), 1);
        assert!(matches!(
            &violations[0],
            CspViolation::UnsafeSource { directive, value }
                if directive == "style-src" && value.contains("'unsafe-inline'")
        ));

        let html = CLEAN.replace(
            "script-src 'self' 'wasm-unsafe-eval'",
            "script-src 'self' 'unsafe-eval'",
        );
        let violations = check_ui_csp(&html, "index.html");
        assert!(matches!(
            &violations[0],
            CspViolation::UnsafeSource { directive, .. } if directive == "script-src"
        ));
    }

    #[test]
    fn rejects_an_inline_script_body() {
        let html = CLEAN.replace(
            "<script type=\"module\" src=\"./boot.js\"></script>",
            "<script>window.__boot = true;</script>",
        );
        assert!(
            check_ui_csp(&html, "apps/ui/index.html").contains(&CspViolation::InlineScript {
                path: "apps/ui/index.html".to_owned()
            })
        );
    }

    #[test]
    fn allows_an_empty_or_whitespace_script_body() {
        let html = CLEAN.replace(
            "<script type=\"module\" src=\"./boot.js\"></script>",
            "<script type=\"module\" src=\"./boot.js\">\n  \n</script>",
        );
        assert!(check_ui_csp(&html, "index.html").is_empty());
    }

    #[test]
    fn rejects_inline_style_blocks_attributes_and_handlers() {
        let style_block = CLEAN.replace("</head>", "<style>body{color:red}</style></head>");
        assert!(check_ui_csp(&style_block, "index.html").contains(
            &CspViolation::InlineStyleOrHandler {
                path: "index.html".to_owned()
            }
        ));

        let style_attr = CLEAN.replace("<body>", "<body style=\"color:red\">");
        assert!(check_ui_csp(&style_attr, "index.html")
            .iter()
            .any(|v| matches!(v, CspViolation::InlineStyleOrHandler { .. })));

        let handler = CLEAN.replace("<body>", "<body onload=\"steal()\">");
        assert!(check_ui_csp(&handler, "index.html")
            .iter()
            .any(|v| matches!(v, CspViolation::InlineStyleOrHandler { .. })));
    }

    #[test]
    fn matches_the_shell_gate_on_quoted_attribute_text() {
        // The gate is textual, matching the shell check: a ` style="` or
        // ` on<event>="` sequence fails even inside a comment.
        let html = CLEAN.replace(
            "</body>",
            "<!-- style=\"in a comment\" onload=\"also\" --></body>",
        );
        assert!(check_ui_csp(&html, "index.html")
            .iter()
            .any(|v| matches!(v, CspViolation::InlineStyleOrHandler { .. })));

        let prose = CLEAN.replace("</body>", "do not use unsafe-eval in reviews</body>");
        assert!(check_ui_csp(&prose, "index.html").is_empty());
    }

    #[test]
    fn reports_every_independent_violation() {
        let html = "<html><body style=\"x\" onload=\"y\"><script>bad()</script></body></html>";
        let violations = check_ui_csp(html, "bad.html");
        assert!(violations
            .iter()
            .any(|v| matches!(v, CspViolation::MissingPolicy { .. })));
        assert!(violations
            .iter()
            .any(|v| matches!(v, CspViolation::InlineScript { .. })));
        assert!(violations
            .iter()
            .any(|v| matches!(v, CspViolation::InlineStyleOrHandler { .. })));
    }
}
