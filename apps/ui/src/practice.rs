//! Practice Lab view state.
//!
//! Problems, attempts, and run reports arrive through the existing practice
//! routes. This module only decides what a loaded bank means: which problems
//! the difficulty and category filters keep, which starter code a language
//! shows, and how a host run report updates the best score. It never executes
//! submitted code. A static snapshot has no practice export, so the tab stays
//! read-only and refuses new attempts.

use serde_json::{json, Value};

/// Shown when the host is a static snapshot or is missing. The problem bank
/// and attempt history live in local SQLite and are not part of a public export.
pub const SNAPSHOT_NOTE: &str = "This dashboard is running without the local host. Start hunt \
    serve or hunt demo to load the practice bank, run solutions, and record attempts. The \
    published snapshot does not include the problem bank, so the lab stays read-only.";

/// Shown while a live host has returned no problems.
pub const EMPTY_BANK_NOTE: &str = "No practice problems are loaded yet.";

/// Difficulty of a practice problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PracticeDifficulty {
    Easy,
    Medium,
    Hard,
}

impl PracticeDifficulty {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "easy" => Some(Self::Easy),
            "medium" => Some(Self::Medium),
            "hard" => Some(Self::Hard),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Medium => "medium",
            Self::Hard => "hard",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Easy => "Easy",
            Self::Medium => "Medium",
            Self::Hard => "Hard",
        }
    }

    pub fn badge_class(self) -> &'static str {
        match self {
            Self::Easy => "diff-badge diff-easy",
            Self::Medium => "diff-badge diff-medium",
            Self::Hard => "diff-badge diff-hard",
        }
    }
}

/// Language the host runner accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PracticeLanguage {
    #[default]
    Python,
    Rust,
    Cpp,
}

impl PracticeLanguage {
    pub const ALL: [PracticeLanguage; 3] = [Self::Python, Self::Rust, Self::Cpp];

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "python" => Some(Self::Python),
            "rust" => Some(Self::Rust),
            "cpp" | "c++" => Some(Self::Cpp),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::Rust => "rust",
            Self::Cpp => "cpp",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Python => "Python 3",
            Self::Rust => "Rust (2021)",
            Self::Cpp => "C++20",
        }
    }
}

/// Difficulty and source filters matching the static Practice Lab pills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PracticeFilter {
    #[default]
    All,
    Easy,
    Medium,
    Hard,
    Custom,
}

impl PracticeFilter {
    pub const ALL: [PracticeFilter; 5] = [
        Self::All,
        Self::Easy,
        Self::Medium,
        Self::Hard,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Easy => "Easy",
            Self::Medium => "Medium",
            Self::Hard => "Hard",
            Self::Custom => "Custom",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Easy => "easy",
            Self::Medium => "medium",
            Self::Hard => "hard",
            Self::Custom => "custom",
        }
    }
}

/// One stdin/stdout test case shown with a problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PracticeTestCase {
    pub label: String,
    pub input: String,
    pub expected_output: String,
}

/// One problem from `GET /api/practice/problems`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PracticeProblem {
    pub id: String,
    pub title: String,
    pub difficulty: PracticeDifficulty,
    pub category: String,
    pub prompt_md: String,
    pub constraints: String,
    pub hints: Vec<String>,
    pub starter_code_python: String,
    pub starter_code_rust: String,
    pub starter_code_cpp: String,
    pub test_cases: Vec<PracticeTestCase>,
    pub source_tag: String,
    pub attempt_count: usize,
    pub best_passed: usize,
    pub total_tests: usize,
    pub solved: bool,
}

impl PracticeProblem {
    pub fn is_custom(&self) -> bool {
        self.source_tag == "user_custom"
    }

    pub fn starter_code(&self, language: PracticeLanguage) -> &str {
        match language {
            PracticeLanguage::Python => &self.starter_code_python,
            PracticeLanguage::Rust => &self.starter_code_rust,
            PracticeLanguage::Cpp => &self.starter_code_cpp,
        }
    }

    pub fn best_score_label(&self) -> String {
        format!("{}/{}", self.best_passed, self.total_tests)
    }

    pub fn attempt_label(&self) -> String {
        match self.attempt_count {
            0 => "No attempts".to_owned(),
            1 => "1 attempt".to_owned(),
            n => format!("{n} attempts"),
        }
    }
}

