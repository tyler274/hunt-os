#![forbid(unsafe_code)]

//! Read-only Ashby posting readiness: liveness, exact posting identity, location and work
//! arrangement, and required application fields classified by who can answer them.
//! Never fills or submits a form. Candidate data arrives only as `CandidateFacts`: which
//! question kinds have an answer on record, never the answers themselves.

use std::collections::BTreeSet;
use std::thread;
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};

use crate::connectors::{AtsError, HttpTransport};

const GRAPHQL_URL: &str = "https://jobs.ashbyhq.com/api/non-user-graphql?op=ApiJobPosting";
const POSTING_QUERY: &str = "query ApiJobPosting($o: String!, $j: String!) { \
jobPosting(organizationHostedJobsPageName: $o, jobPostingId: $j) { id title isListed \
locationName secondaryLocationNames workplaceType employmentType compensationTierSummary \
applicationForm { sections { fieldEntries { ... on FormFieldEntry { isRequired field } } } } } }";

/// Default pause between posting requests in a batch.
pub const DEFAULT_ASHBY_REQUEST_INTERVAL: Duration = Duration::from_secs(3);

/// Validated `jobs.ashbyhq.com/<board>/<posting-uuid>` reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AshbyPostingRef {
    board: String,
    posting_id: String,
}

impl AshbyPostingRef {
    /// Parses a hosted Ashby job URL, percent-decoding the board name.
    pub fn parse_url(url: &str) -> Result<Self, AtsError> {
        let invalid = |reason: &str| AtsError::InvalidTarget {
            field: "url",
            reason: format!("{reason}: {url:?}"),
        };
        let rest = url
            .trim()
            .strip_prefix("https://jobs.ashbyhq.com/")
            .ok_or_else(|| invalid("expected https://jobs.ashbyhq.com/<board>/<posting-id>"))?;
        let mut segments = rest.split(['/', '?', '#']);
        let board_raw = segments.next().unwrap_or_default();
        let posting_id = segments.next().unwrap_or_default().to_ascii_lowercase();
        let board = percent_decode(board_raw).ok_or_else(|| invalid("malformed board encoding"))?;
        if board.trim().is_empty() || board.chars().any(char::is_control) {
            return Err(invalid("missing board"));
        }
        if !is_uuid(&posting_id) {
            return Err(invalid("posting id is not a UUID"));
        }
        Ok(Self { board, posting_id })
    }

    pub fn board(&self) -> &str {
        &self.board
    }

    pub fn posting_id(&self) -> &str {
        &self.posting_id
    }
}

/// A question answerable only from a candidate fact on record: a verified Answer Vault answer
/// or the local profile. Both the readiness check and the vault lookup classify through here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum QuestionKind {
    WorkAuthorization,
    VisaSponsorship,
    EadBasis,
    LinkedInUrl,
}

impl QuestionKind {
    /// Maps question text to the fact it asks for, or `None` for any other question.
    pub fn classify(question: &str) -> Option<Self> {
        let text = normalize_title(question);
        let words: Vec<&str> = text
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        let has_word = |w: &str| words.contains(&w);
        if text.contains("linkedin")
            && (text.starts_with("linkedin")
                || ["profile", "url", "link"].iter().any(|w| has_word(w)))
        {
            Some(Self::LinkedInUrl)
        } else if has_word("ead")
            || text.contains("employment authorization document")
            || (has_word("basis") && text.contains("authoriz"))
        {
            Some(Self::EadBasis)
        } else if text.contains("sponsor") || has_word("visa") {
            Some(Self::VisaSponsorship)
        } else if [
            "authorized to work",
            "work authorization",
            "eligible to work",
            "right to work",
        ]
        .iter()
        .any(|cue| text.contains(cue))
        {
            Some(Self::WorkAuthorization)
        } else {
            None
        }
    }
}

/// Which `QuestionKind`s the candidate has an answer for. Empty means nothing is on record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CandidateFacts {
    known: BTreeSet<QuestionKind>,
}

impl CandidateFacts {
    /// Collects facts from verified vault question patterns and the profile's LinkedIn URL.
    pub fn from_sources<'a>(
        verified_questions: impl IntoIterator<Item = &'a str>,
        linkedin_url: Option<&str>,
    ) -> Self {
        let mut known: BTreeSet<_> = verified_questions
            .into_iter()
            .filter_map(QuestionKind::classify)
            .collect();
        if linkedin_url.is_some_and(|url| !url.trim().is_empty()) {
            known.insert(QuestionKind::LinkedInUrl);
        }
        Self { known }
    }

    pub fn knows(&self, kind: QuestionKind) -> bool {
        self.known.contains(&kind)
    }
}

