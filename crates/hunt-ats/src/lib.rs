#![forbid(unsafe_code)]

use std::fmt;

/// Typed ATS connector classification supported by HuntOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AtsProvider {
    WorkdayCxs,
    Greenhouse,
    Ashby,
    Lever,
    Gem,
    Icims,
    SmartRecruiters,
    AmazonJobs,
    GoogleCareers,
    Oxide,
    BambooHr,
    Custom,
}

impl AtsProvider {
    /// Returns `true` when the provider exposes an unauthenticated read-only public listings API.
    pub fn supports_public_readonly_api(self) -> bool {
        matches!(
            self,
            Self::WorkdayCxs | Self::Greenhouse | Self::Ashby | Self::Lever | Self::SmartRecruiters
        )
    }

    /// Returns `true` when submission commonly requires human verification (CAPTCHA, email code, or SSO).
    pub fn requires_human_submit_gate(self) -> bool {
        !matches!(self, Self::WorkdayCxs | Self::Gem)
    }
}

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
                write!(f, "resume text layer contains replacement or unresolved CID glyphs")
            }
            Self::LineEndHyphenation => {
                write!(f, "resume text layer contains unintended line-end hyphenated word breaks")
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
    if report.dimensions != PageDimensionsPts::US_LETTER {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_report() -> ResumeArtifactReport {
        ResumeArtifactReport {
            page_count: 1,
            dimensions: PageDimensionsPts::US_LETTER,
            extracted_chars: 4824,
            has_replacement_glyphs: false,
            has_line_end_hyphenation: false,
        }
    }

    #[test]
    fn one_page_gate_accepts_clean_letter_resume() {
        assert!(verify_one_page_resume(&valid_report()).is_ok());
    }

    #[test]
    fn one_page_gate_rejects_overflow_size_and_text_defects() {
        let mut two_pages = valid_report();
        two_pages.page_count = 2;
        assert_eq!(
            verify_one_page_resume(&two_pages),
            Err(ResumeGateError::NotSinglePage { found: 2 })
        );

        let mut a4 = valid_report();
        a4.dimensions = PageDimensionsPts {
            width: 595,
            height: 842,
        };
        assert_eq!(
            verify_one_page_resume(&a4),
            Err(ResumeGateError::NonLetterDimensions {
                width: 595,
                height: 842
            })
        );

        let mut garbled = valid_report();
        garbled.has_replacement_glyphs = true;
        assert_eq!(
            verify_one_page_resume(&garbled),
            Err(ResumeGateError::CorruptedGlyphs)
        );

        let mut hyphenated = valid_report();
        hyphenated.has_line_end_hyphenation = true;
        assert_eq!(
            verify_one_page_resume(&hyphenated),
            Err(ResumeGateError::LineEndHyphenation)
        );
    }

    #[test]
    fn provider_capabilities_reflect_public_api_support() {
        assert!(AtsProvider::WorkdayCxs.supports_public_readonly_api());
        assert!(AtsProvider::Greenhouse.supports_public_readonly_api());
        assert!(!AtsProvider::Oxide.supports_public_readonly_api());
        assert!(AtsProvider::Greenhouse.requires_human_submit_gate());
        assert!(AtsProvider::Ashby.requires_human_submit_gate());
    }
}