/// One recorded attempt from `GET /api/practice/problems/{id}/attempts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PracticeAttempt {
    pub id: String,
    pub problem_id: String,
    pub language: PracticeLanguage,
    pub passed_tests: usize,
    pub total_tests: usize,
    pub runtime_ms: u64,
    pub notes: String,
    pub created_at: String,
}

impl PracticeAttempt {
    pub fn all_passed(&self) -> bool {
        self.total_tests > 0 && self.passed_tests >= self.total_tests
    }

    pub fn score_label(&self) -> String {
        format!("{}/{} passed", self.passed_tests, self.total_tests)
    }
}

/// One test-case result from a host run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PracticeCaseResult {
    pub label: String,
    pub input: String,
    pub expected_output: String,
    pub actual_output: String,
    pub stderr: String,
    pub passed: bool,
    pub timed_out: bool,
    pub elapsed_ms: u64,
}

/// Host run report from `POST /api/practice/problems/{id}/run`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PracticeRunReport {
    pub attempt_id: String,
    pub problem_id: String,
    pub language: PracticeLanguage,
    pub passed: usize,
    pub total: usize,
    pub all_passed: bool,
    pub compile_error: Option<String>,
    pub runtime_ms: u64,
    pub results: Vec<PracticeCaseResult>,
}

impl PracticeRunReport {
    pub fn summary_label(&self) -> String {
        if self.all_passed {
            format!("ALL PASSED · {} / {} tests", self.passed, self.total)
        } else {
            format!("{} / {} PASSED", self.passed, self.total)
        }
    }
}

/// Draft used to author a custom problem. The host stores it; this view does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomProblemDraft {
    pub title: String,
    pub difficulty: PracticeDifficulty,
    pub category: String,
    pub prompt_md: String,
    pub constraints: String,
    pub hints: String,
    pub cases: Vec<PracticeTestCase>,
}

impl Default for CustomProblemDraft {
    fn default() -> Self {
        Self {
            title: String::new(),
            difficulty: PracticeDifficulty::Medium,
            category: String::new(),
            prompt_md: String::new(),
            constraints: String::new(),
            hints: String::new(),
            cases: vec![PracticeTestCase {
                label: "Case 1".to_owned(),
                input: String::new(),
                expected_output: String::new(),
            }],
        }
    }
}

/// Why a custom problem or a run cannot be submitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PracticeWriteBlock {
    ReadOnly,
    EmptyTitle,
    EmptyPrompt,
    EmptyCode,
    MissingExpectedOutput,
    Host(String),
}

impl PracticeWriteBlock {
    pub fn message(&self) -> &str {
        match self {
            Self::ReadOnly => "The practice bank is read-only until the local host is available.",
            Self::EmptyTitle => "Custom problem title is required.",
            Self::EmptyPrompt => "Problem statement is required.",
            Self::EmptyCode => "Write or paste code in the editor before running tests.",
            Self::MissingExpectedOutput => {
                "Provide at least 1 test case with a non-empty expected output."
            }
            Self::Host(message) => message,
        }
    }
}

/// Decode `GET /api/practice/problems`.
pub fn problems_from_json(value: &Value) -> Result<Vec<PracticeProblem>, String> {
    let rows = value
        .get("problems")
        .and_then(Value::as_array)
        .ok_or_else(|| "practice list is missing a problems array".to_owned())?;
    rows.iter().map(problem_from_json).collect()
}