/// Who can answer a required application field without new human input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RequiredFieldClass {
    /// Held in the local candidate profile or recorded as a verified Answer Vault answer.
    ProfileKnown,
    /// Recurring questions with one canonical answer that needs no candidate fact (referral source).
    Standard,
    /// Posting-specific questions that need a human-written or human-approved answer.
    NeedsHuman,
}

enum TitlePattern {
    Exact(&'static str),
    Prefix(&'static str),
}

impl TitlePattern {
    fn matches(&self, title: &str) -> bool {
        match self {
            Self::Exact(p) => title == *p,
            Self::Prefix(p) => title.starts_with(p),
        }
    }
}

const PROFILE_SYSTEM_PATHS: &[&str] = &[
    "_systemfield_name",
    "_systemfield_email",
    "_systemfield_resume",
    "_systemfield_phone",
    "_systemfield_location",
];

const TITLE_RULES: &[(TitlePattern, RequiredFieldClass)] = {
    use RequiredFieldClass::{ProfileKnown as P, Standard as S};
    use TitlePattern::{Exact, Prefix};
    &[
        (Exact("name"), P),
        (Exact("full name"), P),
        (Exact("legal name"), P),
        (Exact("first name"), P),
        (Exact("last name"), P),
        (Prefix("preferred name"), P),
        (Prefix("preferred first name"), P),
        (Exact("email"), P),
        (Exact("email address"), P),
        (Exact("phone"), P),
        (Exact("phone number"), P),
        (Exact("resume"), P),
        (Exact("resume/cv"), P),
        (Exact("cv"), P),
        (Exact("location"), P),
        (Exact("current location"), P),
        (Prefix("github"), P),
        (Prefix("website"), P),
        (Prefix("personal website"), P),
        (Prefix("portfolio"), P),
        (Prefix("how did you hear"), S),
    ]
};

/// Classifies one required field by its Ashby path, visible title and the candidate's facts.
pub fn classify_required_field(
    path: &str,
    title: &str,
    facts: &CandidateFacts,
) -> RequiredFieldClass {
    if PROFILE_SYSTEM_PATHS.contains(&path) {
        return RequiredFieldClass::ProfileKnown;
    }
    if let Some(kind) = QuestionKind::classify(title) {
        return if facts.knows(kind) {
            RequiredFieldClass::ProfileKnown
        } else {
            RequiredFieldClass::NeedsHuman
        };
    }
    let normalized = normalize_title(title);
    TITLE_RULES
        .iter()
        .find(|(pattern, _)| pattern.matches(&normalized))
        .map_or(RequiredFieldClass::NeedsHuman, |(_, class)| *class)
}

/// One required field on the public application form. Carries no answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RequiredField {
    pub title: String,
    pub field_type: String,
    pub class: RequiredFieldClass,
}

/// Public posting details read from Ashby.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PostingDetails {
    pub title: String,
    pub location: Option<String>,
    pub secondary_locations: Vec<String>,
    pub workplace_type: Option<String>,
    pub employment_type: Option<String>,
    pub compensation: Option<String>,
    pub required_fields: Vec<RequiredField>,
}

impl PostingDetails {
    fn needs_human(&self) -> bool {
        self.required_fields
            .iter()
            .any(|f| f.class == RequiredFieldClass::NeedsHuman)
    }
}

/// Observed state of one posting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PostingCheck {
    /// Listed on the board and accepting applications.
    Live { posting: PostingDetails },
    /// Reachable by direct link but hidden from the board.
    Unlisted { posting: PostingDetails },
    /// Ashby no longer serves this posting.
    Closed,
    /// The check could not complete. Never treated as ready.
    Error { reason: String },
}

/// Batch-approval decision derived from a `PostingCheck`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessVerdict {
    /// Live, exact posting, every required field answerable from profile or standard answers.
    Ready,
    /// Live, but at least one required field needs a human answer.
    NeedsHuman,
    /// Closed or unlisted. Drop or re-verify before applying.
    NotLive,
    /// Check failed. Retry later.
    Error,
}

