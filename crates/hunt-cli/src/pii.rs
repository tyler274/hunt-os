//! Repository scan that refuses personal contact details and token-shaped secrets.
//!
//! The four patterns are the Python scan from `run_zero_pii_check`, including
//! the negative lookaheads. `regex` cannot express `(?!)`, so this module uses
//! `fancy-regex`. The email exemption also covers `example.invalid`, which
//! CI's copy of the same pattern included; this command is the gate both
//! scripts call. A file is skipped when its suffix is binary or a lockfile,
//! or when its bytes are not UTF-8. The scan reads the git index and the
//! working tree; it does not rewrite files.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use fancy_regex::Regex;

/// The four patterns from `run_zero_pii_check`, byte for byte.
///
/// The street pattern is compiled with `(?i)` because the Python scan passes
/// `re.IGNORECASE` only for that one. `regex` cannot express the `(?!...)`
/// exemptions, so these stay on `fancy-regex`.
const EMAIL_PATTERN: &str = r"\b[A-Za-z0-9._%+-]+@(?!example\.(?:com|org|net|test|invalid)\b|(?:2x|3x)\.(?:png|jpg|jpeg|webp)\b)[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b";
const PHONE_PATTERN: &str = r"(?:\+?1[-.\s])?\((?!555\))\d{3}\)[-.\s]?\d{3}[-.\s]\d{4}|\b(?:\+1[-.\s])?(?!555[-.\s])\d{3}[-.\s]\d{3}[-.\s]\d{4}\b";
const STREET_PATTERN: &str = r"\b\d{2,5}\s+(?:[NSEW]\.?\s+)?[A-Za-z0-9.\s]{2,32}\s+(?:Street|St\.?|Avenue|Ave\.?|Boulevard|Blvd\.?|Road|Rd\.?|Drive|Dr\.?|Lane|Ln\.?|Way|Court|Ct\.?|Parkway|Pkwy\.?)\b";
const SECRET_PATTERN: &str = r"\b(?:ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|sk-[A-Za-z0-9]{20,}|AIza[A-Za-z0-9_-]{20,})\b";

/// Suffixes the Python scan never opens.
const SKIPPED_SUFFIXES: [&str; 7] = [".png", ".jpg", ".jpeg", ".pdf", ".wasm", ".ico", ".lock"];

/// One match the scan would print.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PiiFinding {
    pub path: String,
    pub line: usize,
    pub label: &'static str,
    pub matched: String,
}

impl PiiFinding {
    /// `path:line: label ('matched')`, matching Python's `repr` of a one-line ASCII match.
    pub(crate) fn format_line(&self) -> String {
        format!(
            "{}:{}: {} ({})",
            self.path,
            self.line,
            self.label,
            python_repr(&self.matched)
        )
    }
}

/// Outcome of a clean scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PiiReport {
    pub scanned: usize,
}

impl PiiReport {
    pub(crate) fn format_line(&self) -> String {
        format!(
            "Zero-PII check OK ({} text file(s) scanned, 0 findings).",
            self.scanned
        )
    }
}

/// Why [`run_check_pii`] failed. Findings are already written to stderr.
#[derive(Debug)]
pub(crate) enum PiiCheckError {
    Git { detail: String },
    Io { path: PathBuf, source: io::Error },
    Findings,
}

impl std::fmt::Display for PiiCheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Git { detail } => write!(f, "check-pii: {detail}"),
            Self::Io { path, source } => {
                write!(f, "check-pii: failed to read {}: {source}", path.display())
            }
            Self::Findings => Ok(()),
        }
    }
}

/// Lists tracked and untracked (not gitignored) files and scans them.
///
/// A clean tree returns the number of text files scanned. Findings are written
/// to stderr in the Python wording and returned as [`PiiCheckError::Findings`].
pub(crate) fn run_check_pii(root: &Path) -> Result<PiiReport, PiiCheckError> {
    let files = git_ls_files(root)?;
    scan_files(root, &files)
}