/// Decode one problem object.
pub fn problem_from_json(value: &Value) -> Result<PracticeProblem, String> {
    let id = required_str(value, "id")?;
    let title = optional_str(value, "title").unwrap_or_else(|| id.clone());
    let difficulty =
        PracticeDifficulty::parse(&optional_str(value, "difficulty").unwrap_or_default())
            .unwrap_or(PracticeDifficulty::Medium);
    let test_cases: Vec<PracticeTestCase> = value
        .get("test_cases")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().map(test_case_from_json).collect())
        .unwrap_or_default();
    let total_tests = usize_field(value, "total_tests").unwrap_or(test_cases.len());
    Ok(PracticeProblem {
        id,
        title,
        difficulty,
        category: optional_str(value, "category").unwrap_or_default(),
        prompt_md: optional_str(value, "prompt_md").unwrap_or_default(),
        constraints: optional_str(value, "constraints").unwrap_or_default(),
        hints: string_list(value.get("hints")),
        starter_code_python: optional_str(value, "starter_code_python").unwrap_or_default(),
        starter_code_rust: optional_str(value, "starter_code_rust").unwrap_or_default(),
        starter_code_cpp: optional_str(value, "starter_code_cpp").unwrap_or_default(),
        test_cases,
        source_tag: optional_str(value, "source_tag").unwrap_or_default(),
        attempt_count: usize_field(value, "attempt_count").unwrap_or(0),
        best_passed: usize_field(value, "best_passed").unwrap_or(0),
        total_tests,
        solved: value
            .get("solved")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// Decode `GET /api/practice/problems/{id}/attempts`.
pub fn attempts_from_json(value: &Value) -> Result<Vec<PracticeAttempt>, String> {
    let rows = value
        .get("attempts")
        .and_then(Value::as_array)
        .ok_or_else(|| "attempt list is missing an attempts array".to_owned())?;
    rows.iter().map(attempt_from_json).collect()
}

fn attempt_from_json(value: &Value) -> Result<PracticeAttempt, String> {
    Ok(PracticeAttempt {
        id: required_str(value, "id")?,
        problem_id: optional_str(value, "problem_id").unwrap_or_default(),
        language: PracticeLanguage::parse(&optional_str(value, "language").unwrap_or_default())
            .unwrap_or(PracticeLanguage::Python),
        passed_tests: usize_field(value, "passed_tests").unwrap_or(0),
        total_tests: usize_field(value, "total_tests").unwrap_or(0),
        runtime_ms: u64_field(value, "runtime_ms").unwrap_or(0),
        notes: optional_str(value, "notes").unwrap_or_default(),
        created_at: optional_str(value, "created_at").unwrap_or_default(),
    })
}

/// Decode `POST /api/practice/problems/{id}/run`.
pub fn run_from_json(value: &Value) -> Result<PracticeRunReport, String> {
    let results = value
        .get("results")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().map(case_result_from_json).collect())
        .unwrap_or_default();
    let compile_error = optional_str(value, "compile_error").filter(|text| !text.trim().is_empty());
    Ok(PracticeRunReport {
        attempt_id: optional_str(value, "attempt_id").unwrap_or_default(),
        problem_id: optional_str(value, "problem_id").unwrap_or_default(),
        language: PracticeLanguage::parse(&optional_str(value, "language").unwrap_or_default())
            .unwrap_or(PracticeLanguage::Python),
        passed: usize_field(value, "passed").unwrap_or(0),
        total: usize_field(value, "total").unwrap_or(0),
        all_passed: value
            .get("all_passed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        compile_error,
        runtime_ms: u64_field(value, "runtime_ms").unwrap_or(0),
        results,
    })
}

fn test_case_from_json(value: &Value) -> PracticeTestCase {
    PracticeTestCase {
        label: optional_str(value, "label").unwrap_or_else(|| "Sample".to_owned()),
        input: optional_str(value, "input").unwrap_or_default(),
        expected_output: optional_str(value, "expected_output").unwrap_or_default(),
    }
}

fn case_result_from_json(value: &Value) -> PracticeCaseResult {
    PracticeCaseResult {
        label: optional_str(value, "label").unwrap_or_else(|| "Test Case".to_owned()),
        input: optional_str(value, "input").unwrap_or_default(),
        expected_output: optional_str(value, "expected_output").unwrap_or_default(),
        actual_output: optional_str(value, "actual_output").unwrap_or_default(),
        stderr: optional_str(value, "stderr").unwrap_or_default(),
        passed: value
            .get("passed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        timed_out: value
            .get("timed_out")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        elapsed_ms: u64_field(value, "elapsed_ms").unwrap_or(0),
    }
}

/// Problems kept by the difficulty/source pill and an optional category.
pub fn filtered_problems<'a>(
    problems: &'a [PracticeProblem],
    filter: PracticeFilter,
    category: &str,
) -> Vec<&'a PracticeProblem> {
    let category = category.trim();
    problems
        .iter()
        .filter(|problem| matches_filter(problem, filter) && matches_category(problem, category))
        .collect()
}

fn matches_filter(problem: &PracticeProblem, filter: PracticeFilter) -> bool {
    match filter {
        PracticeFilter::All => true,
        PracticeFilter::Easy => problem.difficulty == PracticeDifficulty::Easy,
        PracticeFilter::Medium => problem.difficulty == PracticeDifficulty::Medium,
        PracticeFilter::Hard => problem.difficulty == PracticeDifficulty::Hard,
        PracticeFilter::Custom => problem.is_custom(),
    }
}

fn matches_category(problem: &PracticeProblem, category: &str) -> bool {
    category.is_empty() || problem.category.eq_ignore_ascii_case(category)
}

/// Unique categories in bank order, for the category filter.
pub fn categories(problems: &[PracticeProblem]) -> Vec<String> {
    let mut seen = Vec::new();
    for problem in problems {
        let category = problem.category.trim();
        if category.is_empty() {
            continue;
        }
        if !seen
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(category))
        {
            seen.push(category.to_owned());
        }
    }
    seen
}

