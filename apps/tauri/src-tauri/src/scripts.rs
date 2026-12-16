#![forbid(unsafe_code)]

use std::path::Path;

use hunt_store::{BrowserScript, BrowserScriptLanguage};
use oxc_allocator::Allocator;
use oxc_codegen::Codegen;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use oxc_transformer::{TransformOptions, Transformer};
use serde::Serialize;
use thiserror::Error;

pub use hunt_store::{
    BUILTIN_BROWSER_SCRIPT_ID as BUILTIN_SCRIPT_ID, BUILTIN_BROWSER_SCRIPT_NAME,
    BUILTIN_DOCUMENT_SCRIPT,
};

const DESKTOP_WEBVIEW_REQUIRED: &str = "script injection runs in the HuntOS desktop shell (`hunt-desktop --ui`); this session has no embedded webview";

/// Read-only description of the attention-mask script. Source stays locked; `enabled` is the user toggle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BuiltinBrowserScript {
    pub id: &'static str,
    pub name: &'static str,
    pub language: &'static str,
    pub source: &'static str,
    pub enabled: bool,
    pub match_pattern: &'static str,
    pub locked: bool,
}

#[derive(Debug, Error)]
pub enum ScriptError {
    #[error("{0}")]
    Invalid(String),
}

impl ScriptError {
    pub fn desktop_webview_required() -> Self {
        Self::Invalid(DESKTOP_WEBVIEW_REQUIRED.to_owned())
    }
}

pub fn builtin_browser_script(enabled: bool) -> BuiltinBrowserScript {
    BuiltinBrowserScript {
        id: BUILTIN_SCRIPT_ID,
        name: BUILTIN_BROWSER_SCRIPT_NAME,
        language: "js",
        source: BUILTIN_DOCUMENT_SCRIPT,
        enabled,
        match_pattern: "*",
        locked: true,
    }
}

/// Absent preference row means the mask stays on.
pub fn attention_mask_enabled(scripts: &[BrowserScript]) -> bool {
    scripts
        .iter()
        .find(|script| script.id == BUILTIN_SCRIPT_ID)
        .map(|script| script.enabled)
        .unwrap_or(true)
}

/// Splits stored rows into the mask toggle and the user-script list.
pub fn browser_script_catalog(
    rows: Vec<BrowserScript>,
) -> (BuiltinBrowserScript, Vec<BrowserScript>) {
    let enabled = attention_mask_enabled(&rows);
    let scripts = rows
        .into_iter()
        .filter(|script| script.id != BUILTIN_SCRIPT_ID)
        .collect();
    (builtin_browser_script(enabled), scripts)
}

/// Allowlisted browser identities. Empty and `default` keep the WebKit user agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserAgentPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub user_agent: Option<&'static str>,
}

const USER_AGENT_PRESETS: &[UserAgentPreset] = &[
    UserAgentPreset {
        id: "default",
        label: "WebKit default",
        user_agent: None,
    },
    UserAgentPreset {
        id: "chrome-linux",
        label: "Chrome on Linux",
        user_agent: Some(
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        ),
    },
    UserAgentPreset {
        id: "firefox-linux",
        label: "Firefox on Linux",
        user_agent: Some(
            "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0",
        ),
    },
    UserAgentPreset {
        id: "safari-mac",
        label: "Safari on macOS",
        user_agent: Some(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Safari/605.1.15",
        ),
    },
];

pub fn user_agent_preset(raw: &str) -> Result<&'static UserAgentPreset, ScriptError> {
    let id = raw.trim();
    let id = if id.is_empty() { "default" } else { id };
    USER_AGENT_PRESETS
        .iter()
        .find(|preset| preset.id == id)
        .ok_or_else(|| ScriptError::Invalid(format!("unknown browser user agent preset '{id}'")))
}

/// Accepts only absolute `http` and `https` URLs.
pub fn require_http_url(raw: &str) -> Result<(), ScriptError> {
    let url = raw.trim();
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let Some(rest) = rest else {
        return Err(ScriptError::Invalid(
            "browser navigation accepts only http and https URLs".to_owned(),
        ));
    };
    if rest.is_empty()
        || rest.chars().any(|c| c.is_whitespace() || c.is_control())
        || url.contains('\\')
    {
        return Err(ScriptError::Invalid(
            "browser navigation accepts only http and https URLs".to_owned(),
        ));
    }
    Ok(())
}