/// Applies the four patterns to an in-memory file list. `root` is prepended
/// when a path is relative. Used by the CLI and by tests that do not need git.
pub(crate) fn scan_files(root: &Path, files: &[PathBuf]) -> Result<PiiReport, PiiCheckError> {
    let patterns = patterns();
    let mut findings = Vec::new();
    let mut scanned = 0usize;
    for relative in files {
        let path = if relative.is_absolute() {
            relative.clone()
        } else {
            root.join(relative)
        };
        if !path.is_file() {
            continue;
        }
        if has_skipped_suffix(&path) {
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|source| PiiCheckError::Io {
            path: path.clone(),
            source,
        })?;
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        scanned += 1;
        let display = display_path(root, relative);
        findings.extend(scan_text(&display, text, &patterns));
    }
    if findings.is_empty() {
        return Ok(PiiReport { scanned });
    }
    let mut stderr = io::stderr().lock();
    let _ = writeln!(stderr, "Zero-PII check FAILED:");
    for finding in &findings {
        let _ = writeln!(stderr, "  - {}", finding.format_line());
    }
    Err(PiiCheckError::Findings)
}

/// Every match in `text`, in file order then pattern order.
pub(crate) fn scan_text(path_label: &str, text: &str, patterns: &PiiPatterns) -> Vec<PiiFinding> {
    let mut findings = Vec::new();
    // `splitlines` drops a trailing newline, so a file that ends in `\n` does
    // not gain an empty extra line.
    for (lineno, line) in text.split_inclusive('\n').enumerate() {
        let line = line.trim_end_matches(['\n', '\r']);
        for pattern in patterns.iter() {
            if let Some(matched) = first_match(&pattern.regex, line) {
                findings.push(PiiFinding {
                    path: path_label.to_owned(),
                    line: lineno + 1,
                    label: pattern.label,
                    matched,
                });
            }
        }
    }
    findings
}

/// The four compiled patterns, in the order the Python scan reports them.
pub(crate) struct PiiPatterns {
    email: Compiled,
    phone: Compiled,
    street: Compiled,
    secret: Compiled,
}

struct Compiled {
    label: &'static str,
    regex: Regex,
}

impl PiiPatterns {
    fn iter(&self) -> impl Iterator<Item = &Compiled> {
        [&self.email, &self.phone, &self.street, &self.secret].into_iter()
    }
}

pub(crate) fn patterns() -> PiiPatterns {
    PiiPatterns {
        email: compile("email address", EMAIL_PATTERN, false),
        phone: compile("US phone number", PHONE_PATTERN, false),
        street: compile("street address", STREET_PATTERN, true),
        secret: compile("secret/token prefix", SECRET_PATTERN, false),
    }
}

fn compile(label: &'static str, pattern: &str, ignore_case: bool) -> Compiled {
    let source = if ignore_case {
        format!("(?i){pattern}")
    } else {
        pattern.to_owned()
    };
    Compiled {
        label,
        regex: Regex::new(&source).expect("zero-PII pattern compiles"),
    }
}

fn first_match(regex: &Regex, line: &str) -> Option<String> {
    regex
        .find(line)
        .expect("zero-PII pattern search")
        .map(|m| m.as_str().to_owned())
}

fn git_ls_files(root: &Path) -> Result<Vec<PathBuf>, PiiCheckError> {
    let output = Command::new("git")
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .current_dir(root)
        .output()
        .map_err(|source| PiiCheckError::Git {
            detail: format!("failed to run git ls-files: {source}"),
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(PiiCheckError::Git {
            detail: format!("git ls-files failed: {}", stderr.trim()),
        });
    }
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|item| !item.is_empty())
        .map(|item| PathBuf::from(String::from_utf8_lossy(item).into_owned()))
        .collect())
}

fn has_skipped_suffix(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    SKIPPED_SUFFIXES
        .iter()
        .any(|suffix| lower.ends_with(suffix))
}