impl PostingCheck {
    pub fn verdict(&self) -> ReadinessVerdict {
        match self {
            Self::Live { posting } if posting.needs_human() => ReadinessVerdict::NeedsHuman,
            Self::Live { .. } => ReadinessVerdict::Ready,
            Self::Unlisted { .. } | Self::Closed => ReadinessVerdict::NotLive,
            Self::Error { .. } => ReadinessVerdict::Error,
        }
    }

    fn posting(&self) -> Option<&PostingDetails> {
        match self {
            Self::Live { posting } | Self::Unlisted { posting } => Some(posting),
            Self::Closed | Self::Error { .. } => None,
        }
    }
}

/// A tracker record to check. Holds only public job data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadinessTarget {
    pub tracker_id: String,
    pub company: String,
    pub tracker_role: String,
    pub tracker_status: String,
    pub url: String,
}

/// Readiness result for one tracker record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReadinessReport {
    pub tracker_id: String,
    pub company: String,
    pub tracker_role: String,
    pub tracker_status: String,
    pub url: String,
    pub verdict: ReadinessVerdict,
    pub title_matches_tracker: Option<bool>,
    #[serde(flatten)]
    pub check: PostingCheck,
}

impl ReadinessReport {
    fn new(target: &ReadinessTarget, check: PostingCheck) -> Self {
        let title_matches_tracker = check
            .posting()
            .map(|p| normalize_title(&p.title) == normalize_title(&target.tracker_role));
        Self {
            tracker_id: target.tracker_id.clone(),
            company: target.company.clone(),
            tracker_role: target.tracker_role.clone(),
            tracker_status: target.tracker_status.clone(),
            url: target.url.clone(),
            verdict: check.verdict(),
            title_matches_tracker,
            check,
        }
    }
}

/// Batch summary keyed by verdict.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ReadinessSummary {
    pub checked: usize,
    pub ready: usize,
    pub needs_human: usize,
    pub not_live: usize,
    pub error: usize,
}

impl ReadinessSummary {
    pub fn from_reports(reports: &[ReadinessReport]) -> Self {
        reports.iter().fold(Self::default(), |mut acc, r| {
            acc.checked += 1;
            match r.verdict {
                ReadinessVerdict::Ready => acc.ready += 1,
                ReadinessVerdict::NeedsHuman => acc.needs_human += 1,
                ReadinessVerdict::NotLive => acc.not_live += 1,
                ReadinessVerdict::Error => acc.error += 1,
            }
            acc
        })
    }
}

/// Fetches one posting. `Ok(None)` means Ashby no longer serves it.
pub fn fetch_ashby_posting(
    transport: &dyn HttpTransport,
    posting: &AshbyPostingRef,
) -> Result<Option<Value>, AtsError> {
    let body = json!({
        "operationName": "ApiJobPosting",
        "query": POSTING_QUERY,
        "variables": { "o": posting.board(), "j": posting.posting_id() },
    });
    let payload = transport.post_json(GRAPHQL_URL, &body, &[])?;
    if let Some(errors) = payload.get("errors").and_then(Value::as_array) {
        if !errors.is_empty() {
            return Err(malformed(format!(
                "GraphQL errors: {}",
                Value::from(errors.clone())
            )));
        }
    }
    let job = payload
        .get("data")
        .and_then(|d| d.get("jobPosting"))
        .ok_or_else(|| malformed("missing data.jobPosting".to_owned()))?;
    Ok((!job.is_null()).then(|| job.clone()))
}

