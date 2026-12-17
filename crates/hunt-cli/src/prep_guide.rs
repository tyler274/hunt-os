#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command as ProcessCommand, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use hunt_domain::ApplicationStatus;
use hunt_search::{HybridIndex, SearchDocument, SearchQuery};
use hunt_store::{
    NewPrepStudyModule, PrepCitation, PrepDifficulty, PrepQuizQuestion, PrepStudyModule, PrepTrack,
    SqliteStore, StoreError,
};
use serde_json::{json, Value};

const GUIDE_PY_TIMEOUT: Duration = Duration::from_secs(20);

pub(crate) struct JsonEndpointResult {
    pub(crate) status: u16,
    pub(crate) reason: &'static str,
    pub(crate) body: Value,
}

impl JsonEndpointResult {
    pub(crate) fn ok(body: Value) -> Self {
        Self {
            status: 200,
            reason: "OK",
            body,
        }
    }

    pub(crate) fn created(body: Value) -> Self {
        Self {
            status: 201,
            reason: "Created",
            body,
        }
    }

    pub(crate) fn error(status: u16, reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            reason,
            body: json!({ "error": message.into() }),
        }
    }
}

fn citations_map(citations: &[PrepCitation]) -> BTreeMap<String, &PrepCitation> {
    citations.iter().map(|c| (c.cite_key.clone(), c)).collect()
}

pub(crate) fn handle_list_prep_modules(
    db_path: &Path,
    track_param: Option<&str>,
) -> JsonEndpointResult {
    let mut store = match SqliteStore::open(db_path) {
        Ok(s) => s,
        Err(err) => {
            return JsonEndpointResult::error(500, "Internal Server Error", err.to_string())
        }
    };
    if let Err(err) = store.seed_default_prep_studio_if_empty() {
        return JsonEndpointResult::error(500, "Internal Server Error", err.to_string());
    }

    let track = match track_param
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
    {
        Some(raw) => match PrepTrack::parse(raw) {
            Ok(t) => Some(t),
            Err(err) => return JsonEndpointResult::error(400, "Bad Request", err.to_string()),
        },
        None => None,
    };

    let modules = match store.list_prep_modules(track) {
        Ok(m) => m,
        Err(err) => {
            return JsonEndpointResult::error(500, "Internal Server Error", err.to_string())
        }
    };
    let citations = match store.list_prep_citations(None) {
        Ok(c) => c,
        Err(err) => {
            return JsonEndpointResult::error(500, "Internal Server Error", err.to_string())
        }
    };
    let summary = match store.summarize_prep_studio() {
        Ok(s) => s,
        Err(err) => {
            return JsonEndpointResult::error(500, "Internal Server Error", err.to_string())
        }
    };
    let by_key = citations_map(&citations);

    JsonEndpointResult::ok(json!({
        "modules": modules,
        "citations": citations,
        "citations_by_key": by_key,
        "summary": summary
    }))
}

pub(crate) fn handle_list_prep_citations(
    db_path: &Path,
    query: Option<&str>,
) -> JsonEndpointResult {
    let mut store = match SqliteStore::open(db_path) {
        Ok(s) => s,
        Err(err) => {
            return JsonEndpointResult::error(500, "Internal Server Error", err.to_string())
        }
    };
    if let Err(err) = store.seed_default_prep_studio_if_empty() {
        return JsonEndpointResult::error(500, "Internal Server Error", err.to_string());
    }

    let citations = match store.list_prep_citations(query) {
        Ok(c) => c,
        Err(err) => {
            return JsonEndpointResult::error(500, "Internal Server Error", err.to_string())
        }
    };
    let total = citations.len();
    let by_key = citations_map(&citations);
    JsonEndpointResult::ok(json!({
        "citations": citations,
        "citations_by_key": by_key,
        "total": total
    }))
}

fn parse_quiz_array(raw: Option<&Value>) -> Result<Vec<PrepQuizQuestion>, String> {
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    if val.is_null() {
        return Ok(Vec::new());
    }
    let Some(arr) = val.as_array() else {
        return Err("field 'quiz' must be an array".to_owned());
    };
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            return Err("each quiz item must be a JSON object".to_owned());
        };
        let question = obj
            .get("question")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let answer = obj
            .get("answer")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        if question.is_empty() || answer.is_empty() {
            continue;
        }
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("q-{}", idx + 1));
        let hint = obj
            .get("hint")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let citation_keys = obj
            .get("citation_keys")
            .and_then(Value::as_array)
            .map(|keys| {
                keys.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        out.push(PrepQuizQuestion {
            id,
            question,
            hint,
            answer,
            citation_keys,
        });
    }
    Ok(out)
}