fn display_path(root: &Path, relative: &Path) -> String {
    if relative.is_absolute() {
        relative
            .strip_prefix(root)
            .unwrap_or(relative)
            .display()
            .to_string()
    } else {
        relative.display().to_string()
    }
}

/// Python `repr` of a `str` that contains no backslash, quote, or non-ASCII.
/// Matches are single-line ASCII from the patterns above.
fn python_repr(matched: &str) -> String {
    format!("'{matched}'")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An address the scanner flags. Built at runtime so this file stays clean.
    fn sample_email() -> String {
        format!("{}@personal.test", ["ada"].join(""))
    }

    fn sample_street() -> String {
        format!("1600 Market {}", "Street")
    }

    fn sample_secret(prefix: &str) -> String {
        format!("{prefix}{}", "abcdefghijklmnopqrst")
    }

    fn finding_labels(text: &str) -> Vec<&'static str> {
        scan_text("fixture.txt", text, &patterns())
            .into_iter()
            .map(|finding| finding.label)
            .collect()
    }

    #[test]
    fn clean_text_has_no_findings() {
        let text = "HuntOS keeps private state local.\nSee docs/architecture.md for the gate.\n";
        assert!(scan_text("notes.md", text, &patterns()).is_empty());
    }

    #[test]
    fn personal_email_is_a_finding() {
        // The local part is split so this source file stays clean under the
        // same scan. The scanned text is a normal address.
        let local = ["ada", "lovelace"].join(".");
        let findings = scan_text(
            "notes.md",
            &format!("reach the operator at {local}@personal.test today\n"),
            &patterns(),
        );
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].label, "email address");
        assert_eq!(findings[0].line, 1);
        assert_eq!(findings[0].path, "notes.md");
        assert!(findings[0].matched.contains('@'));
        assert!(!findings[0].format_line().contains("success"));
    }

    #[test]
    fn us_phone_street_and_token_prefixes_are_findings() {
        // The exemption is the area code, not a 555 exchange. One match per
        // pattern per line, matching Python `re.search`.
        let phone = finding_labels(&format!(
            "call (415) 555-{tail} or 415-555-{tail}\n",
            tail = "0199"
        ));
        assert_eq!(phone, ["US phone number"]);
        assert!(finding_labels(&format!(
            "call (555) 010-{tail} or 555-010-{tail}\n",
            tail = "0199"
        ))
        .is_empty());

        let phone = finding_labels(&format!("desk (415) 201-{tail}\n", tail = "0199"));
        assert_eq!(phone, ["US phone number"]);

        let street = finding_labels(&format!(
            "ship to 1600 Amphitheatre {kind} today\n",
            kind = "Parkway"
        ));
        assert_eq!(street, ["street address"]);

        let body = "abcdefghijklmnopqrst";
        let tokens = finding_labels(&format!(
            "ghp_{body}\ngithub_pat_{body}\nsk-{body}\nAIza{body}\n"
        ));
        assert_eq!(
            tokens,
            [
                "secret/token prefix",
                "secret/token prefix",
                "secret/token prefix",
                "secret/token prefix"
            ]
        );
    }

    #[test]
    fn exemptions_are_not_findings() {
        let reserved = ["invalid"].join("");
        let text = format!(
            "\
docs live at user@example.com and user@example.org
also user@example.net user@example.test user@example.{reserved}
asset hero@2x.png hero@3x.jpg hero@3x.jpeg hero@2x.webp
call (555) 010-0100 or 555-010-0100 or +1 555-010-0100
"
        );
        assert!(
            scan_text("ok.md", &text, &patterns()).is_empty(),
            "exemptions must match the Python scan"
        );
    }

    #[test]
    fn each_pattern_names_the_file_line_and_label() {
        let samples = [
            (
                "notes/contact.md",
                format!("reach {} today\n", sample_email()),
                "email address",
            ),
            (
                "notes/phone.md",
                format!("desk (415) 201-{tail}\n", tail = "0199"),
                "US phone number",
            ),
            (
                "notes/where.md",
                format!("{}\n", sample_street()),
                "street address",
            ),
            (
                "notes/token.md",
                format!("ghp_{body}\n", body = "abcdefghijklmnopqrst"),
                "secret/token prefix",
            ),
        ];
        let compiled = patterns();
        for (path, text, label) in samples {
            let hits = scan_text(path, &text, &compiled);
            assert_eq!(hits.len(), 1, "{path}");
            let rendered = hits[0].format_line();
            assert!(
                rendered.starts_with(&format!("{path}:1: {label} (")),
                "{rendered}"
            );
            assert!(!rendered.contains("Zero-PII check OK"));
        }
    }

    #[test]
    fn street_address_is_case_insensitive_and_example_exemption_is_not() {
        let compiled = patterns();
        assert_eq!(
            scan_text("a.md", &sample_street().to_ascii_lowercase(), &compiled).len(),
            1
        );
        // The character class accepts either case, matching Python `re` without IGNORECASE.
        let mixed = sample_email().replace("personal", "Personal");
        assert_eq!(scan_text("a.md", &mixed, &compiled).len(), 1, "{mixed}");
        // The example-domain exemption is case-sensitive, same as the Python scan.
        // Both addresses are assembled at runtime so this source file stays clean.
        let exempt = format!("user@example.{}", "com");
        assert!(scan_text("a.md", &exempt, &compiled).is_empty(), "{exempt}");
        let capitalized = format!("user@{}example.{}", "E", "com");
        assert_eq!(scan_text("a.md", &capitalized, &compiled).len(), 1);
    }

    #[test]
    fn skipped_suffix_and_non_utf8_are_not_scanned() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(root.join("photo.png"), sample_email().into_bytes()).unwrap();
        std::fs::write(root.join("photo.jpg"), sample_email().into_bytes()).unwrap();
        std::fs::write(root.join("photo.jpeg"), sample_email().into_bytes()).unwrap();
        std::fs::write(root.join("doc.pdf"), sample_street().into_bytes()).unwrap();
        std::fs::write(root.join("mod.wasm"), sample_secret("sk-").into_bytes()).unwrap();
        std::fs::write(root.join("icon.ico"), sample_secret("ghp_").into_bytes()).unwrap();
        std::fs::write(root.join("Cargo.lock"), sample_secret("AIza").into_bytes()).unwrap();
        std::fs::write(root.join("blob.bin"), [0xff, 0xfe, b'@', b'x']).unwrap();
        std::fs::write(root.join("clean.txt"), b"nothing here\n").unwrap();

        let files = [
            "photo.png",
            "photo.jpg",
            "photo.jpeg",
            "doc.pdf",
            "mod.wasm",
            "icon.ico",
            "Cargo.lock",
            "blob.bin",
            "clean.txt",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect::<Vec<_>>();
        let report = scan_files(root, &files).expect("skipped files do not fail");
        assert_eq!(report.scanned, 1);
        assert!(report.format_line().contains("1 text file(s) scanned"));
    }

    #[test]
    fn a_matching_text_file_fails_and_names_the_line() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(root.join("ok.txt"), b"clean\n").unwrap();
        std::fs::write(
            root.join("bad.txt"),
            format!("line one\n{}\n", sample_email()).into_bytes(),
        )
        .unwrap();
        let files = vec![PathBuf::from("ok.txt"), PathBuf::from("bad.txt")];
        let err = scan_files(root, &files).expect_err("finding");
        assert!(matches!(err, PiiCheckError::Findings));
    }

    #[test]
    fn git_tree_of_clean_text_exits_clean() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        assert!(Command::new("git")
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .unwrap()
            .success());
        std::fs::write(root.join("notes.md"), b"local only\n").unwrap();
        let report = run_check_pii(root).expect("clean tree");
        assert_eq!(report.scanned, 1);
        assert!(report.format_line().starts_with("Zero-PII check OK (1 "));
    }
}
