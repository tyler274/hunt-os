use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use hunt_ats::{
    inspect_pdf_file, verify_one_page_resume, ResumeInspection, ResumeVerificationError,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StudioError {
    #[error("Provide a nonempty LaTeX source and job description for tailoring.")]
    MissingInput,
    #[error("Use a new .pdf filename. Existing files cannot be overwritten.")]
    InvalidDestination,
    #[error("Initialize the local Tectonic cache with a trusted sample before compiling.")]
    CacheMissing,
    #[error("Studio I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("Could not start the Linux compiler sandbox. Run inside nix develop: {0}")]
    Sandbox(#[source] std::io::Error),
    #[error("Compilation timed out.")]
    Timeout,
    #[error("Tectonic failed ({0}). Check LaTeX syntax, sandbox support and cached packages.")]
    Compiler(std::process::ExitStatus),
    #[error("{0}")]
    Verification(#[from] ResumeVerificationError),
}

#[derive(Debug)]
pub struct TectonicResumeCompiler;

impl TectonicResumeCompiler {
    pub fn compile(source: &str, destination: &Path) -> Result<ResumeInspection, StudioError> {
        if source.trim().is_empty()
            || destination.extension().is_none_or(|ext| ext != "pdf")
            || destination.try_exists()?
        {
            return Err(StudioError::InvalidDestination);
        }
        let cache = env::var_os("TECTONIC_CACHE_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("XDG_CACHE_HOME")
                    .map(PathBuf::from)
                    .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".cache")))
                    .map(|p| p.join("Tectonic"))
            })
            .filter(|p| p.join("bundles").is_dir())
            .ok_or(StudioError::CacheMissing)?;
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let work = tempfile::tempdir_in(parent)?;
        let dir = work.path().canonicalize()?;
        fs::write(dir.join("resume.tex"), source)?;
        // --untrusted alone still allows TeX to read host files. Only expose the toolchain,
        // public CA bundle, read-only TeX resources and this private build directory.
        let status = Command::new("timeout")
            .args([
                "-k",
                "2s",
                "20s",
                "prlimit",
                "--as=1073741824",
                "--fsize=16777216",
                "--",
                "bwrap",
                "--unshare-all",
                "--die-with-parent",
                "--ro-bind",
                "/nix/store",
                "/nix/store",
                "--ro-bind",
                "/etc/ssl/certs/ca-certificates.crt",
                "/etc/ssl/certs/ca-certificates.crt",
                "--dev",
                "/dev",
                "--tmpfs",
                "/tmp",
                "--ro-bind",
            ])
            .arg(cache)
            .args(["/cache", "--bind"])
            .arg(&dir)
            .args([
                "/work",
                "--chdir",
                "/work",
                "--clearenv",
                "--setenv",
                "HOME",
                "/tmp",
                "--setenv",
                "TECTONIC_CACHE_DIR",
                "/cache",
                "--setenv",
                "PATH",
            ])
            .arg(env::var_os("PATH").unwrap_or_default())
            .args(["tectonic", "--untrusted", "--only-cached", "resume.tex"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(StudioError::Sandbox)?;
        if status.code() == Some(124) {
            return Err(StudioError::Timeout);
        }
        if !status.success() {
            return Err(StudioError::Compiler(status));
        }
        let pdf = dir.join("resume.pdf");
        if !pdf.symlink_metadata()?.is_file() {
            return Err(StudioError::InvalidDestination);
        }
        let mut inspection = inspect_pdf_file(&pdf)?;
        verify_one_page_resume(&inspection.report).map_err(ResumeVerificationError::from)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&pdf, fs::Permissions::from_mode(0o600))?;
        }
        fs::hard_link(pdf, destination)?;
        inspection.path = destination.to_owned();
        Ok(inspection)
    }
}

#[derive(Debug)]
pub struct TailoredResume {
    pub latex: String,
    pub matches: BTreeSet<String>,
}

fn keywords(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '#'))
        .filter(|w| w.len() >= 2)
        .map(str::to_ascii_lowercase)
        .filter(|w| {
            !matches!(
                w.as_str(),
                "and"
                    | "are"
                    | "for"
                    | "the"
                    | "our"
                    | "with"
                    | "to"
                    | "in"
                    | "of"
                    | "on"
                    | "an"
                    | "or"
                    | "as"
                    | "is"
                    | "at"
                    | "by"
                    | "you"
                    | "we"
            )
        })
        .collect()
}

pub fn tailor(source: &str, jd: &str) -> Result<TailoredResume, StudioError> {
    if jd.trim().is_empty() || source.trim().is_empty() {
        return Err(StudioError::MissingInput);
    }
    let terms = keywords(jd);
    let mut matches = BTreeSet::new();
    let mut lines: Vec<_> = source.split_inclusive('\n').collect();
    let mut i = 0;
    while i < lines.len() {
        if !lines[i].trim_start().starts_with("\\begin{itemize}") {
            i += 1;
            continue;
        }
        i += 1;
        let start = i;
        let mut ranked = Vec::new();
        while let Some(bullet) = lines
            .get(i)
            .and_then(|line| line.trim_start().strip_prefix("\\item "))
        {
            let comment = bullet.match_indices('%').find(|(idx, _)| {
                let escapes = bullet[..*idx]
                    .bytes()
                    .rev()
                    .take_while(|b| *b == b'\\')
                    .count();
                escapes % 2 == 0
            });
            let text = comment.map_or(bullet, |(idx, _)| &bullet[..idx]);
            let words = keywords(text);
            let hits: Vec<_> = terms.intersection(&words).cloned().collect();
            ranked.push((lines[i], hits));
            i += 1;
        }
        // Leave nested lists, continuations and macro-based layouts untouched.
        if lines
            .get(i)
            .is_some_and(|line| line.trim() == "\\end{itemize}")
        {
            ranked.sort_by_key(|(_, hits)| std::cmp::Reverse(hits.len()));
            for (slot, (line, hits)) in lines[start..i].iter_mut().zip(ranked) {
                *slot = line;
                matches.extend(hits);
            }
        }
    }
    Ok(TailoredResume {
        latex: lines.concat(),
        matches,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_after_literal_percent_but_not_inside_comments() {
        let source = "\\begin{itemize}\n\\item Python % Rust SQL Java\n\\item Saved 25\\% with Rust and SQL\n\\end{itemize}";
        let result = tailor(source, "Rust SQL Java").unwrap();
        assert_eq!(
            result.matches,
            BTreeSet::from(["rust".into(), "sql".into()])
        );
        assert!(result.latex.lines().nth(1).unwrap().contains("25\\%"));
    }

    #[test]
    fn ranks_only_existing_whole_bullets_in_their_original_roles() {
        let source = "\\begin{itemize}\n\\item Rustacean\n\\item CUDA and C++\n\\item Rust\n\\end{itemize}\n\\begin{itemize}\n\\item SQL\ncontinuation\n\\item CUDA\n\\end{itemize}";
        let result = tailor(source, "C++ CUDA Rust Java \\input{secret}").unwrap();
        assert_eq!(
            result.matches,
            BTreeSet::from(["cuda".into(), "c++".into(), "rust".into()])
        );
        assert_eq!(
            result.latex,
            source.replace(
                "\\item Rustacean\n\\item CUDA and C++\n\\item Rust",
                "\\item CUDA and C++\n\\item Rust\n\\item Rustacean"
            )
        );
        assert_eq!(tailor(source, "Python").unwrap().latex, source);
        assert!(tailor(source, " ").is_err());
    }
}