pub(crate) fn handle_create_prep_module(db_path: &Path, body: &[u8]) -> JsonEndpointResult {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(err) => {
            return JsonEndpointResult::error(400, "Bad Request", format!("invalid JSON: {err}"))
        }
    };
    let title = parsed
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let track_raw = parsed
        .get("track")
        .and_then(Value::as_str)
        .unwrap_or("custom");
    let track = match PrepTrack::parse(track_raw) {
        Ok(t) => t,
        Err(err) => return JsonEndpointResult::error(400, "Bad Request", err.to_string()),
    };
    let diff_raw = parsed
        .get("difficulty")
        .and_then(Value::as_str)
        .unwrap_or("beginner");
    let difficulty = match PrepDifficulty::parse(diff_raw) {
        Ok(d) => d,
        Err(err) => return JsonEndpointResult::error(400, "Bad Request", err.to_string()),
    };
    let plain_english_summary = parsed
        .get("plain_english_summary")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let body_markdown = parsed
        .get("body_markdown")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let quiz = match parse_quiz_array(parsed.get("quiz")) {
        Ok(q) => q,
        Err(msg) => return JsonEndpointResult::error(400, "Bad Request", msg),
    };
    let linked_application_id = parsed
        .get("linked_application_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let mut store = match SqliteStore::open(db_path) {
        Ok(s) => s,
        Err(err) => {
            return JsonEndpointResult::error(500, "Internal Server Error", err.to_string())
        }
    };
    let _ = store.seed_default_prep_studio_if_empty();

    let created = match store.create_prep_module(NewPrepStudyModule {
        title,
        track,
        difficulty,
        plain_english_summary,
        body_markdown,
        quiz,
        linked_application_id,
    }) {
        Ok(m) => m,
        Err(StoreError::InvalidPrepModule(msg)) => {
            return JsonEndpointResult::error(400, "Bad Request", msg);
        }
        Err(StoreError::PiiDetected(err)) => {
            return JsonEndpointResult::error(400, "Bad Request", err.to_string());
        }
        Err(err) => {
            return JsonEndpointResult::error(500, "Internal Server Error", err.to_string())
        }
    };
    let citations = store.list_prep_citations(None).unwrap_or_default();
    let summary = match store.summarize_prep_studio() {
        Ok(s) => s,
        Err(err) => {
            return JsonEndpointResult::error(500, "Internal Server Error", err.to_string())
        }
    };
    JsonEndpointResult::created(json!({
        "module": created,
        "citations_by_key": citations_map(&citations),
        "summary": summary
    }))
}

pub(crate) fn handle_record_prep_progress(
    db_path: &Path,
    module_id: &str,
    body: &[u8],
) -> JsonEndpointResult {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(err) => {
            return JsonEndpointResult::error(400, "Bad Request", format!("invalid JSON: {err}"))
        }
    };
    let question_id = parsed
        .get("question_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if question_id.is_empty() {
        return JsonEndpointResult::error(
            400,
            "Bad Request",
            "field 'question_id' must be a non-empty string",
        );
    }
    let understood = parsed
        .get("understood")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let mut store = match SqliteStore::open(db_path) {
        Ok(s) => s,
        Err(err) => {
            return JsonEndpointResult::error(500, "Internal Server Error", err.to_string())
        }
    };
    let _ = store.seed_default_prep_studio_if_empty();

    let updated = match store.record_prep_module_progress(module_id, question_id, understood) {
        Ok(m) => m,
        Err(StoreError::PrepModuleNotFound(id)) => {
            return JsonEndpointResult::error(
                404,
                "Not Found",
                format!("prep study module '{id}' not found"),
            );
        }
        Err(StoreError::InvalidPrepModule(msg)) => {
            return JsonEndpointResult::error(400, "Bad Request", msg);
        }
        Err(err) => {
            return JsonEndpointResult::error(500, "Internal Server Error", err.to_string())
        }
    };
    let summary = match store.summarize_prep_studio() {
        Ok(s) => s,
        Err(err) => {
            return JsonEndpointResult::error(500, "Internal Server Error", err.to_string())
        }
    };
    JsonEndpointResult::ok(json!({
        "module": updated,
        "summary": summary
    }))
}

