#![forbid(unsafe_code)]

//! `hunt serve` endpoints for Work Style Assessment practice history. The dashboard runs the
//! session and scoring in WASM, then saves finished sessions here. Sessions stay in the private
//! local database and never enter the public export.

use std::path::Path;

use hunt_domain::assessment::{
    generate_session, Corpus, ItemResponse, RolePreset, SessionId, SessionPlan,
};
use hunt_store::{SqliteStore, StoreError, WorkStyleStore};
use serde_json::{json, Value};

use crate::prep_guide::JsonEndpointResult;

const DEFAULT_HISTORY_LIMIT: usize = 20;
const MAX_HISTORY_LIMIT: usize = 200;

#[derive(Debug)]
struct SaveSessionRequest {
    plan: SessionPlan,
    role: RolePreset,
    responses: Vec<ItemResponse>,
}

impl SaveSessionRequest {
    fn parse(body: &[u8]) -> Result<Self, String> {
        let value: Value = serde_json::from_slice(body).map_err(|err| err.to_string())?;
        let Value::Object(mut map) = value else {
            return Err("body must be a JSON object".to_owned());
        };
        let mut take = |key: &str| {
            map.remove(key)
                .ok_or_else(|| format!("missing field '{key}'"))
        };
        let plan = serde_json::from_value(take("plan")?).map_err(|err| format!("plan: {err}"))?;
        let role = serde_json::from_value(take("role")?).map_err(|err| format!("role: {err}"))?;
        let responses = serde_json::from_value(take("responses")?)
            .map_err(|err| format!("responses: {err}"))?;
        if let Some(extra) = map.keys().next() {
            return Err(format!("unknown field '{extra}'"));
        }
        Ok(Self {
            plan,
            role,
            responses,
        })
    }
}

fn store_error(err: &StoreError) -> JsonEndpointResult {
    match err {
        StoreError::WorkStyleSessionNotFound(_) => {
            JsonEndpointResult::error(404, "Not Found", err.to_string())
        }
        StoreError::InvalidWorkStyleSession(_) | StoreError::Assessment(_) => {
            JsonEndpointResult::error(400, "Bad Request", err.to_string())
        }
        _ => JsonEndpointResult::error(500, "Internal Server Error", err.to_string()),
    }
}

fn open(db_path: &Path) -> Result<SqliteStore, JsonEndpointResult> {
    SqliteStore::open(db_path)
        .map_err(|err| JsonEndpointResult::error(500, "Internal Server Error", err.to_string()))
}

/// `GET /api/work-style/sessions?limit=N`: recent sessions plus the latest trait scores, which
/// the dashboard uses to seed weak-trait focus.
pub(crate) fn handle_list(db_path: &Path, limit: Option<&str>) -> JsonEndpointResult {
    let limit = match limit.map(str::trim).filter(|s| !s.is_empty()) {
        None => DEFAULT_HISTORY_LIMIT,
        Some(raw) => match raw.parse::<usize>() {
            Ok(n) if (1..=MAX_HISTORY_LIMIT).contains(&n) => n,
            _ => {
                return JsonEndpointResult::error(
                    400,
                    "Bad Request",
                    format!("limit must be an integer in 1..={MAX_HISTORY_LIMIT}; got '{raw}'"),
                )
            }
        },
    };
    let store = match open(db_path) {
        Ok(s) => s,
        Err(res) => return res,
    };
    let sessions = match store.list_work_style_sessions(limit) {
        Ok(s) => s,
        Err(err) => return store_error(&err),
    };
    let latest = match store.latest_work_style_trait_scores() {
        Ok(s) => s,
        Err(err) => return store_error(&err),
    };
    JsonEndpointResult::ok(json!({
        "count": sessions.len(),
        "sessions": sessions,
        "latest_trait_scores": latest,
    }))
}

/// `POST /api/work-style/sessions`: saves a finished session. The plan must be exactly what
/// the domain generator produces for its preset, mode and seed, so a client cannot store an
/// arbitrary item list.
pub(crate) fn handle_save(db_path: &Path, body: &[u8]) -> JsonEndpointResult {
    let req: SaveSessionRequest = match SaveSessionRequest::parse(body) {
        Ok(r) => r,
        Err(err) => {
            return JsonEndpointResult::error(
                400,
                "Bad Request",
                format!("invalid work style session body: {err}"),
            )
        }
    };
    let regenerated = match generate_session(
        Corpus::builtin(),
        req.plan.preset.clone(),
        req.plan.mode,
        req.plan.seed,
    ) {
        Ok(p) => p,
        Err(err) => return JsonEndpointResult::error(400, "Bad Request", err.to_string()),
    };
    if regenerated != req.plan {
        return JsonEndpointResult::error(
            400,
            "Bad Request",
            "plan does not match the session generated for its preset, mode and seed",
        );
    }
    if req.responses.is_empty() {
        return JsonEndpointResult::error(400, "Bad Request", "responses must not be empty");
    }
    let mut store = match open(db_path) {
        Ok(s) => s,
        Err(res) => return res,
    };
    let result = (|| {
        let session = store.create_work_style_session(&req.plan, req.role)?;
        for response in req.responses {
            store.record_work_style_response(&session.id, response)?;
        }
        store.complete_work_style_session(&session.id)
    })();
    match result {
        Ok((session, report)) => JsonEndpointResult::created(json!({
            "session": session,
            "report": report,
        })),
        Err(err) => store_error(&err),
    }
}