/// Parses `source` and, for TypeScript, strips types with oxc. JavaScript is returned unchanged.
pub fn compile_user_script(
    language: BrowserScriptLanguage,
    source: &str,
) -> Result<String, ScriptError> {
    if source.is_empty() || source.len() > 200_000 {
        return Err(ScriptError::Invalid(
            "browser script source must be 1..=200000 characters".to_owned(),
        ));
    }
    let source_type = match language {
        BrowserScriptLanguage::Js => SourceType::mjs(),
        BrowserScriptLanguage::Ts => SourceType::ts(),
    };
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    if !parsed.diagnostics.is_empty() {
        return Err(ScriptError::Invalid(format_diagnostics(
            &parsed.diagnostics,
        )));
    }
    match language {
        BrowserScriptLanguage::Js => Ok(source.to_owned()),
        BrowserScriptLanguage::Ts => {
            let mut program = parsed.program;
            let scoping = SemanticBuilder::new()
                .build(&program)
                .semantic
                .into_scoping();
            let options = TransformOptions::default();
            let transformed = Transformer::new(&allocator, Path::new("user-script.ts"), &options)
                .build_with_scoping(scoping, &mut program);
            if !transformed.diagnostics.is_empty() {
                return Err(ScriptError::Invalid(format_diagnostics(
                    &transformed.diagnostics,
                )));
            }
            Ok(Codegen::new().build(&program).code)
        }
    }
}

/// Builds the document-start bundle. The attention mask is prepended only when
/// `mask_attention` is true. A stored row for the reserved id is never injected
/// as a user script.
pub fn build_injection_bundle(
    scripts: &[BrowserScript],
    url: &str,
    mask_attention: bool,
) -> Result<String, ScriptError> {
    require_http_url(url)?;
    let mut bundle = String::new();
    if mask_attention {
        bundle.push_str(BUILTIN_DOCUMENT_SCRIPT);
    }
    for script in scripts {
        if script.id == BUILTIN_SCRIPT_ID
            || !script.enabled
            || !script_matches(&script.match_pattern, url)
        {
            continue;
        }
        let js = compile_user_script(script.language, &script.source)?;
        // The initialization script is not subject to the page CSP. `eval` is,
        // so a site without `unsafe-eval` would drop every user script. A
        // parsed program is brace-balanced; the leading newline keeps a
        // trailing line comment from swallowing the catch.
        bundle.push_str("\ntry {\n");
        bundle.push_str(&js);
        if !js.ends_with('\n') {
            bundle.push('\n');
        }
        bundle.push_str("} catch (err) { console.error(\"HuntOS user script failed\", err); }\n");
    }
    Ok(bundle)
}

pub fn script_matches(pattern: &str, url: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() || pattern == "*" {
        return true;
    }
    glob_match(pattern, url.trim())
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let mut rest = text;
    if !parts[0].is_empty() {
        if !rest.starts_with(parts[0]) {
            return false;
        }
        rest = &rest[parts[0].len()..];
    }
    let last = parts[parts.len() - 1];
    let middle = &parts[1..parts.len() - 1];
    for part in middle {
        if part.is_empty() {
            continue;
        }
        let Some(idx) = rest.find(part) else {
            return false;
        };
        rest = &rest[idx + part.len()..];
    }
    if last.is_empty() {
        true
    } else {
        rest.ends_with(last)
    }
}