pub(crate) fn handle_list_guide_tools() -> JsonEndpointResult {
    JsonEndpointResult::ok(json!({
        "tools": [
            {
                "name": "navigate_app",
                "description": "Suggest and offer a 1-click guided button to open any HuntOS tab (Overview, Ledger, Discover, Apply Queue, Answer Vault, Interview Prep, Watchlist, Practice Lab, or Contracts).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "tab": { "type": "string" },
                        "reason": { "type": "string" }
                    },
                    "required": ["tab", "reason"]
                }
            },
            {
                "name": "search_workspace",
                "description": "Search your live HuntOS workspace with hybrid full-text + vector search across applications, study modules, citations, and saved answers.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string" }
                    },
                    "required": ["query"]
                }
            },
            {
                "name": "summarize_next_steps",
                "description": "Read active deadlines, queued applications, and interview prep mastery progress to suggest calm plain-English next steps.",
                "parameters": { "type": "object", "properties": {} }
            },
            {
                "name": "explain_concept",
                "description": "Explain any job-search, workplace, or technical term in clear plain English with clickable verified citations.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "term_or_question": { "type": "string" }
                    },
                    "required": ["term_or_question"]
                }
            },
            {
                "name": "create_study_guide",
                "description": "Generate and save a tailored plain-English cited interview study guide with interactive quiz cards for any profession.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "role_title": { "type": "string" },
                        "background_level": { "type": "string" }
                    },
                    "required": ["role_title"]
                }
            },
            {
                "name": "prepare_application_checklist",
                "description": "Build a step-by-step plain-English checklist of documents and answers needed before applying.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "company_or_role": { "type": "string" }
                    },
                    "required": ["company_or_role"]
                }
            }
        ],
        "quick_starts": [
            {
                "id": "walkthrough",
                "label": "Walk me through HuntOS",
                "prompt": "Walk me through HuntOS in plain English — I am new here and want to know where to start."
            },
            {
                "id": "next-steps",
                "label": "What should I do next?",
                "prompt": "What should I do next based on my deadlines, queued applications, and study progress?"
            },
            {
                "id": "explain-ats",
                "label": "Explain ATS & resumes in plain English",
                "prompt": "Explain ATS, resumes, and voluntary demographic questions in plain English with citations."
            },
            {
                "id": "quiz-me",
                "label": "Quiz me with cited explanations",
                "prompt": "Give me a friendly behavioral STAR interview practice question with a cited explanation."
            },
            {
                "id": "build-guide",
                "label": "Build a study guide for a new career",
                "prompt": "Build a beginner study guide for a Medical Front Desk Coordinator role."
            }
        ]
    }))
}

fn friendly_tab_label(tab: &str) -> (&'static str, &'static str) {
    match tab {
        "overview" => ("overview", "Overview"),
        "ledger" => ("ledger", "Applications Ledger"),
        "discover" => ("discover", "Discover Roles"),
        "apply" => ("apply", "Apply Queue"),
        "resumes" => ("resumes", "Resumes"),
        "answers" => ("answers", "Answer Vault"),
        "contracts" => ("contracts", "Contracts & B2B"),
        "threads" => ("threads", "Recruiter Threads"),
        "prep" => ("prep", "Interview Prep"),
        "practice" => ("practice", "Practice Lab"),
        "swarm" => ("swarm", "Swarm & Chat"),
        "watchlist" => ("watchlist", "Watchlist"),
        _ => ("overview", "Overview"),
    }
}

fn extract_citation_keys(text: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 7 < bytes.len() {
        if &bytes[i..i + 6] == b"[cite:" {
            if let Some(rel_end) = text[i + 6..].find(']') {
                let key = text[i + 6..i + 6 + rel_end].trim().to_ascii_lowercase();
                if !key.is_empty() && !keys.contains(&key) {
                    keys.push(key);
                }
                i += 6 + rel_end + 1;
                continue;
            }
        }
        i += 1;
    }
    keys
}

fn extract_role_title_from_message(message: &str) -> String {
    let lower = message.to_ascii_lowercase();
    for marker in [
        "study guide for a ",
        "study guide for an ",
        "study guide for the ",
        "study guide for ",
        "prep guide for a ",
        "prep guide for an ",
        "prep guide for ",
        "career as a ",
        "career as an ",
        "career in ",
        "prepare for a ",
        "prepare for an ",
        "prepare for ",
    ] {
        if let Some(idx) = lower.find(marker) {
            let tail = &message[idx + marker.len()..];
            let cleaned = tail
                .trim_end_matches(['.', '?', '!', ' '])
                .trim_end_matches(" role")
                .trim_end_matches(" job")
                .trim_end_matches(" interview")
                .trim();
            if !cleaned.is_empty() && !cleaned.eq_ignore_ascii_case("a new career") {
                return cleaned.chars().take(72).collect();
            }
        }
    }
    "Career Transition & Frontline Operations".to_owned()
}