/// `GET /api/work-style/sessions/{id}/report?role=R`: rebuilds a stored session's report.
pub(crate) fn handle_report(db_path: &Path, id: &str, role: Option<&str>) -> JsonEndpointResult {
    let id = match SessionId::parse(id) {
        Ok(id) => id,
        Err(err) => return JsonEndpointResult::error(400, "Bad Request", err.to_string()),
    };
    let role = match role.map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(raw) => match RolePreset::parse(raw) {
            Ok(r) => Some(r),
            Err(err) => return JsonEndpointResult::error(400, "Bad Request", err.to_string()),
        },
    };
    let store = match open(db_path) {
        Ok(s) => s,
        Err(res) => return res,
    };
    let session = match store.get_work_style_session(&id) {
        Ok(s) => s,
        Err(err) => return store_error(&err),
    };
    match store.work_style_report(&id, role) {
        Ok(report) => JsonEndpointResult::ok(json!({ "session": session, "report": report })),
        Err(err) => store_error(&err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hunt_domain::assessment::{ChoiceStrength, SessionMode, SessionPreset};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_db(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        std::env::temp_dir().join(format!(
            "hunt-work-style-{tag}-{}-{nanos}.db",
            std::process::id()
        ))
    }

    fn body(plan: &SessionPlan, n: usize) -> Vec<u8> {
        let responses: Vec<Value> = plan
            .item_ids
            .iter()
            .take(n)
            .enumerate()
            .map(|(i, id)| json!({ "item_id": id, "choice": ChoiceStrength::ALL[i % 4] }))
            .collect();
        json!({ "plan": plan, "role": "amazon_sde", "responses": responses })
            .to_string()
            .into_bytes()
    }

    #[test]
    fn save_list_and_report_round_trip() {
        let db = temp_db("roundtrip");
        let plan = generate_session(
            Corpus::builtin(),
            SessionPreset::QuickDrill,
            SessionMode::ExamSimulation,
            21,
        )
        .expect("plan");

        let saved = handle_save(&db, &body(&plan, plan.item_ids.len()));
        assert_eq!(saved.status, 201, "{}", saved.body);
        assert_eq!(saved.body["session"]["status"], "completed");
        let id = saved.body["session"]["id"].as_str().expect("id").to_owned();

        let list = handle_list(&db, None);
        assert_eq!(list.status, 200);
        assert_eq!(list.body["count"], 1);
        assert_eq!(
            list.body["latest_trait_scores"]
                .as_array()
                .expect("scores")
                .len(),
            10
        );

        let rep = handle_report(&db, &id, Some("tech_lead"));
        assert_eq!(rep.status, 200, "{}", rep.body);
        assert_eq!(rep.body["report"]["role_fit"]["role"], "tech_lead");
        assert_eq!(rep.body["report"]["traits"], saved.body["report"]["traits"]);

        let _ = std::fs::remove_file(&db);
    }

    #[test]
    fn rejects_tampered_plans_bad_limits_and_unknown_sessions() {
        let db = temp_db("reject");
        let mut plan = generate_session(
            Corpus::builtin(),
            SessionPreset::QuickDrill,
            SessionMode::Training,
            4,
        )
        .expect("plan");
        plan.item_ids.reverse();
        let res = handle_save(&db, &body(&plan, 3));
        assert_eq!(res.status, 400);
        assert!(res.body["error"].as_str().expect("err").contains("plan"));

        let res = handle_save(&db, b"{\"plan\":1}");
        assert_eq!(res.status, 400);

        assert_eq!(handle_list(&db, Some("0")).status, 400);
        assert_eq!(handle_list(&db, Some("abc")).status, 400);
        assert_eq!(handle_report(&db, "wsa-missing", None).status, 404);
        assert_eq!(handle_report(&db, "bad id!", None).status, 400);
        let _ = std::fs::remove_file(&db);
    }
}