/// Count of problems matching one pill, ignoring the category filter.
pub fn filter_count(problems: &[PracticeProblem], filter: PracticeFilter) -> usize {
    problems
        .iter()
        .filter(|problem| matches_filter(problem, filter))
        .count()
}

/// Solved / total label for the header pill.
pub fn progress_label(problems: &[PracticeProblem]) -> String {
    let solved = problems.iter().filter(|problem| problem.solved).count();
    format!("{solved} / {} Solved", problems.len())
}

/// Apply a scored host run to the in-memory bank. The host remains the source
/// of truth; this only updates the card until the next list refresh.
pub fn apply_scored_attempt(problem: &mut PracticeProblem, report: &PracticeRunReport) {
    problem.attempt_count = problem.attempt_count.saturating_add(1);
    if report.passed > problem.best_passed {
        problem.best_passed = report.passed;
    }
    if report.total > 0 {
        problem.total_tests = report.total;
    }
    if report.all_passed {
        problem.solved = true;
    }
}

/// JSON body for `POST /api/practice/problems/{id}/run`.
pub fn run_payload(
    language: PracticeLanguage,
    code: &str,
    notes: &str,
) -> Result<Value, PracticeWriteBlock> {
    if code.trim().is_empty() {
        return Err(PracticeWriteBlock::EmptyCode);
    }
    let mut body = json!({
        "language": language.as_str(),
        "code": code,
    });
    let notes = notes.trim();
    if !notes.is_empty() {
        body["notes"] = Value::String(notes.to_owned());
    }
    Ok(body)
}

/// JSON body for `POST /api/practice/problems`.
pub fn create_payload(draft: &CustomProblemDraft) -> Result<Value, PracticeWriteBlock> {
    let title = draft.title.trim();
    if title.is_empty() {
        return Err(PracticeWriteBlock::EmptyTitle);
    }
    let prompt = draft.prompt_md.trim();
    if prompt.is_empty() {
        return Err(PracticeWriteBlock::EmptyPrompt);
    }
    let cases: Vec<Value> = draft
        .cases
        .iter()
        .enumerate()
        .filter(|(_, case)| {
            !case.expected_output.trim().is_empty() || !case.input.trim().is_empty()
        })
        .map(|(index, case)| {
            json!({
                "label": if case.label.trim().is_empty() {
                    format!("Case {}", index + 1)
                } else {
                    case.label.trim().to_owned()
                },
                "input": case.input,
                "expected_output": case.expected_output.trim(),
            })
        })
        .collect();
    if cases.is_empty()
        || cases.iter().any(|case| {
            case.get("expected_output")
                .and_then(Value::as_str)
                .unwrap_or("")
                .is_empty()
        })
    {
        return Err(PracticeWriteBlock::MissingExpectedOutput);
    }
    let hints: Vec<String> = draft
        .hints
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    let category = draft.category.trim();
    Ok(json!({
        "title": title,
        "difficulty": draft.difficulty.as_str(),
        "category": if category.is_empty() { "custom" } else { category },
        "prompt_md": prompt,
        "constraints": draft.constraints.trim(),
        "hints": hints,
        "test_cases": cases,
    }))
}

/// Decode a created problem from `POST /api/practice/problems`.
pub fn created_problem_from_json(value: &Value) -> Result<PracticeProblem, String> {
    let problem = value
        .get("problem")
        .ok_or_else(|| "create response is missing the problem".to_owned())?;
    problem_from_json(problem)
}