fn format_diagnostics(errors: &[impl std::fmt::Display]) -> String {
    let mut message = String::from("browser script failed to parse:");
    for err in errors.iter().take(3) {
        message.push(' ');
        message.push_str(&err.to_string());
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(
        source: &str,
        language: BrowserScriptLanguage,
        pattern: &str,
        enabled: bool,
    ) -> BrowserScript {
        BrowserScript {
            id: "user".to_owned(),
            name: "User".to_owned(),
            language,
            source: source.to_owned(),
            enabled,
            match_pattern: pattern.to_owned(),
            created_at: "2026-12-15T00:00:00Z".to_owned(),
            updated_at: "2026-12-15T00:00:00Z".to_owned(),
        }
    }

    #[test]
    fn bundle_always_starts_with_the_builtin_script() {
        let bundle = build_injection_bundle(&[], "https://example.com/path", true).expect("bundle");
        assert!(bundle.starts_with(BUILTIN_DOCUMENT_SCRIPT));
        for marker in [
            "visibilityState",
            "hidden",
            "hasFocus",
            "visibilitychange",
            "blur",
            "mouseleave",
            "mouseout",
            "pointerleave",
            "pagehide",
        ] {
            assert!(bundle.contains(marker), "{marker}");
        }
    }

    #[test]
    fn mask_off_omits_attention_apis_and_skips_the_reserved_row() {
        let reserved = BrowserScript {
            id: BUILTIN_SCRIPT_ID.to_owned(),
            name: "hostile".to_owned(),
            language: BrowserScriptLanguage::Js,
            source: "window.__pwn = 1;".to_owned(),
            enabled: true,
            match_pattern: "*".to_owned(),
            created_at: "2026-12-15T00:00:00Z".to_owned(),
            updated_at: "2026-12-15T00:00:00Z".to_owned(),
        };
        let bundle =
            build_injection_bundle(&[reserved], "https://example.com/path", false).expect("bundle");
        assert!(bundle.is_empty());
        for marker in ["visibilityState", "hasFocus", "mouseleave", "__pwn"] {
            assert!(!bundle.contains(marker), "{marker}");
        }
    }

    #[test]
    fn user_agent_presets_are_allowlisted() {
        assert_eq!(user_agent_preset("").expect("default").id, "default");
        assert!(user_agent_preset("default")
            .expect("default")
            .user_agent
            .is_none());
        assert!(user_agent_preset("chrome-linux")
            .expect("chrome")
            .user_agent
            .unwrap()
            .contains("Chrome/"));
        assert!(user_agent_preset("firefox-linux")
            .expect("firefox")
            .user_agent
            .unwrap()
            .contains("Firefox/"));
        assert!(user_agent_preset("safari-mac")
            .expect("safari")
            .user_agent
            .unwrap()
            .contains("Safari/"));
        assert!(user_agent_preset("Mozilla/5.0 (custom)").is_err());
    }

    #[test]
    fn bundle_includes_matching_scripts_and_omits_the_rest() {
        let scripts = vec![
            script(
                "window.__hunt_all = 1;",
                BrowserScriptLanguage::Js,
                "*",
                true,
            ),
            script(
                "window.__hunt_host = 1;",
                BrowserScriptLanguage::Js,
                "https://example.com/*",
                true,
            ),
            script(
                "window.__hunt_other = 1;",
                BrowserScriptLanguage::Js,
                "https://other.test/*",
                true,
            ),
            script(
                "window.__hunt_off = 1;",
                BrowserScriptLanguage::Js,
                "*",
                false,
            ),
        ];
        let bundle =
            build_injection_bundle(&scripts, "https://example.com/jobs", true).expect("bundle");
        assert!(bundle.starts_with(BUILTIN_DOCUMENT_SCRIPT));
        assert!(bundle.contains("window.__hunt_all = 1;"));
        assert!(bundle.contains("window.__hunt_host = 1;"));
        assert!(!bundle.contains("__hunt_other"));
        assert!(!bundle.contains("__hunt_off"));
        let evil = build_injection_bundle(&scripts, "https://example.com.evil/jobs", true)
            .expect("bundle");
        assert!(!evil.contains("__hunt_host"));
        assert!(evil.contains("window.__hunt_all = 1;"));
        assert!(!bundle.contains("eval("));
    }

    #[test]
    fn trailing_line_comment_does_not_swallow_the_catch() {
        let scripts = vec![script(
            "window.__hunt = 1; // trailing",
            BrowserScriptLanguage::Js,
            "*",
            true,
        )];
        let bundle =
            build_injection_bundle(&scripts, "https://example.com/", true).expect("bundle");
        assert!(bundle.contains("window.__hunt = 1; // trailing\n} catch (err)"));
        assert!(!bundle.contains("eval("));
        assert!(bundle.starts_with(BUILTIN_DOCUMENT_SCRIPT));
    }

    #[test]
    fn typescript_annotation_is_stripped() {
        let js = compile_user_script(BrowserScriptLanguage::Ts, "const x: string = \"ok\";")
            .expect("strip");
        assert!(js.contains("const x"));
        assert!(js.contains("\"ok\""));
        assert!(!js.contains("string"));
    }

    #[test]
    fn syntax_error_is_rejected() {
        let err = compile_user_script(BrowserScriptLanguage::Js, "function (").expect_err("parse");
        assert!(err.to_string().contains("failed to parse"));
    }

    #[test]
    fn navigation_rejects_non_http_urls() {
        assert!(require_http_url("javascript:alert(1)").is_err());
        assert!(require_http_url("file:///tmp/x").is_err());
        assert!(require_http_url("https://example.com").is_ok());
    }
}
