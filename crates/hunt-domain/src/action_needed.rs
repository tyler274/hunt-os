#![forbid(unsafe_code)]
//! Why an `action_needed` application is waiting on the operator.
//!
//! Agents record the blocker in the application's notes. The conventions are
//! `NEEDS_INPUT: <question>` for a question only the operator can answer, and
//! free text such as "needs account login" or "arbitration agreement" for
//! steps an agent must hand off. This module is the single parser for those
//! conventions; every caller (dashboard, MCP tools) classifies through it.

use std::fmt;

/// Marker agents write before the question they could not answer.
pub const NEEDS_INPUT_MARKER: &str = "NEEDS_INPUT:";

/// The reason an `action_needed` application is blocked.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ActionNeededReason {
    /// A legal agreement (arbitration, non-compete, NDA) the operator must read
    /// and accept on the application itself. Never answered from a reusable answer.
    LegalAgreement,
    /// The career site needs the operator to sign in or create an account.
    /// Agents never bypass authentication, so this is a hand-off.
    AccountLogin,
    /// An application question the operator must answer. The text is the
    /// question as the agent recorded it, trimmed.
    Question(String),
    /// Blocked for a reason the notes do not state in a known form.
    Unspecified,
}

impl ActionNeededReason {
    /// Classifies an application's notes. Legal agreements win over questions
    /// so an arbitration clause bundled with an essay still needs the operator
    /// on the page.
    pub fn classify(notes: &str) -> Self {
        let lower = notes.to_ascii_lowercase();
        let question = needs_input_question(notes);
        let legal_scope = question
            .map(str::to_ascii_lowercase)
            .unwrap_or(lower.clone());
        if LEGAL_TERMS.iter().any(|term| legal_scope.contains(term)) {
            return Self::LegalAgreement;
        }
        if let Some(question) = question {
            return Self::Question(question.to_owned());
        }
        if LOGIN_TERMS.iter().any(|term| lower.contains(term)) {
            return Self::AccountLogin;
        }
        Self::Unspecified
    }

    /// Stable snake_case key, used for grouping and CSS hooks.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::LegalAgreement => "legal_agreement",
            Self::AccountLogin => "account_login",
            Self::Question(_) => "question",
            Self::Unspecified => "unspecified",
        }
    }

    /// Whether the operator can resolve this from a typed answer. Legal
    /// agreements, sign-ins and unknown blockers need the application page.
    pub fn accepts_answer(&self) -> bool {
        matches!(self, Self::Question(_))
    }
}

impl fmt::Display for ActionNeededReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LegalAgreement => f.write_str("Legal agreement"),
            Self::AccountLogin => f.write_str("Account sign-in"),
            Self::Question(question) => f.write_str(question),
            Self::Unspecified => f.write_str("Needs review"),
        }
    }
}

const LEGAL_TERMS: [&str; 4] = [
    "arbitration",
    "non-compete",
    "non-disclosure agreement",
    "legal agreement",
];

const LOGIN_TERMS: [&str; 5] = [
    "needs account login",
    "account login",
    "sign-in",
    "sign in",
    "candidate account",
];

/// Marker that replaces [`NEEDS_INPUT_MARKER`] once the operator has answered.
pub const ANSWERED_MARKER: &str = "ANSWERED:";

/// Rewrites notes after the operator answers the blocking question: every
/// `NEEDS_INPUT:` marker becomes `ANSWERED:` (so the row is no longer
/// classified as waiting on that question) and a dated pointer to the saved
/// answer is appended. The answer text itself never goes into notes.
pub fn mark_answered(notes: &str, answer_id: &str, on: &str) -> String {
    let rewritten = notes.replace(NEEDS_INPUT_MARKER, ANSWERED_MARKER);
    let entry = format!("{on}: operator answered in Today view (answer vault {answer_id})");
    if rewritten.trim().is_empty() {
        entry
    } else {
        format!("{} | {entry}", rewritten.trim_end())
    }
}

/// Returns the question after the first `NEEDS_INPUT:` marker, up to the
/// closing parenthesis, `|` separator or end of line.
pub fn needs_input_question(notes: &str) -> Option<&str> {
    let start = notes.find(NEEDS_INPUT_MARKER)? + NEEDS_INPUT_MARKER.len();
    let rest = &notes[start..];
    let end = rest.find([')', '|', '\n']).unwrap_or(rest.len());
    let question = rest[..end].trim().trim_end_matches('.').trim();
    (!question.is_empty()).then_some(question)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_the_marked_question() {
        let notes = "Batch 25 open tab agent-tab-251 (NEEDS_INPUT: 40-50% US customer travel availability).";
        assert_eq!(
            ActionNeededReason::classify(notes),
            ActionNeededReason::Question("40-50% US customer travel availability".to_owned())
        );
        assert_eq!(
            needs_input_question("NEEDS_INPUT: What is your GPA? | 2026-12-17: retry"),
            Some("What is your GPA?")
        );
        assert_eq!(needs_input_question("NEEDS_INPUT:  )"), None);
    }

    #[test]
    fn legal_agreements_win_over_questions() {
        let bundled =
            "Batch 27 (NEEDS_INPUT: Why Anthropic essay, AI policy, arbitration agreement).";
        assert_eq!(
            ActionNeededReason::classify(bundled),
            ActionNeededReason::LegalAgreement
        );
        assert_eq!(
            ActionNeededReason::classify(
                "awaiting prior-interview Y/N and JAMS arbitration agreement."
            ),
            ActionNeededReason::LegalAgreement
        );
        assert!(!ActionNeededReason::LegalAgreement.accepts_answer());
    }

    #[test]
    fn legal_terms_outside_the_question_do_not_hide_it() {
        let notes = "NEEDS_INPUT: What is your GPA? | earlier run hit an arbitration page";
        assert_eq!(
            ActionNeededReason::classify(notes),
            ActionNeededReason::Question("What is your GPA?".to_owned())
        );
    }

    #[test]
    fn answered_notes_stop_classifying_as_questions() {
        let notes = "Batch 25 (NEEDS_INPUT: What is your GPA?).";
        let marked = mark_answered(notes, "gpa", "2026-12-17");
        assert_eq!(
            marked,
            "Batch 25 (ANSWERED: What is your GPA?). | 2026-12-17: operator answered in Today view (answer vault gpa)"
        );
        assert_eq!(needs_input_question(&marked), None);
        assert_eq!(
            mark_answered("  ", "gpa", "2026-12-17"),
            "2026-12-17: operator answered in Today view (answer vault gpa)"
        );
    }

    #[test]
    fn sign_in_hand_offs_and_unknown_blockers() {
        assert_eq!(
            ActionNeededReason::classify(
                "HTTP 200 verified | 2026-12-17: needs account login (Workday candidate account)."
            ),
            ActionNeededReason::AccountLogin
        );
        assert_eq!(
            ActionNeededReason::classify("Vetted: asks 5+ years of experience."),
            ActionNeededReason::Unspecified
        );
        assert_eq!(ActionNeededReason::AccountLogin.kind(), "account_login");
    }
}
