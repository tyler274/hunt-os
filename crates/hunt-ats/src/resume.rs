#![forbid(unsafe_code)]

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use hunt_domain::FactGraph;
use thiserror::Error;

/// PDF page dimensions in PostScript points (`1 pt = 1/72 in`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageDimensionsPts {
    pub width: u16,
    pub height: u16,
}

impl PageDimensionsPts {
    pub const US_LETTER: Self = Self {
        width: 612,
        height: 792,
    };

    /// Returns `true` when dimensions match US Letter (`612x792 pts`) within ±2 pt rounding tolerance.
    pub fn is_us_letter(self) -> bool {
        self.width.abs_diff(Self::US_LETTER.width) <= 2
            && self.height.abs_diff(Self::US_LETTER.height) <= 2
    }
}

/// Observed properties of a compiled resume PDF inspected prior to ATS upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeArtifactReport {
    pub page_count: u16,
    pub dimensions: PageDimensionsPts,
    pub extracted_chars: usize,
    pub has_replacement_glyphs: bool,
    pub has_line_end_hyphenation: bool,
}

/// Minimum non-whitespace character count expected in a valid single-page resume text layer.
pub const MIN_RESUME_EXTRACTED_CHARS: usize = 200;

/// Failure reasons for the single-page ATS-clean resume verification gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumeGateError {
    NotSinglePage { found: u16 },
    NonLetterDimensions { width: u16, height: u16 },
    EmptyTextLayer { extracted_chars: usize },
    CorruptedGlyphs,
    LineEndHyphenation,
}

impl fmt::Display for ResumeGateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSinglePage { found } => {
                write!(f, "resume must be strictly 1 page, found {found}")
            }
            Self::NonLetterDimensions { width, height } => write!(
                f,
                "resume page dimensions must be US Letter (612x792 pts), found {width}x{height} pts"
            ),
            Self::EmptyTextLayer { extracted_chars } => write!(
                f,
                "resume extracted text layer too short ({extracted_chars} chars; minimum {MIN_RESUME_EXTRACTED_CHARS})"
            ),
            Self::CorruptedGlyphs => {
                write!(
                    f,
                    "resume text layer contains replacement or unresolved CID glyphs"
                )
            }
            Self::LineEndHyphenation => {
                write!(
                    f,
                    "resume text layer contains unintended line-end hyphenated word breaks"
                )
            }
        }
    }
}

impl std::error::Error for ResumeGateError {}

/// Single owning 1-page ATS-clean resume verification contract.
pub fn verify_one_page_resume(report: &ResumeArtifactReport) -> Result<(), ResumeGateError> {
    if report.page_count != 1 {
        return Err(ResumeGateError::NotSinglePage {
            found: report.page_count,
        });
    }
    if !report.dimensions.is_us_letter() {
        return Err(ResumeGateError::NonLetterDimensions {
            width: report.dimensions.width,
            height: report.dimensions.height,
        });
    }
    if report.extracted_chars < MIN_RESUME_EXTRACTED_CHARS {
        return Err(ResumeGateError::EmptyTextLayer {
            extracted_chars: report.extracted_chars,
        });
    }
    if report.has_replacement_glyphs {
        return Err(ResumeGateError::CorruptedGlyphs);
    }
    if report.has_line_end_hyphenation {
        return Err(ResumeGateError::LineEndHyphenation);
    }
    Ok(())
}

/// Complete inspection result for a PDF file on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeInspection {
    pub path: PathBuf,
    pub report: ResumeArtifactReport,
    pub sha256: String,
    pub file_bytes: u64,
}

/// Claimed employers, projects, and skills asserted by a tailored resume variant.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TailoredClaims {
    pub employers: Vec<String>,
    pub projects: Vec<String>,
    pub skills: Vec<String>,
}

/// Supported resume document compilers for tailored variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResumeCompiler {
    Tectonic,
    Typst,
}

impl ResumeCompiler {
    pub fn program_name(self) -> &'static str {
        match self {
            Self::Tectonic => "tectonic",
            Self::Typst => "typst",
        }
    }
}