/// Parses a non-null `jobPosting` payload into a `PostingCheck`, enforcing the exact posting ID.
pub fn parse_posting_check(
    posting: &AshbyPostingRef,
    job: &Value,
    facts: &CandidateFacts,
) -> Result<PostingCheck, AtsError> {
    let id = str_field(job, "id").unwrap_or_default();
    if !id.eq_ignore_ascii_case(posting.posting_id()) {
        return Err(malformed(format!(
            "posting id mismatch: requested {} got {id:?}",
            posting.posting_id()
        )));
    }
    let title = str_field(job, "title").ok_or_else(|| malformed("missing title".to_owned()))?;
    let listed = job
        .get("isListed")
        .and_then(Value::as_bool)
        .ok_or_else(|| malformed("missing isListed".to_owned()))?;
    let sections = job
        .get("applicationForm")
        .and_then(|f| f.get("sections"))
        .and_then(Value::as_array)
        .ok_or_else(|| malformed("missing applicationForm.sections".to_owned()))?;
    let required_fields = sections
        .iter()
        .filter_map(|s| s.get("fieldEntries").and_then(Value::as_array))
        .flatten()
        .filter(|entry| entry.get("isRequired").and_then(Value::as_bool) == Some(true))
        .filter_map(|entry| entry.get("field"))
        .map(|field| {
            let path = str_field(field, "path").unwrap_or_default();
            let title = str_field(field, "title").unwrap_or_default();
            RequiredField {
                class: classify_required_field(&path, &title, facts),
                field_type: str_field(field, "type").unwrap_or_default(),
                title,
            }
        })
        .collect();
    let details = PostingDetails {
        title,
        location: str_field(job, "locationName"),
        secondary_locations: job
            .get("secondaryLocationNames")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        workplace_type: str_field(job, "workplaceType"),
        employment_type: str_field(job, "employmentType"),
        compensation: str_field(job, "compensationTierSummary"),
        required_fields,
    };
    Ok(if listed {
        PostingCheck::Live { posting: details }
    } else {
        PostingCheck::Unlisted { posting: details }
    })
}

/// Checks one posting URL.
pub fn check_ashby_url(
    transport: &dyn HttpTransport,
    url: &str,
    facts: &CandidateFacts,
) -> Result<PostingCheck, AtsError> {
    let posting = AshbyPostingRef::parse_url(url)?;
    match fetch_ashby_posting(transport, &posting)? {
        None => Ok(PostingCheck::Closed),
        Some(job) => parse_posting_check(&posting, &job, facts),
    }
}

/// Checks targets in order, pausing `interval` between network requests. After a request
/// exhausts its rate-limit retries, the rest are reported as errors without being sent.
pub fn check_ashby_readiness(
    transport: &dyn HttpTransport,
    targets: &[ReadinessTarget],
    facts: &CandidateFacts,
    interval: Duration,
    on_report: &mut dyn FnMut(&ReadinessReport),
) -> Vec<ReadinessReport> {
    let mut reports = Vec::with_capacity(targets.len());
    let mut rate_limited = false;
    for (index, target) in targets.iter().enumerate() {
        let report = if rate_limited {
            ReadinessReport::new(
                target,
                PostingCheck::Error {
                    reason: "not attempted: Ashby rate limit persisted after backoff".to_owned(),
                },
            )
        } else {
            if index > 0 && !interval.is_zero() {
                thread::sleep(interval);
            }
            let result = check_ashby_url(transport, &target.url, facts);
            rate_limited = matches!(result, Err(AtsError::HttpStatus { status: 429, .. }));
            let check = result.unwrap_or_else(|err| PostingCheck::Error {
                reason: err.to_string(),
            });
            ReadinessReport::new(target, check)
        };
        on_report(&report);
        reports.push(report);
    }
    reports
}

fn malformed(reason: String) -> AtsError {
    AtsError::MalformedResponse {
        provider: "ashby",
        reason,
    }
}

fn str_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn normalize_title(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['*', '?', ':', ' '])
        .to_lowercase()
}