fn infer_track_and_cites(role_title: &str) -> (PrepTrack, &'static str, &'static str) {
    let lower = role_title.to_ascii_lowercase();
    if [
        "nurse",
        "medical",
        "clinic",
        "health",
        "patient",
        "dental",
        "pharmacy",
        "hospital",
        "front desk",
        "care",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
    {
        return (PrepTrack::HealthcareOps, "hhs-hipaa", "star-method");
    }
    if [
        "warehouse",
        "logistics",
        "forklift",
        "driver",
        "electrician",
        "technician",
        "mechanic",
        "maintenance",
        "operations",
        "manufacturing",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
    {
        return (PrepTrack::TradesOperations, "osha-safety", "star-method");
    }
    if [
        "finance",
        "account",
        "bookkeep",
        "admin",
        "office",
        "coordinator",
        "assistant",
        "analyst",
        "payroll",
        "hr",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
    {
        return (PrepTrack::FinanceBusiness, "bls-ooh", "onet-skills");
    }
    if [
        "software",
        "engineer",
        "developer",
        "rust",
        "cuda",
        "gpu",
        "systems",
        "backend",
        "frontend",
        "cloud",
        "security",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
    {
        return (PrepTrack::SystemsEngineering, "rust-ownership", "mdn-http");
    }
    (PrepTrack::GeneralCareer, "bls-ooh", "onet-skills")
}

fn build_workspace_search_hits(store: &SqliteStore, query: &str) -> Vec<Value> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let mut docs = Vec::new();
    if let Ok(opps) = store.list_opportunities() {
        for opp in opps {
            docs.push(SearchDocument {
                id: opp.id.as_str().to_owned(),
                kind: "opportunity".to_owned(),
                title: format!("{} — {}", opp.company_name, opp.role),
                subtitle: format!("{} · {}", opp.location, opp.status.as_tracker_str()),
                body: opp.notes,
                tags: vec![opp.company_slug.as_str().to_owned()],
                facets: BTreeMap::new(),
            });
        }
    }
    if let Ok(modules) = store.list_prep_modules(None) {
        for m in modules {
            docs.push(SearchDocument {
                id: m.id,
                kind: "prep_module".to_owned(),
                title: m.title,
                subtitle: format!("{} · {}% mastery", m.track.as_str(), m.mastery_pct),
                body: format!("{} {}", m.plain_english_summary, m.body_markdown),
                tags: vec![
                    m.track.as_str().to_owned(),
                    m.difficulty.as_str().to_owned(),
                ],
                facets: BTreeMap::new(),
            });
        }
    }
    if let Ok(cites) = store.list_prep_citations(None) {
        for c in cites {
            docs.push(SearchDocument {
                id: c.cite_key.clone(),
                kind: "citation".to_owned(),
                title: c.title,
                subtitle: c.source_org,
                body: format!("{} {}", c.plain_english_note, c.key_takeaway),
                tags: vec![c.cite_key, c.topic_tag],
                facets: BTreeMap::new(),
            });
        }
    }
    if let Ok((answers, _)) = store.list_candidate_answers(None, None) {
        for a in answers {
            docs.push(SearchDocument {
                id: a.id,
                kind: "answer".to_owned(),
                title: a.question_pattern,
                subtitle: a.category.as_str().to_owned(),
                body: a.answer_text,
                tags: vec![a.status.as_str().to_owned()],
                facets: BTreeMap::new(),
            });
        }
    }
    let Ok(index) = HybridIndex::from_documents(docs) else {
        return Vec::new();
    };
    let Ok(page) = index.search(&SearchQuery::new(q).with_limit(5)) else {
        return Vec::new();
    };
    page.hits
        .into_iter()
        .map(|h| {
            json!({
                "id": h.id,
                "kind": h.kind,
                "title": h.title,
                "subtitle": h.subtitle,
                "score": h.score
            })
        })
        .collect()
}

fn try_python_gemini_career_guide(
    orch_dir: &Path,
    message: &str,
    context: &Value,
    demo_mode: bool,
) -> Option<Value> {
    if demo_mode {
        return None;
    }
    let has_key = std::env::var("GEMINI_API_KEY")
        .ok()
        .is_some_and(|v| !v.trim().is_empty());
    if !has_key {
        return None;
    }
    let req_payload = json!({
        "message": message,
        "context": context,
        "demo_mode": demo_mode
    });
    let serialized = serde_json::to_vec(&req_payload).ok()?;

    let mut child = ProcessCommand::new("python3")
        .args(["-m", "hunt_orchestrator.career_guide"])
        .env("PYTHONPATH", orch_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin_pipe) = child.stdin.take() {
        let _ = stdin_pipe.write_all(&serialized);
    }

    let deadline = Instant::now() + GUIDE_PY_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let output = child.wait_with_output().ok()?;
                let stdout = String::from_utf8_lossy(&output.stdout);
                return serde_json::from_str::<Value>(stdout.trim()).ok();
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn persist_created_module_from_value(
    store: &mut SqliteStore,
    raw: &Value,
) -> Option<PrepStudyModule> {
    let title = raw.get("title")?.as_str()?.trim().to_owned();
    let body_markdown = raw.get("body_markdown")?.as_str()?.trim().to_owned();
    let track = PrepTrack::parse(raw.get("track").and_then(Value::as_str).unwrap_or("custom"))
        .unwrap_or(PrepTrack::Custom);
    let difficulty = PrepDifficulty::parse(
        raw.get("difficulty")
            .and_then(Value::as_str)
            .unwrap_or("beginner"),
    )
    .unwrap_or(PrepDifficulty::Beginner);
    let plain_english_summary = raw
        .get("plain_english_summary")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let quiz = parse_quiz_array(raw.get("quiz")).unwrap_or_default();
    store
        .create_prep_module(NewPrepStudyModule {
            title,
            track,
            difficulty,
            plain_english_summary,
            body_markdown,
            quiz,
            linked_application_id: None,
        })
        .ok()
}

pub(crate) fn handle_guide_chat(
    db_path: &Path,
    orch_dir: Option<&Path>,
    demo_mode: bool,
    body: &[u8],
) -> JsonEndpointResult {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(err) => {
            return JsonEndpointResult::error(400, "Bad Request", format!("invalid JSON: {err}"))
        }
    };
    let raw_msg = parsed
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let message = if raw_msg.is_empty() {
        "Walk me through HuntOS"
    } else {
        raw_msg
    };

    let mut store = match SqliteStore::open(db_path) {
        Ok(s) => s,
        Err(err) => {
            return JsonEndpointResult::error(500, "Internal Server Error", err.to_string())
        }
    };
    if let Err(err) = store.seed_default_prep_studio_if_empty() {
        return JsonEndpointResult::error(500, "Internal Server Error", err.to_string());
    }

    let opps = store.list_opportunities().unwrap_or_default();
    let submitted_total = opps
        .iter()
        .filter(|o| {
            matches!(
                o.status,
                ApplicationStatus::Submitted
                    | ApplicationStatus::Interview
                    | ApplicationStatus::PriorActive
            )
        })
        .count();
    let interviews = opps
        .iter()
        .filter(|o| o.status == ApplicationStatus::Interview)
        .count();
    let queued = opps
        .iter()
        .filter(|o| {
            matches!(
                o.status,
                ApplicationStatus::Queued
                    | ApplicationStatus::ReadyToSubmit
                    | ApplicationStatus::ActionNeeded
            )
        })
        .count();
    let assessments = store
        .list_assessments()
        .map_or_else(|_| Vec::new(), |(list, _)| list);
    let active_deadlines: Vec<Value> = assessments
        .iter()
        .filter(|a| a.status != hunt_store::AssessmentStatus::Completed)
        .take(5)
        .map(|a| json!({ "company": a.company, "title": a.title, "due_at": a.due_at }))
        .collect();
    let prep_summary = store.summarize_prep_studio().ok();
    let avg_mastery = prep_summary.as_ref().map_or(0, |s| s.average_mastery_pct);
    let total_modules = prep_summary.as_ref().map_or(0, |s| s.total_modules);

    let search_hits = build_workspace_search_hits(&store, message);
    let context_json = json!({
        "summary": {
            "submitted_total": submitted_total,
            "queued": queued,
            "interviews": interviews,
            "average_mastery_pct": avg_mastery,
            "total_modules": total_modules
        },
        "deadlines": active_deadlines,
        "search_hits": search_hits
    });

    // Optional live Gemini tool-calling loop via Python orchestrator when GEMINI_API_KEY is present.
    if let Some(dir) = orch_dir {
        if let Some(mut py_resp) =
            try_python_gemini_career_guide(dir, message, &context_json, demo_mode)
        {
            let mut persisted_module = None;
            if let Some(draft) = py_resp.get("created_module").filter(|v| v.is_object()) {
                persisted_module = persist_created_module_from_value(&mut store, draft);
            }
            if let Some(saved) = persisted_module {
                if let Some(obj) = py_resp.as_object_mut() {
                    obj.insert("created_module".to_owned(), json!(saved));
                }
            }
            let citations = store.list_prep_citations(None).unwrap_or_default();
            if let Some(obj) = py_resp.as_object_mut() {
                obj.insert(
                    "citations_by_key".to_owned(),
                    json!(citations_map(&citations)),
                );
            }
            return JsonEndpointResult::ok(py_resp);
        }
    }

    // Deterministic zero-API-key local tool-calling router executing real SeaORM + hunt-search tools.
    let lower = message.to_ascii_lowercase();
    let mut tool_calls: Vec<Value> = Vec::new();
    let mut ui_actions: Vec<Value> = Vec::new();
    let mut created_module: Option<PrepStudyModule> = None;

    let push_nav = |actions: &mut Vec<Value>, tab: &str, reason: &str| {
        let (slug, label) = friendly_tab_label(tab);
        if !actions
            .iter()
            .any(|a| a.get("tab").and_then(Value::as_str) == Some(slug))
        {
            actions.push(json!({
                "type": "navigate",
                "tab": slug,
                "label": format!("Go to {label} →"),
                "reason": reason
            }));
        }
    };

    let reply = if [
        "walk me through",
        "new here",
        "how do i use",
        "where to start",
        "tour",
        "overwhelmed",
    ]
    .iter()
    .any(|k| lower.contains(k))
    {
        tool_calls.push(json!({
            "tool": "summarize_next_steps",
            "arguments": {},
            "summary": format!("{} deadlines · {} queued · {}% prep mastery", active_deadlines.len(), queued, avg_mastery)
        }));
        tool_calls.push(json!({
            "tool": "navigate_app",
            "arguments": { "tab": "prep", "reason": "Start with plain-English Interview Prep guides and cited tooltips." },
            "summary": "Suggested opening Interview Prep"
        }));
        push_nav(
            &mut ui_actions,
            "prep",
            "Start with plain-English Interview Prep guides and clickable citation tooltips.",
        );
        push_nav(
            &mut ui_actions,
            "answers",
            "Save common application answers once in your Answer Vault.",
        );
        push_nav(
            &mut ui_actions,
            "overview",
            "Check upcoming deadlines and your overall progress.",
        );

        format!(
            "Welcome to **HuntOS**! You do **not** need any coding or STEM background to use this app. Here is the calm 4-step path:\n\n\
             1. **Interview Prep** — Read short plain-English study guides with clickable citation pills (like this one [cite:ats-keywords]) and 3-question self-checks.\n\
             2. **Discover & Ledger** — Browse job openings and keep all applications in one clean list [cite:bls-ooh].\n\
             3. **Answer Vault & Apply Queue** — Save common application answers once so you never retype them, with full human control before submitting [cite:eeoc-rights].\n\
             4. **Overview** — Track upcoming deadlines and celebrate progress.\n\n\
             **Your live workspace snapshot:** {submitted_total} submitted, {queued} queued, {interviews} active interview(s), {} upcoming deadline(s), and **{avg_mastery}%** study mastery across {total_modules} modules.",
            active_deadlines.len()
        )
    } else if [
        "build a study guide",
        "create a study guide",
        "study guide for",
        "prep guide for",
        "new study guide",
        "build a beginner study guide",
    ]
    .iter()
    .any(|k| lower.contains(k))
    {
        let role_title = extract_role_title_from_message(message);
        let difficulty = if lower.contains("advanced") || lower.contains("senior") {
            PrepDifficulty::Advanced
        } else if lower.contains("intermediate") {
            PrepDifficulty::Intermediate
        } else {
            PrepDifficulty::Beginner
        };
        let (track, primary_cite, secondary_cite) = infer_track_and_cites(&role_title);
        let module_title = format!("{role_title} — Interview Study Guide");
        let summary_text = format!(
            "Plain-English interview preparation guide for {role_title} with verified citations and 3 interactive self-check quiz cards."
        );
        let body_md = format!(
            "Preparing for a **{role_title}** role does not require memorizing jargon. Focus on three practical habits:\n\n\
             - **Know the daily workflow:** Review typical duties and local wage ranges so you feel grounded [cite:{primary_cite}] [cite:bls-ooh].\n\
             - **Highlight transferable strengths:** Translate everyday experience into the posting's plain words [cite:onet-skills] [cite:ats-keywords].\n\
             - **Rehearse 2–3 STAR stories:** Keep your examples focused on the Action you took and the Result [cite:{secondary_cite}]."
        );
        let quiz = vec![
            PrepQuizQuestion {
                id: "q-1".to_owned(),
                question: format!("How can you prove readiness for {role_title} even if your previous title was different?"),
                hint: "Connect your everyday habits to the posting's core duties.".to_owned(),
                answer: "Translate your real-world habits—reliability, clear communication, and accurate follow-through—using the exact transferable skill phrasing in the posting [cite:onet-skills] [cite:ats-keywords].".to_owned(),
                citation_keys: vec!["onet-skills".to_owned(), "ats-keywords".to_owned()],
            },
            PrepQuizQuestion {
                id: "q-2".to_owned(),
                question: format!("What 4-step outline keeps your {role_title} behavioral answers focused and confident?"),
                hint: "Situation, Task, Action, Result.".to_owned(),
                answer: "Use the STAR method—spend half your answer on the specific Action you personally took and finish with the concrete Result [cite:star-method].".to_owned(),
                citation_keys: vec!["star-method".to_owned()],
            },
            PrepQuizQuestion {
                id: "q-3".to_owned(),
                question: format!("Which professional standard builds immediate trust in a {role_title} interview?"),
                hint: "Think about safety, privacy, checklists, and clear escalation.".to_owned(),
                answer: format!("Following written standards consistently and communicating calmly under pressure demonstrates readiness [cite:{primary_cite}] [cite:bls-ooh]."),
                citation_keys: vec![primary_cite.to_owned(), "bls-ooh".to_owned()],
            },
        ];

        match store.create_prep_module(NewPrepStudyModule {
            title: module_title.clone(),
            track,
            difficulty,
            plain_english_summary: summary_text.clone(),
            body_markdown: body_md,
            quiz,
            linked_application_id: None,
        }) {
            Ok(saved) => {
                tool_calls.push(json!({
                    "tool": "create_study_guide",
                    "arguments": { "role_title": role_title, "background_level": difficulty.as_str() },
                    "summary": format!("Saved '{}' ({})", saved.title, saved.track.as_str())
                }));
                tool_calls.push(json!({
                    "tool": "navigate_app",
                    "arguments": { "tab": "prep", "reason": "Open your newly created study guide and try the 3 quiz cards." },
                    "summary": "Suggested opening Interview Prep"
                }));
                push_nav(
                    &mut ui_actions,
                    "prep",
                    "Open your newly created study guide in Interview Prep Studio.",
                );
                let title_copy = saved.title.clone();
                created_module = Some(saved);
                format!(
                    "I generated and saved a tailored **{}** study guide: **{title_copy}**!\n\n\
                     {summary_text}\n\n\
                     It includes verified citations ([cite:{primary_cite}] [cite:onet-skills] [cite:star-method]) and **3 self-check quiz cards** saved in your local database. Click **Go to Interview Prep →** below to start studying.",
                    difficulty.as_str()
                )
            }
            Err(err) => format!(
                "I could not save that study guide because of a safety validation check ({err}). Try a plain role title without personal contact details."
            ),
        }
    } else if [
        "checklist",
        "ready to apply",
        "prepare to apply",
        "what do i need to apply",
    ]
    .iter()
    .any(|k| lower.contains(k))
    {
        let target = message.trim();
        tool_calls.push(json!({
            "tool": "prepare_application_checklist",
            "arguments": { "company_or_role": target },
            "summary": "Built 5-step plain-English application checklist"
        }));
        push_nav(
            &mut ui_actions,
            "answers",
            "Confirm your reusable answers in Answer Vault first.",
        );
        push_nav(
            &mut ui_actions,
            "apply",
            "Launch a dry-run preflight in Apply Queue when ready.",
        );
        "Here is your calm 5-step plain-English application checklist:\n\n\
         - **1. Clean 1-page resume:** Match the job posting's everyday skill words honestly so Applicant Tracking Systems read it cleanly [cite:ats-keywords].\n\
         - **2. Reusable Answer Vault:** Save work authorization, availability, and short motivation answers once so you never retype them.\n\
         - **3. Grounded pay range:** Check local BLS wage data before answering expected compensation [cite:bls-wage].\n\
         - **4. Voluntary demographic fields:** EEO questions are strictly optional under federal guidelines [cite:eeoc-rights].\n\
         - **5. Human-gated submission:** HuntOS pauses on unknown questions or human verification checks so nothing submits without your review."
            .to_owned()
    } else if [
        "what should i do next",
        "next step",
        "deadlines",
        "my progress",
        "status",
    ]
    .iter()
    .any(|k| lower.contains(k))
    {
        tool_calls.push(json!({
            "tool": "summarize_next_steps",
            "arguments": {},
            "summary": format!("{} deadlines · {} queued · {}% mastery", active_deadlines.len(), queued, avg_mastery)
        }));
        push_nav(
            &mut ui_actions,
            "overview",
            "Review your active deadlines and pipeline status.",
        );
        push_nav(
            &mut ui_actions,
            "prep",
            "Complete a 3-question cited self-check to raise your mastery.",
        );
        if queued > 0 {
            push_nav(
                &mut ui_actions,
                "apply",
                "Run a safe dry-run preflight on your queued applications.",
            );
        }

        let mut bullets = Vec::new();
        if !active_deadlines.is_empty() {
            bullets.push(format!(
                "- **Check your {} upcoming deadline(s)** on Overview so nothing catches you off guard.",
                active_deadlines.len()
            ));
        }
        if interviews > 0 {
            bullets.push(format!(
                "- **Prepare for your {interviews} active interview(s)** using STAR stories [cite:star-method] and Interview Prep Studio."
            ));
        }
        if queued > 0 {
            bullets.push(format!(
                "- **Review {queued} queued role(s)** in Answer Vault and Apply Queue (always dry-run first)."
            ));
        }
        bullets.push(format!(
            "- **Keep building confidence:** Your Interview Prep Studio mastery is currently **{avg_mastery}%** across {total_modules} study guide(s) [cite:onet-skills]."
        ));
        format!(
            "Here are your highest-impact next steps right now:\n\n{}",
            bullets.join("\n")
        )
    } else if ["quiz me", "practice question", "mock question"]
        .iter()
        .any(|k| lower.contains(k))
    {
        tool_calls.push(json!({
            "tool": "explain_concept",
            "arguments": { "term_or_question": "STAR behavioral interview" },
            "summary": "Generated cited STAR interview practice question"
        }));
        push_nav(
            &mut ui_actions,
            "prep",
            "Try interactive quiz cards with instant hints and mastery tracking.",
        );
        "Let's do a friendly, low-pressure practice question!\n\n\
         **Question:** *Tell me about a time you helped a frustrated customer, teammate, or family member work through a stressful problem.*\n\n\
         **How to structure your answer with STAR [cite:star-method]:**\n\
         - **Situation & Task (30%):** Give 1–2 sentences of context.\n\
         - **Action (50%):** Walk through the calm, specific steps YOU took.\n\
         - **Result (20%):** Share what improved and what you learned.\n\n\
         Everyday work, school, and volunteer moments count strongly as transferable skills [cite:onet-skills]. Open **Interview Prep** to test yourself with interactive quiz cards!"
            .to_owned()
    } else if ["search", "find my", "look up", "where is"]
        .iter()
        .any(|k| lower.contains(k))
    {
        tool_calls.push(json!({
            "tool": "search_workspace",
            "arguments": { "query": message },
            "summary": format!("Found {} match(es) via hunt-search", search_hits.len())
        }));
        if search_hits.is_empty() {
            tool_calls.push(json!({
                "tool": "explain_concept",
                "arguments": { "term_or_question": message },
                "summary": "Provided plain-English cited explanation"
            }));
            push_nav(
                &mut ui_actions,
                "prep",
                "Browse plain-English study guides and verified citations.",
            );
            "I didn't find a saved item matching that query yet. You can start by checking transferable skills [cite:onet-skills] and career profiles [cite:bls-ooh], or ask me to **build a study guide** for any job title!".to_owned()
        } else {
            let lines: Vec<String> = search_hits
                .iter()
                .map(|h| {
                    format!(
                        "- **{}** ({} — {})",
                        h.get("title").and_then(Value::as_str).unwrap_or(""),
                        h.get("kind").and_then(Value::as_str).unwrap_or("item"),
                        h.get("subtitle").and_then(Value::as_str).unwrap_or("")
                    )
                })
                .collect();
            push_nav(
                &mut ui_actions,
                "prep",
                "Explore matching study modules and citations in Interview Prep.",
            );
            format!(
                "Here is what I found across your HuntOS workspace using hybrid search:\n\n{}",
                lines.join("\n")
            )
        }
    } else {
        tool_calls.push(json!({
            "tool": "explain_concept",
            "arguments": { "term_or_question": message },
            "summary": "Explained concept in plain English with verified citations"
        }));
        push_nav(
            &mut ui_actions,
            "prep",
            "Explore full cited study guides and self-check quizzes in Interview Prep.",
        );
        if ["ats", "resume", "keyword", "eeoc", "demographic"]
            .iter()
            .any(|k| lower.contains(k))
        {
            "An **Applicant Tracking System (ATS)** is simply the searchable folder employers use to organize incoming applications [cite:ats-keywords]. Keep your resume clean, single-column, and aligned honestly with the job posting's everyday skill words.\n\n\
             Voluntary demographic (EEO) questions at the end of applications are protected by federal rules and never hurt your chances if you prefer not to answer [cite:eeoc-rights]."
                .to_owned()
        } else if [
            "hipaa",
            "patient",
            "clinic",
            "medical",
            "healthcare",
            "nurse",
        ]
        .iter()
        .any(|k| lower.contains(k))
        {
            "**HIPAA** is the U.S. privacy rule that safeguards patient health details [cite:hhs-hipaa]. In daily work, follow the **minimum necessary** habit: share only what authorized teammates need, keep conversations private, and lock your screen when stepping away. Pair that with clear workplace safety habits [cite:osha-safety] in interviews."
                .to_owned()
        } else if ["osha", "warehouse", "safety", "hazard", "trades"]
            .iter()
            .any(|k| lower.contains(k))
        {
            "**OSHA** workplace safety fundamentals emphasize checklists, proper protective gear, and speaking up immediately whenever a shortcut looks unsafe [cite:osha-safety]. Pairing safety awareness with a clear STAR example [cite:star-method] stands out in operations interviews."
                .to_owned()
        } else if ["gpu", "cuda", "warp", "shared memory", "coalesc"]
            .iter()
            .any(|k| lower.contains(k))
        {
            "GPUs execute thousands of lightweight threads in parallel, so memory bandwidth is usually the first bottleneck [cite:cuda-memory]. Tiling reused data into fast on-chip shared memory and keeping warp reads coalesced often beats raw arithmetic tweaks."
                .to_owned()
        } else if ["rust", "ownership", "borrow", "concurrency", "send", "sync"]
            .iter()
            .any(|k| lower.contains(k))
        {
            "Rust eliminates use-after-free bugs at compile time via **ownership and borrowing** [cite:rust-ownership] and prevents cross-thread data races through `Send` and `Sync` [cite:rust-concurrency]."
                .to_owned()
        } else if ["salary", "wage", "pay", "compensation"]
            .iter()
            .any(|k| lower.contains(k))
        {
            "Before naming a pay range, look up real local hourly and annual percentiles in the Bureau of Labor Statistics wage tables [cite:bls-wage] and career profiles [cite:bls-ooh] so your range is backed by public data."
                .to_owned()
        } else {
            "Here is a clear plain-English starting point: break the role's daily duties into transferable skills [cite:onet-skills], check realistic training and pay data in the BLS Occupational Outlook Handbook [cite:bls-ooh], and prepare 2–3 short STAR stories showing how you solve everyday problems reliably [cite:star-method]."
                .to_owned()
        }
    };

    let citations_used = extract_citation_keys(&reply);
    let citations = store.list_prep_citations(None).unwrap_or_default();
    let mode = if demo_mode {
        "demo_tool_harness"
    } else {
        "local_tool_harness"
    };

    JsonEndpointResult::ok(json!({
        "mode": mode,
        "reply": reply,
        "tool_calls": tool_calls,
        "ui_actions": ui_actions,
        "citations_used": citations_used,
        "citations_by_key": citations_map(&citations),
        "created_module": created_module
    }))
}