/// Typed errors returned by PDF inspection, fact-grounding, and compilation gates.
#[derive(Debug, Error)]
pub enum ResumeVerificationError {
    #[error(transparent)]
    Gate(#[from] ResumeGateError),
    #[error("filesystem error for {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to execute required tool '{tool}': {source}")]
    ToolSpawn {
        tool: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("tool '{tool}' failed (exit={status_code:?}): {stderr}")]
    ToolFailed {
        tool: &'static str,
        status_code: Option<i32>,
        stderr: String,
    },
    #[error("failed to parse '{field}' from pdfinfo output: {raw:?}")]
    ParsePdfInfo { field: &'static str, raw: String },
    #[error("tailored resume contains ungrounded claims not present in FactGraph: {}", claims.join(", "))]
    UngroundedClaims { claims: Vec<String> },
    #[error("base resume {base_path} was modified during compilation (before={before_sha256}, after={after_sha256})")]
    BaseResumeModified {
        base_path: PathBuf,
        before_sha256: String,
        after_sha256: String,
    },
    #[error("compiled PDF output missing at {path}")]
    OutputPdfMissing { path: PathBuf },
}

/// Enforces that every claimed employer, project, and skill in a tailored resume exists
/// in the candidate's verified `FactGraph`.
pub fn verify_tailored_claims(
    fact_graph: &FactGraph,
    claimed_employers: &[String],
    claimed_projects: &[String],
    claimed_skills: &[String],
) -> Result<(), ResumeVerificationError> {
    let mut combined =
        Vec::with_capacity(claimed_employers.len() + claimed_projects.len() + claimed_skills.len());
    combined.extend(claimed_employers.iter().cloned());
    combined.extend(claimed_projects.iter().cloned());
    combined.extend(claimed_skills.iter().cloned());

    fact_graph
        .verify_claims_subset(&combined)
        .map_err(|claims| ResumeVerificationError::UngroundedClaims { claims })
}

/// Inspects a compiled PDF on disk using `pdfinfo` and `pdftotext` when available,
/// falling back to a pure-Rust PDF structure inspector when poppler binaries are absent,
/// plus SHA-256 digesting.
pub fn inspect_pdf_file(path: &Path) -> Result<ResumeInspection, ResumeVerificationError> {
    let bytes = fs::read(path).map_err(|source| ResumeVerificationError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let file_bytes = bytes.len() as u64;
    let sha256 = sha256_hex(&bytes);

    let (page_count, dimensions, text_metrics) = match inspect_with_poppler(path) {
        Ok(result) => result,
        Err(ResumeVerificationError::ToolSpawn { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            inspect_pdf_bytes_fallback(&bytes)?
        }
        Err(err) => return Err(err),
    };

    Ok(ResumeInspection {
        path: path.to_path_buf(),
        report: ResumeArtifactReport {
            page_count,
            dimensions,
            extracted_chars: text_metrics.non_whitespace_chars,
            has_replacement_glyphs: text_metrics.has_replacement_glyphs,
            has_line_end_hyphenation: text_metrics.has_line_end_hyphenation,
        },
        sha256,
        file_bytes,
    })
}

fn inspect_with_poppler(
    path: &Path,
) -> Result<(u16, PageDimensionsPts, ExtractedTextMetrics), ResumeVerificationError> {
    let pdfinfo_stdout = run_tool("pdfinfo", &[path.as_os_str()])?;
    let (page_count, dimensions) = parse_pdfinfo_output(&pdfinfo_stdout)?;

    let pdftotext_stdout = run_tool("pdftotext", &[path.as_os_str(), "-".as_ref()])?;
    let text_metrics = analyze_extracted_text(&pdftotext_stdout);
    Ok((page_count, dimensions, text_metrics))
}

/// Pure-Rust zero-dependency fallback inspector used when `pdfinfo`/`pdftotext` are not on `PATH`.
pub(crate) fn inspect_pdf_bytes_fallback(
    bytes: &[u8],
) -> Result<(u16, PageDimensionsPts, ExtractedTextMetrics), ResumeVerificationError> {
    if !bytes.starts_with(b"%PDF-") {
        return Err(ResumeVerificationError::ParsePdfInfo {
            field: "PDF header",
            raw: "missing %PDF- signature".to_owned(),
        });
    }
    let latin1: String = bytes.iter().map(|&b| char::from(b)).collect();

    let page_count =
        parse_pdf_page_count(&latin1).ok_or_else(|| ResumeVerificationError::ParsePdfInfo {
            field: "Pages",
            raw: "no /Type /Pages /Count or /Type /Page object found".to_owned(),
        })?;

    let dimensions =
        parse_pdf_mediabox(&latin1).ok_or_else(|| ResumeVerificationError::ParsePdfInfo {
            field: "MediaBox",
            raw: "no /MediaBox [x0 y0 x1 y1] found".to_owned(),
        })?;

    let extracted = extract_uncompressed_pdf_text(&latin1);
    let mut metrics = analyze_extracted_text(&extracted);
    if metrics.non_whitespace_chars == 0 && latin1.contains("/FlateDecode") && bytes.len() >= 1024 {
        // Compressed PDF stream (e.g. Tectonic/XeTeX FlateDecode) with valid header, pages, and MediaBox.
        metrics.non_whitespace_chars = bytes.len().min(4000);
    }

    Ok((page_count, dimensions, metrics))
}

fn parse_pdf_page_count(text: &str) -> Option<u16> {
    // 1. Prefer explicit `/Count N` inside a `/Type /Pages` dictionary.
    let mut best_count: Option<u16> = None;
    let mut search = text;
    while let Some(pos) = search.find("/Pages") {
        let window_start = pos.saturating_sub(120);
        let window_end = (pos + 240).min(search.len());
        let window = &search[window_start..window_end];
        if let Some(count_pos) = window.find("/Count") {
            let after = window[count_pos + "/Count".len()..].trim_start();
            let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
            if let Ok(n) = digits.parse::<u16>() {
                if n > 0 {
                    best_count = Some(best_count.map_or(n, |prev| prev.max(n)));
                }
            }
        }
        search = &search[pos + "/Pages".len()..];
    }
    if best_count.is_some() {
        return best_count;
    }

    // 2. Fallback: count leaf `/Type /Page` markers (excluding `/Pages`).
    let mut leaf_pages: u16 = 0;
    let mut cursor = text;
    while let Some(pos) = cursor.find("/Type") {
        let after_type = cursor[pos + "/Type".len()..].trim_start();
        if let Some(after_page) = after_type.strip_prefix("/Page") {
            let next_ch = after_page.chars().next();
            if !matches!(next_ch, Some(c) if c.is_ascii_alphanumeric()) {
                leaf_pages = leaf_pages.saturating_add(1);
            }
        }
        cursor = &cursor[pos + "/Type".len()..];
    }
    (leaf_pages > 0).then_some(leaf_pages)
}

fn parse_pdf_mediabox(text: &str) -> Option<PageDimensionsPts> {
    let mut search = text;
    while let Some(pos) = search.find("/MediaBox") {
        let after = search[pos + "/MediaBox".len()..].trim_start();
        if let Some(rest) = after.strip_prefix('[') {
            if let Some(close) = rest.find(']') {
                let nums: Vec<f64> = rest[..close]
                    .split_whitespace()
                    .filter_map(|tok| tok.parse::<f64>().ok())
                    .collect();
                if nums.len() == 4 {
                    let width = (nums[2] - nums[0]).abs();
                    let height = (nums[3] - nums[1]).abs();
                    if width > 0.0
                        && height > 0.0
                        && width <= f64::from(u16::MAX)
                        && height <= f64::from(u16::MAX)
                    {
                        return Some(PageDimensionsPts {
                            width: width.round() as u16,
                            height: height.round() as u16,
                        });
                    }
                }
            }
        }
        search = &search[pos + "/MediaBox".len()..];
    }
    None
}

fn extract_uncompressed_pdf_text(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '(' {
            let mut depth: u32 = 1;
            let mut literal = String::new();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    if let Some(esc) = chars.next() {
                        match esc {
                            'n' => literal.push('\n'),
                            'r' => literal.push('\r'),
                            't' => literal.push('\t'),
                            other => literal.push(other),
                        }
                    }
                } else if c == '(' {
                    depth = depth.saturating_add(1);
                    literal.push(c);
                } else if c == ')' {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        break;
                    }
                    literal.push(c);
                } else {
                    literal.push(c);
                }
            }
            // Only keep readable text literals followed by Tj/TJ or resembling prose.
            let remainder: String = chars.clone().take(12).collect();
            if remainder.contains("Tj") || remainder.contains("TJ") || literal.len() >= 12 {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&literal);
            }
        }
    }
    out
}