fn is_uuid(raw: &str) -> bool {
    raw.len() == 36
        && raw.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = raw.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use super::*;

    const ID: &str = "1cf38233-8aa0-47f8-9d85-65ce27bc3047";

    /// Replays scripted responses and records each request's variables.
    struct ScriptedTransport {
        responses: RefCell<VecDeque<Result<Value, AtsError>>>,
        requests: RefCell<Vec<Value>>,
    }

    impl ScriptedTransport {
        fn new(responses: Vec<Result<Value, AtsError>>) -> Self {
            Self {
                responses: RefCell::new(responses.into()),
                requests: RefCell::new(Vec::new()),
            }
        }
    }

    impl HttpTransport for ScriptedTransport {
        fn get_json(&self, url: &str, _headers: &[(&str, &str)]) -> Result<Value, AtsError> {
            panic!("unexpected GET {url}");
        }

        fn post_json(
            &self,
            url: &str,
            body: &Value,
            _headers: &[(&str, &str)],
        ) -> Result<Value, AtsError> {
            assert_eq!(url, GRAPHQL_URL);
            self.requests.borrow_mut().push(body["variables"].clone());
            self.responses
                .borrow_mut()
                .pop_front()
                .expect("scripted response available")
        }

        fn head_status(&self, url: &str) -> Result<u16, AtsError> {
            panic!("unexpected HEAD {url}");
        }
    }

    fn field(path: &str, title: &str, kind: &str, required: bool) -> Value {
        json!({ "isRequired": required, "field": { "path": path, "title": title, "type": kind } })
    }

    fn posting(id: &str, listed: bool, extra_required: &[&str]) -> Value {
        let mut entries = vec![
            field("_systemfield_name", "Name", "String", true),
            field("_systemfield_email", "Email", "Email", true),
            field("_systemfield_resume", "Resume", "File", true),
            field("a1", "Current location", "String", true),
            field(
                "a2",
                "Would you require visa sponsorship to work in the US?",
                "ValueSelect",
                true,
            ),
            field("a3", "Twitter", "String", false),
        ];
        entries.extend(
            extra_required
                .iter()
                .enumerate()
                .map(|(i, t)| field(&format!("x{i}"), t, "LongText", true)),
        );
        json!({ "data": { "jobPosting": {
            "id": id,
            "title": "Distributed LLM Inference Engineer",
            "isListed": listed,
            "locationName": "San Francisco",
            "secondaryLocationNames": ["Palo Alto"],
            "workplaceType": "Hybrid",
            "employmentType": "FullTime",
            "compensationTierSummary": "$170K – $245K",
            "applicationForm": { "sections": [{ "fieldEntries": entries }, { "fieldEntries": [{}] }] }
        } } })
    }

    fn target(id: &str, url: &str) -> ReadinessTarget {
        ReadinessTarget {
            tracker_id: id.to_owned(),
            company: "Anyscale".to_owned(),
            tracker_role: "Distributed LLM Inference Engineer".to_owned(),
            tracker_status: "queued".to_owned(),
            url: url.to_owned(),
        }
    }

    fn url(board: &str) -> String {
        format!("https://jobs.ashbyhq.com/{board}/{ID}/application")
    }

    /// Synthetic candidate with a verified sponsorship answer and a LinkedIn URL on record.
    fn sponsorship_facts() -> CandidateFacts {
        CandidateFacts::from_sources(
            ["Will you require visa sponsorship now or in the future?"],
            Some("https://linkedin.example.test/in/alex-example"),
        )
    }

    fn run(transport: &ScriptedTransport, targets: &[ReadinessTarget]) -> Vec<ReadinessReport> {
        check_ashby_readiness(
            transport,
            targets,
            &sponsorship_facts(),
            Duration::ZERO,
            &mut |_| {},
        )
    }

    #[test]
    fn parses_hosted_urls_and_decodes_board_names() {
        let parsed = AshbyPostingRef::parse_url(&url("Hippocratic%20AI")).expect("valid url");
        assert_eq!(parsed.board(), "Hippocratic AI");
        assert_eq!(parsed.posting_id(), ID);

        for bad in [
            "http://jobs.ashbyhq.com/anyscale/".to_owned() + ID,
            "https://jobs.ashbyhq.com/anyscale/not-a-uuid".to_owned(),
            format!("https://jobs.ashbyhq.com//{ID}"),
            format!("https://evil.example/jobs.ashbyhq.com/anyscale/{ID}"),
        ] {
            assert!(
                AshbyPostingRef::parse_url(&bad).is_err(),
                "{bad} should be rejected"
            );
        }
    }

    #[test]
    fn classifies_required_fields_by_who_can_answer() {
        use RequiredFieldClass::{NeedsHuman, ProfileKnown, Standard};
        let facts = sponsorship_facts();
        let cases = [
            ("_systemfield_phone", "Anything", ProfileKnown),
            ("p", "  Current   Location * ", ProfileKnown),
            (
                "p",
                "Will you now or in the future require sponsorship?",
                ProfileKnown,
            ),
            ("p", "How did you hear about us?", Standard),
            (
                "p",
                "Are you okay with a hybrid in-office schedule?",
                NeedsHuman,
            ),
            ("p", "Why do you want to work here?", NeedsHuman),
        ];
        for (path, title, expected) in cases {
            assert_eq!(
                classify_required_field(path, title, &facts),
                expected,
                "{title}"
            );
        }
    }

    #[test]
    fn maps_question_text_to_one_kind() {
        use QuestionKind::{EadBasis, LinkedInUrl, VisaSponsorship, WorkAuthorization};
        let cases = [
            (
                "Are you legally authorized to work in the United States?",
                Some(WorkAuthorization),
            ),
            (
                "Are you eligible to work in the US without restriction?",
                Some(WorkAuthorization),
            ),
            (
                "Will you now or in the future require visa sponsorship?",
                Some(VisaSponsorship),
            ),
            ("Do you need H-1B visa support?", Some(VisaSponsorship)),
            ("If you hold an EAD, what is its basis?", Some(EadBasis)),
            (
                "On what basis are you authorized to work (e.g. OPT, H-4)?",
                Some(EadBasis),
            ),
            ("LinkedIn Profile", Some(LinkedInUrl)),
            (
                "Please include a link to your LinkedIn profile",
                Some(LinkedInUrl),
            ),
            ("LinkedIn URL *", Some(LinkedInUrl)),
            ("How did you hear about us? (e.g. LinkedIn)", None),
            ("Why do you want to work here?", None),
        ];
        for (question, expected) in cases {
            assert_eq!(QuestionKind::classify(question), expected, "{question}");
        }
    }

    #[test]
    fn screening_questions_need_a_human_without_a_recorded_answer() {
        let questions = [
            "Are you legally authorized to work in the United States?",
            "Will you now or in the future require visa sponsorship?",
            "If you hold an EAD, what is its basis?",
            "Please include a link to your LinkedIn profile",
        ];
        let empty = CandidateFacts::default();
        for question in questions {
            assert_eq!(
                classify_required_field("q", question, &empty),
                RequiredFieldClass::NeedsHuman,
                "{question} with nothing on record"
            );
        }

        let unrelated = CandidateFacts::from_sources(["What is your notice period?"], Some("  "));
        assert_eq!(unrelated, CandidateFacts::default(), "no kind recorded");

        let recorded = CandidateFacts::from_sources(
            [
                "Are you authorized to work in the US?",
                "Do you require sponsorship?",
                "What is the basis of your EAD?",
            ],
            Some("https://linkedin.example.test/in/alex-example"),
        );
        for question in questions {
            assert_eq!(
                classify_required_field("q", question, &recorded),
                RequiredFieldClass::ProfileKnown,
                "{question} with an answer on record"
            );
        }
    }

    #[test]
    fn vault_patterns_saved_by_the_answers_api_match_live_ashby_titles() {
        let facts = CandidateFacts::from_sources(
            [
                "Are you legally authorized to work in the United States (for any employer)?",
                "Will you now or in the future require visa sponsorship (e.g., H-1B) / sponsorship for an immigration-related employment benefit?",
                "Is your US work authorization pursuant to an Employment Authorization Document (EAD)? If yes, give the EAD category code; if no, put N/A.",
                "Are you willing to relocate or work in person / on-site / hybrid at the role location?",
            ],
            None,
        );
        let titles = [
            "Are you legally authorized to work in the United States for any employer?",
            "Will you now or in the future require visa sponsorship (e.g., H-1B visa status, etc.)?",
            "Are you now or in the future require sponsorship for an immigration-related employment benefit?",
            "If you are authorized to work in the United States, is that authorization pursuant to a valid and issued Employment Authorization Document (EAD)?",
        ];
        for title in titles {
            assert_eq!(
                classify_required_field("q", title, &facts),
                RequiredFieldClass::ProfileKnown,
                "{title}"
            );
        }
        assert_eq!(
            classify_required_field("q", "LinkedIn Profile", &facts),
            RequiredFieldClass::NeedsHuman,
            "no profile LinkedIn URL"
        );
    }

    #[test]
    fn missing_vault_answer_turns_a_ready_posting_into_needs_human() {
        let transport = ScriptedTransport::new(vec![Ok(posting(ID, true, &[]))]);
        let reports = check_ashby_readiness(
            &transport,
            &[target("t0", &url("anyscale"))],
            &CandidateFacts::default(),
            Duration::ZERO,
            &mut |_| {},
        );
        assert_eq!(reports[0].verdict, ReadinessVerdict::NeedsHuman);
    }

    #[test]
    fn live_posting_with_only_known_fields_is_ready() {
        let transport = ScriptedTransport::new(vec![Ok(posting(ID, true, &[]))]);
        let reports = run(
            &transport,
            &[target("anyscale-1", &url("Hippocratic%20AI"))],
        );

        assert_eq!(
            transport.requests.borrow()[0],
            json!({ "o": "Hippocratic AI", "j": ID })
        );
        let report = &reports[0];
        assert_eq!(report.verdict, ReadinessVerdict::Ready);
        assert_eq!(report.title_matches_tracker, Some(true));
        let PostingCheck::Live { posting } = &report.check else {
            panic!("expected live posting, got {:?}", report.check);
        };
        assert_eq!(posting.workplace_type.as_deref(), Some("Hybrid"));
        assert_eq!(posting.secondary_locations, vec!["Palo Alto".to_owned()]);
        assert_eq!(
            posting.required_fields.len(),
            5,
            "optional fields are excluded"
        );
    }

    #[test]
    fn verdicts_cover_needs_human_unlisted_closed_and_wrong_id() {
        let other_id = "00000000-0000-4000-8000-000000000000";
        let transport = ScriptedTransport::new(vec![
            Ok(posting(ID, true, &["Why this team?"])),
            Ok(posting(ID, false, &[])),
            Ok(json!({ "data": { "jobPosting": null } })),
            Ok(posting(other_id, true, &[])),
            Ok(json!({ "errors": [{ "message": "boom" }] })),
        ]);
        let targets: Vec<_> = (0..5)
            .map(|i| target(&format!("t{i}"), &url("anyscale")))
            .collect();
        let reports = run(&transport, &targets);

        let verdicts: Vec<_> = reports.iter().map(|r| r.verdict).collect();
        assert_eq!(
            verdicts,
            [
                ReadinessVerdict::NeedsHuman,
                ReadinessVerdict::NotLive,
                ReadinessVerdict::NotLive,
                ReadinessVerdict::Error,
                ReadinessVerdict::Error,
            ]
        );
        assert_eq!(reports[2].check, PostingCheck::Closed);
        let PostingCheck::Error { reason } = &reports[3].check else {
            panic!("expected id mismatch error");
        };
        assert!(reason.contains("posting id mismatch"), "{reason}");

        let summary = ReadinessSummary::from_reports(&reports);
        assert_eq!(
            (
                summary.checked,
                summary.needs_human,
                summary.not_live,
                summary.error
            ),
            (5, 1, 2, 2)
        );
    }

    #[test]
    fn invalid_url_is_reported_without_a_request() {
        let transport = ScriptedTransport::new(vec![]);
        let reports = run(&transport, &[target("bad", "https://jobs.lever.co/x/y")]);
        assert_eq!(reports[0].verdict, ReadinessVerdict::Error);
        assert!(transport.requests.borrow().is_empty());
    }

    #[test]
    fn persistent_rate_limit_stops_the_batch() {
        let throttled = AtsError::HttpStatus {
            method: "POST",
            url: GRAPHQL_URL.to_owned(),
            status: 429,
        };
        let transport = ScriptedTransport::new(vec![Ok(posting(ID, true, &[])), Err(throttled)]);
        let targets: Vec<_> = (0..4)
            .map(|i| target(&format!("t{i}"), &url("anyscale")))
            .collect();
        let reports = run(&transport, &targets);

        assert_eq!(
            transport.requests.borrow().len(),
            2,
            "no requests after a persistent 429"
        );
        assert_eq!(reports[0].verdict, ReadinessVerdict::Ready);
        assert!(reports[1..]
            .iter()
            .all(|r| r.verdict == ReadinessVerdict::Error));
    }

    #[test]
    fn report_json_is_flat_and_tagged_by_state() {
        let transport = ScriptedTransport::new(vec![Ok(json!({ "data": { "jobPosting": null } }))]);
        let reports = run(&transport, &[target("t0", &url("anyscale"))]);
        let encoded = serde_json::to_value(&reports[0]).expect("serialize");
        assert_eq!(encoded["state"], "closed");
        assert_eq!(encoded["verdict"], "not_live");
        assert_eq!(encoded["tracker_id"], "t0");
    }

    #[test]
    fn retry_delay_honors_retry_after_with_a_cap() {
        use crate::connectors::{retry_delay, MAX_RETRY_AFTER};
        assert_eq!(retry_delay(Some("7"), 0), Duration::from_secs(7));
        assert_eq!(retry_delay(Some("86400"), 0), MAX_RETRY_AFTER);
        assert_eq!(
            retry_delay(Some("Wed, 21 Oct 2026 07:28:00 GMT"), 2),
            Duration::from_secs(4)
        );
        assert_eq!(retry_delay(None, 0), Duration::from_secs(1));
    }
}