/// Format a mock-interview stopwatch.
pub fn format_timer(total_seconds: u64) -> String {
    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let seconds = total_seconds % 60;
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

fn required_str(value: &Value, key: &str) -> Result<String, String> {
    optional_str(value, key)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| format!("practice payload is missing {key}"))
}

fn optional_str(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            value.get(key).and_then(|field| {
                if field.is_null() {
                    None
                } else {
                    field.as_str().map(str::to_owned)
                }
            })
        })
}

fn usize_field(value: &Value, key: &str) -> Option<usize> {
    value.get(key).and_then(|field| {
        field
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .or_else(|| field.as_i64().and_then(|n| usize::try_from(n).ok()))
    })
}

fn u64_field(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(rows)) => rows
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
            .collect(),
        Some(Value::String(text)) => text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problem(
        id: &str,
        difficulty: PracticeDifficulty,
        category: &str,
        source_tag: &str,
    ) -> PracticeProblem {
        PracticeProblem {
            id: id.to_owned(),
            title: id.to_owned(),
            difficulty,
            category: category.to_owned(),
            prompt_md: "Read stdin and print the answer.".to_owned(),
            constraints: "1 <= N <= 10".to_owned(),
            hints: vec!["Use a hash map.".to_owned()],
            starter_code_python: "print(0)".to_owned(),
            starter_code_rust: "fn main() {}".to_owned(),
            starter_code_cpp: "int main() {}".to_owned(),
            test_cases: vec![PracticeTestCase {
                label: "Case 1".to_owned(),
                input: "1 2".to_owned(),
                expected_output: "3".to_owned(),
            }],
            source_tag: source_tag.to_owned(),
            attempt_count: 0,
            best_passed: 0,
            total_tests: 1,
            solved: false,
        }
    }

    fn bank() -> Vec<PracticeProblem> {
        vec![
            problem("two-sum", PracticeDifficulty::Easy, "arrays", "builtin"),
            problem("lru", PracticeDifficulty::Medium, "systems", "builtin"),
            problem("scan", PracticeDifficulty::Hard, "gpu_systems", "builtin"),
            problem(
                "custom-ring",
                PracticeDifficulty::Medium,
                "systems",
                "user_custom",
            ),
        ]
    }

    #[test]
    fn difficulty_and_category_filters_hide_the_other_problems() {
        let problems = bank();
        let easy = filtered_problems(&problems, PracticeFilter::Easy, "");
        assert_eq!(
            easy.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["two-sum"]
        );

        let systems = filtered_problems(&problems, PracticeFilter::All, "systems");
        assert_eq!(
            systems.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["lru", "custom-ring"]
        );

        let custom = filtered_problems(&problems, PracticeFilter::Custom, "");
        assert_eq!(
            custom.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["custom-ring"]
        );

        let hard_gpu = filtered_problems(&problems, PracticeFilter::Hard, "gpu_systems");
        assert_eq!(hard_gpu.len(), 1);
        assert_eq!(hard_gpu[0].id, "scan");
        assert!(filtered_problems(&problems, PracticeFilter::Easy, "systems").is_empty());
    }

    #[test]
    fn scored_attempt_updates_best_score_without_running_code() {
        let mut problem = problem("two-sum", PracticeDifficulty::Easy, "arrays", "builtin");
        let report = run_from_json(&json!({
            "attempt_id": "attempt-1",
            "problem_id": "two-sum",
            "language": "python",
            "passed": 1,
            "total": 1,
            "all_passed": true,
            "compile_error": null,
            "runtime_ms": 12,
            "results": [{
                "label": "Case 1",
                "input": "1 2",
                "expected_output": "3",
                "actual_output": "3",
                "stderr": "",
                "passed": true,
                "timed_out": false,
                "elapsed_ms": 12
            }]
        }))
        .expect("run report");

        apply_scored_attempt(&mut problem, &report);
        assert_eq!(problem.attempt_count, 1);
        assert_eq!(problem.best_passed, 1);
        assert_eq!(problem.total_tests, 1);
        assert!(problem.solved);
        assert_eq!(problem.best_score_label(), "1/1");
        assert!(report.all_passed);
        assert_eq!(report.summary_label(), "ALL PASSED · 1 / 1 tests");
    }

    #[test]
    fn partial_score_keeps_the_problem_unsolved() {
        let mut problem = problem("lru", PracticeDifficulty::Medium, "systems", "builtin");
        problem.total_tests = 4;
        let report = PracticeRunReport {
            attempt_id: "attempt-2".to_owned(),
            problem_id: "lru".to_owned(),
            language: PracticeLanguage::Rust,
            passed: 2,
            total: 4,
            all_passed: false,
            compile_error: None,
            runtime_ms: 40,
            results: Vec::new(),
        };
        apply_scored_attempt(&mut problem, &report);
        assert_eq!(problem.best_passed, 2);
        assert!(!problem.solved);
        assert_eq!(problem.attempt_label(), "1 attempt");
    }

    #[test]
    fn problem_list_decodes_title_difficulty_category_and_scores() {
        let problems = problems_from_json(&json!({
            "problems": [{
                "id": "two-sum-indices",
                "title": "Two Sum",
                "difficulty": "easy",
                "category": "arrays",
                "prompt_md": "Find two indices.",
                "constraints": "n >= 2",
                "hints": ["Hash the complement."],
                "starter_code_python": "print(0)",
                "starter_code_rust": "",
                "starter_code_cpp": "",
                "test_cases": [{
                    "label": "Case 1",
                    "input": "2\n1 2\n3",
                    "expected_output": "0 1"
                }],
                "source_tag": "builtin",
                "attempt_count": 2,
                "best_passed": 1,
                "total_tests": 1,
                "solved": true
            }]
        }))
        .expect("problem list");
        assert_eq!(problems.len(), 1);
        let problem = &problems[0];
        assert_eq!(problem.title, "Two Sum");
        assert_eq!(problem.difficulty, PracticeDifficulty::Easy);
        assert_eq!(problem.category, "arrays");
        assert_eq!(problem.attempt_count, 2);
        assert_eq!(problem.best_score_label(), "1/1");
        assert_eq!(problem.hints, ["Hash the complement."]);
        assert_eq!(problem.test_cases[0].expected_output, "0 1");
        assert_eq!(progress_label(&problems), "1 / 1 Solved");
    }

    #[test]
    fn run_payload_refuses_empty_code_and_create_payload_requires_expected_output() {
        assert_eq!(
            run_payload(PracticeLanguage::Python, "   ", ""),
            Err(PracticeWriteBlock::EmptyCode)
        );
        let body = run_payload(PracticeLanguage::Cpp, "int main(){}", "dry run").unwrap();
        assert_eq!(body["language"], "cpp");
        assert_eq!(body["notes"], "dry run");

        let mut draft = CustomProblemDraft::default();
        assert_eq!(create_payload(&draft), Err(PracticeWriteBlock::EmptyTitle));
        draft.title = "Ring buffer".to_owned();
        assert_eq!(create_payload(&draft), Err(PracticeWriteBlock::EmptyPrompt));
        draft.prompt_md = "Simulate a ring.".to_owned();
        assert_eq!(
            create_payload(&draft),
            Err(PracticeWriteBlock::MissingExpectedOutput)
        );
        draft.cases[0].expected_output = "ok".to_owned();
        let created = create_payload(&draft).unwrap();
        assert_eq!(created["difficulty"], "medium");
        assert_eq!(created["category"], "custom");
    }

    #[test]
    fn timer_and_language_helpers_stay_stable() {
        assert_eq!(format_timer(0), "00:00");
        assert_eq!(format_timer(75), "01:15");
        assert_eq!(format_timer(3661), "01:01:01");
        assert_eq!(PracticeLanguage::parse("C++"), Some(PracticeLanguage::Cpp));
        let problem = problem("two-sum", PracticeDifficulty::Easy, "arrays", "builtin");
        assert_eq!(problem.starter_code(PracticeLanguage::Rust), "fn main() {}");
        assert_eq!(categories(&bank()), ["arrays", "systems", "gpu_systems"]);
        assert_eq!(filter_count(&bank(), PracticeFilter::Medium), 2);
    }

    #[test]
    fn snapshot_note_does_not_claim_an_exported_bank() {
        assert!(SNAPSHOT_NOTE.contains("does not include the problem bank"));
        assert!(!SNAPSHOT_NOTE.contains("style="));
    }
}