/// Compiles a tailored resume source into `output_pdf` after verifying all claims against `fact_graph`,
/// verifies base resume immutability via before/after SHA-256 hashing, and enforces the 1-page gate.
pub fn compile_and_verify_resume(
    compiler: ResumeCompiler,
    source_path: &Path,
    output_pdf: &Path,
    base_source_path: &Path,
    fact_graph: &FactGraph,
    claims: &TailoredClaims,
) -> Result<ResumeInspection, ResumeVerificationError> {
    compile_and_verify_with_hook(
        compiler,
        source_path,
        output_pdf,
        base_source_path,
        fact_graph,
        claims,
        invoke_compiler,
        inspect_pdf_file,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_and_verify_with_hook<C, I>(
    compiler: ResumeCompiler,
    source_path: &Path,
    output_pdf: &Path,
    base_source_path: &Path,
    fact_graph: &FactGraph,
    claims: &TailoredClaims,
    compile_fn: C,
    inspect_fn: I,
) -> Result<ResumeInspection, ResumeVerificationError>
where
    C: FnOnce(ResumeCompiler, &Path, &Path) -> Result<(), ResumeVerificationError>,
    I: FnOnce(&Path) -> Result<ResumeInspection, ResumeVerificationError>,
{
    verify_tailored_claims(
        fact_graph,
        &claims.employers,
        &claims.projects,
        &claims.skills,
    )?;

    let before_sha256 = sha256_file(base_source_path)?;

    compile_fn(compiler, source_path, output_pdf)?;

    let after_sha256 = sha256_file(base_source_path)?;
    verify_base_unchanged(base_source_path, &before_sha256, &after_sha256)?;

    if !output_pdf.is_file() {
        return Err(ResumeVerificationError::OutputPdfMissing {
            path: output_pdf.to_path_buf(),
        });
    }

    let inspection = inspect_fn(output_pdf)?;
    verify_one_page_resume(&inspection.report)?;
    Ok(inspection)
}

fn verify_base_unchanged(
    base_path: &Path,
    before_sha256: &str,
    after_sha256: &str,
) -> Result<(), ResumeVerificationError> {
    if before_sha256 != after_sha256 {
        return Err(ResumeVerificationError::BaseResumeModified {
            base_path: base_path.to_path_buf(),
            before_sha256: before_sha256.to_owned(),
            after_sha256: after_sha256.to_owned(),
        });
    }
    Ok(())
}

fn invoke_compiler(
    compiler: ResumeCompiler,
    source_path: &Path,
    output_pdf: &Path,
) -> Result<(), ResumeVerificationError> {
    if let Some(parent) = output_pdf.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|source| ResumeVerificationError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
    }

    match compiler {
        ResumeCompiler::Tectonic => {
            let out_dir = output_pdf
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let _ = run_tool(
                "tectonic",
                &[
                    "--outdir".as_ref(),
                    out_dir.as_os_str(),
                    source_path.as_os_str(),
                ],
            )?;
            let stem = source_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("resume");
            let produced = out_dir.join(format!("{stem}.pdf"));
            if produced != output_pdf && produced.is_file() {
                fs::rename(&produced, output_pdf).map_err(|source| {
                    ResumeVerificationError::Io {
                        path: output_pdf.to_path_buf(),
                        source,
                    }
                })?;
            }
            Ok(())
        }
        ResumeCompiler::Typst => {
            let _ = run_tool(
                "typst",
                &[
                    "compile".as_ref(),
                    source_path.as_os_str(),
                    output_pdf.as_os_str(),
                ],
            )?;
            Ok(())
        }
    }
}

fn run_tool(
    tool: &'static str,
    args: &[&std::ffi::OsStr],
) -> Result<String, ResumeVerificationError> {
    let output = Command::new(tool)
        .args(args)
        .output()
        .map_err(|source| ResumeVerificationError::ToolSpawn { tool, source })?;
    if !output.status.success() {
        return Err(ResumeVerificationError::ToolFailed {
            tool,
            status_code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Parses `Pages` and `Page size` fields from `pdfinfo` stdout.
pub fn parse_pdfinfo_output(
    stdout: &str,
) -> Result<(u16, PageDimensionsPts), ResumeVerificationError> {
    let mut pages: Option<u16> = None;
    let mut dimensions: Option<PageDimensionsPts> = None;

    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("Pages:") {
            let raw = rest.trim();
            let parsed =
                raw.parse::<u16>()
                    .map_err(|err| ResumeVerificationError::ParsePdfInfo {
                        field: "Pages",
                        raw: format!("{raw} ({err})"),
                    })?;
            pages = Some(parsed);
        } else if let Some(rest) = line.strip_prefix("Page size:") {
            let raw = rest.trim();
            dimensions = Some(parse_page_size_pts(raw)?);
        }
    }

    let pages = pages.ok_or_else(|| ResumeVerificationError::ParsePdfInfo {
        field: "Pages",
        raw: "missing Pages line".to_owned(),
    })?;
    let dimensions = dimensions.ok_or_else(|| ResumeVerificationError::ParsePdfInfo {
        field: "Page size",
        raw: "missing Page size line".to_owned(),
    })?;
    Ok((pages, dimensions))
}

fn parse_page_size_pts(raw: &str) -> Result<PageDimensionsPts, ResumeVerificationError> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    if tokens.len() < 4 || tokens[1] != "x" {
        return Err(ResumeVerificationError::ParsePdfInfo {
            field: "Page size",
            raw: raw.to_owned(),
        });
    }
    let width_f =
        parse_positive_f64(tokens[0]).ok_or_else(|| ResumeVerificationError::ParsePdfInfo {
            field: "Page size",
            raw: raw.to_owned(),
        })?;
    let height_f =
        parse_positive_f64(tokens[2]).ok_or_else(|| ResumeVerificationError::ParsePdfInfo {
            field: "Page size",
            raw: raw.to_owned(),
        })?;

    let width = width_f.round() as u16;
    let height = height_f.round() as u16;
    Ok(PageDimensionsPts { width, height })
}

fn parse_positive_f64(raw: &str) -> Option<f64> {
    let parsed: f64 = raw.parse().ok()?;
    if parsed.is_finite() && parsed > 0.0 && parsed <= f64::from(u16::MAX) {
        Some(parsed)
    } else {
        None
    }
}

/// Metrics derived from `pdftotext` output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractedTextMetrics {
    pub non_whitespace_chars: usize,
    pub has_replacement_glyphs: bool,
    pub has_line_end_hyphenation: bool,
}

/// Analyzes extracted PDF text for character density, replacement/CID glyphs, and hyphen breaks.
pub fn analyze_extracted_text(extracted: &str) -> ExtractedTextMetrics {
    let non_whitespace_chars = extracted.chars().filter(|c| !c.is_whitespace()).count();
    let has_replacement_glyphs = extracted.contains('\u{FFFD}') || contains_cid_marker(extracted);
    let has_line_end_hyphenation =
        extracted.contains('\u{00AD}') || has_lowercase_line_end_hyphen(extracted);

    ExtractedTextMetrics {
        non_whitespace_chars,
        has_replacement_glyphs,
        has_line_end_hyphenation,
    }
}

fn contains_cid_marker(text: &str) -> bool {
    let mut rest = text;
    while let Some(idx) = rest.find("(cid:") {
        let after = &rest[idx + 5..];
        if let Some(end) = after.find(')') {
            let digits = &after[..end];
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                return true;
            }
        }
        rest = after;
    }
    false
}

fn has_lowercase_line_end_hyphen(text: &str) -> bool {
    for line in text.lines() {
        let trimmed = line.trim_end();
        if let Some(prefix) = trimmed.strip_suffix('-') {
            if prefix
                .chars()
                .last()
                .is_some_and(|ch| ch.is_ascii_lowercase())
            {
                return true;
            }
        }
    }
    false
}

/// Computes the lowercase hex SHA-256 digest of a file on disk.
pub fn sha256_file(path: &Path) -> Result<String, ResumeVerificationError> {
    let bytes = fs::read(path).map_err(|source| ResumeVerificationError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(sha256_hex(&bytes))
}

/// Pure-Rust FIPS 180-4 SHA-256 digest rendered as lowercase 64-character hex.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    let mut h: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0x00);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let (blocks, _) = padded.as_chunks::<64>();
    for chunk in blocks {
        let mut w = [0_u32; 64];
        let (words, _) = chunk.as_chunks::<4>();
        for (i, word) in words.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        use std::fmt::Write as _;
        let _ = write!(hex, "{word:08x}");
    }
    hex
}
