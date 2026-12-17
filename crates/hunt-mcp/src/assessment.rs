#![forbid(unsafe_code)]

//! Work Style Assessment practice tools. Scoring, auditing and coaching are delegated to
//! `hunt_domain::assessment`; persistence to `hunt_store::WorkStyleStore`. Sessions stay in the
//! private local database and are never exported.

use hunt_domain::assessment::{
    generate_session, item_feedback, ChoiceStrength, Corpus, ForcedChoiceItem, ItemId,
    ItemResponse, ResponseSet, RolePreset, SessionId, SessionMode, SessionPreset, WorkTrait,
};
use hunt_store::{default_work_style_seed, WorkStyleSession, WorkStyleStore};
use serde_json::{json, Value};

use crate::{McpToolSpec, ToolCapability};

pub(crate) const START: &str = "assessment_start_session";
pub(crate) const SUBMIT: &str = "assessment_submit_response";
pub(crate) const REPORT: &str = "assessment_get_report";
pub(crate) const HISTORY: &str = "assessment_list_history";

const PRESETS: [&str; 4] = [
    "quick_drill",
    "full_simulation",
    "weak_trait_focus",
    "tricky_pairs_only",
];

fn enum_schema(values: Vec<&'static str>) -> Value {
    json!({ "type": "string", "enum": values })
}

fn roles() -> Value {
    enum_schema(RolePreset::ALL.iter().map(|r| r.as_str()).collect())
}

fn spec(
    name: &'static str,
    description: &'static str,
    required: &[&str],
    properties: Value,
) -> McpToolSpec {
    McpToolSpec {
        name,
        description,
        capability: ToolCapability::LocalPracticeSession,
        requires_human_approval: false,
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": required,
            "properties": properties
        }),
    }
}

pub(crate) fn specs() -> [McpToolSpec; 4] {
    let session_id = json!({ "type": "string", "pattern": "^[A-Za-z0-9_-]+$", "minLength": 1 });
    [
        spec(
            START,
            "Start a local Work Style Assessment practice session (original forced-choice items, not official Amazon content). Returns the session id and the planned items; exam_simulation hides trait and polarity hints.",
            &["preset"],
            json!({
                "preset": enum_schema(PRESETS.to_vec()),
                "mode": enum_schema(vec!["exam_simulation", "training"]),
                "role": roles(),
                "seed": { "type": "integer", "minimum": 0 },
                "focus_traits": {
                    "type": "array",
                    "uniqueItems": true,
                    "items": enum_schema(WorkTrait::ALL.iter().map(|t| t.as_str()).collect())
                }
            }),
        ),
        spec(
            SUBMIT,
            "Record or replace the answer to one planned item. Training sessions return per-answer coaching; the session completes and snapshots scores when every item is answered or when complete=true.",
            &["session_id", "item_id", "choice"],
            json!({
                "session_id": session_id,
                "item_id": { "type": "string", "pattern": "^[A-Za-z0-9_-]+$", "minLength": 1 },
                "choice": enum_schema(ChoiceStrength::ALL.iter().map(|c| c.as_str()).collect()),
                "complete": { "type": "boolean", "default": false }
            }),
        ),
        spec(
            REPORT,
            "Rebuild the scored report for a session: trait and Leadership Principle scores, consistency and transitivity audit with item citations, role fit and coaching.",
            &["session_id"],
            json!({ "session_id": session_id, "role": roles() }),
        ),
        spec(
            HISTORY,
            "List recent practice sessions with progress, consistency, role fit and per-trait score snapshots.",
            &[],
            json!({ "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 20 } }),
        ),
    ]
}

/// What a candidate sees for one item. Exam mode shows only the two statements.
fn present(item: &ForcedChoiceItem, position: usize, mode: SessionMode) -> Value {
    let mut out = json!({
        "position": position + 1,
        "item_id": item.id(),
        "left": item.left().text,
        "right": item.right().text,
    });
    if mode == SessionMode::Training {
        out["pair_kind"] = json!(item.pair_kind());
        out["left_trait"] = json!(item.left().trait_id);
        out["left_polarity"] = json!(item.left().polarity);
        out["right_trait"] = json!(item.right().trait_id);
        out["right_polarity"] = json!(item.right().polarity);
    }
    out
}

fn progress(session: &WorkStyleSession) -> Result<Value, String> {
    let corpus = Corpus::builtin();
    let next = session
        .next_item()
        .map(|id| {
            let pos = session
                .plan
                .item_ids
                .iter()
                .position(|i| i == id)
                .unwrap_or(0);
            corpus
                .get(id)
                .map(|item| present(item, pos, session.plan.mode))
        })
        .transpose()
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "session_id": session.id,
        "status": session.status,
        "mode": session.plan.mode,
        "answered": session.responses.len(),
        "total": session.total_items(),
        "next_item": next,
    }))
}

fn str_arg<'a>(args: &'a Value, field: &str) -> Option<&'a str> {
    args.get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

fn required<'a>(args: &'a Value, field: &str) -> Result<&'a str, String> {
    str_arg(args, field).ok_or_else(|| format!("missing required string field '{field}'"))
}

fn parse_role(args: &Value) -> Result<Option<RolePreset>, String> {
    str_arg(args, "role")
        .map(RolePreset::parse)
        .transpose()
        .map_err(|e| e.to_string())
}

pub(crate) fn start<S: WorkStyleStore>(store: &mut S, args: &Value) -> Result<Value, String> {
    let mode = str_arg(args, "mode")
        .map_or(Ok(SessionMode::ExamSimulation), SessionMode::parse)
        .map_err(|e| e.to_string())?;
    let role = parse_role(args)?.unwrap_or(RolePreset::AmazonSde);
    let focus = args
        .get("focus_traits")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|v| {
                    v.as_str()
                        .ok_or_else(|| "focus_traits entries must be strings".to_owned())
                        .and_then(|s| WorkTrait::parse(s).map_err(|e| e.to_string()))
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()?
        .unwrap_or_default();
    let prior = store
        .latest_work_style_trait_scores()
        .map_err(|e| e.to_string())?;
    let preset = SessionPreset::parse(required(args, "preset")?, &focus, prior.as_deref())
        .map_err(|e| e.to_string())?;
    let seed = match args.get("seed") {
        None | Some(Value::Null) => default_work_style_seed(),
        Some(v) => v
            .as_u64()
            .ok_or_else(|| "seed must be a non-negative integer".to_owned())?,
    };
    let plan =
        generate_session(Corpus::builtin(), preset, mode, seed).map_err(|e| e.to_string())?;
    let session = store
        .create_work_style_session(&plan, role)
        .map_err(|e| e.to_string())?;
    let corpus = Corpus::builtin();
    let items = session
        .plan
        .item_ids
        .iter()
        .enumerate()
        .map(|(i, id)| corpus.get(id).map(|item| present(item, i, mode)))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let mut out = progress(&session)?;
    out["preset"] = json!(session.plan.preset);
    out["role"] = json!(session.role);
    out["seed"] = json!(session.plan.seed);
    out["items"] = Value::Array(items);
    Ok(out)
}

pub(crate) fn submit<S: WorkStyleStore>(store: &mut S, args: &Value) -> Result<Value, String> {
    let id = SessionId::parse(required(args, "session_id")?).map_err(|e| e.to_string())?;
    let item_id = ItemId::parse(required(args, "item_id")?).map_err(|e| e.to_string())?;
    let choice = ChoiceStrength::parse(required(args, "choice")?).map_err(|e| e.to_string())?;
    let session = store
        .record_work_style_response(
            &id,
            ItemResponse {
                item_id: item_id.clone(),
                choice,
            },
        )
        .map_err(|e| e.to_string())?;

    let feedback = if session.plan.mode == SessionMode::Training {
        let set =
            ResponseSet::new(Corpus::builtin(), &session.responses).map_err(|e| e.to_string())?;
        set.position(&item_id)
            .and_then(|pos| item_feedback(&set, pos))
    } else {
        None
    };

    let force = args
        .get("complete")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (session, report) = if force || session.next_item().is_none() {
        let (done, report) = store
            .complete_work_style_session(&id)
            .map_err(|e| e.to_string())?;
        (done, Some(report))
    } else {
        (session, None)
    };
    let mut out = progress(&session)?;
    out["feedback"] = json!(feedback);
    out["report"] = json!(report);
    Ok(out)
}

pub(crate) fn report<S: WorkStyleStore>(store: &S, args: &Value) -> Result<Value, String> {
    let id = SessionId::parse(required(args, "session_id")?).map_err(|e| e.to_string())?;
    let report = store
        .work_style_report(&id, parse_role(args)?)
        .map_err(|e| e.to_string())?;
    Ok(json!({ "session_id": id, "report": report }))
}

pub(crate) fn history<S: WorkStyleStore>(store: &S, args: &Value) -> Result<Value, String> {
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(20, |n| usize::try_from(n.clamp(1, 200)).unwrap_or(200));
    let sessions = store
        .list_work_style_sessions(limit)
        .map_err(|e| e.to_string())?;
    Ok(json!({ "count": sessions.len(), "sessions": sessions }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hunt_store::SqliteStore;

    fn store() -> SqliteStore {
        SqliteStore::open_in_memory().expect("store")
    }

    #[test]
    fn schemas_are_closed_objects_with_domain_enums() {
        for spec in specs() {
            assert_eq!(spec.capability, ToolCapability::LocalPracticeSession);
            assert!(!spec.requires_human_approval);
            assert_eq!(spec.input_schema["type"], "object");
            assert_eq!(spec.input_schema["additionalProperties"], false);
            assert!(spec
                .name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c == '_'));
        }
        let [start_spec, submit_spec, ..] = specs();
        assert_eq!(
            start_spec.input_schema["properties"]["focus_traits"]["items"]["enum"]
                .as_array()
                .expect("enum")
                .len(),
            WorkTrait::ALL.len()
        );
        assert_eq!(
            submit_spec.input_schema["properties"]["choice"]["enum"],
            json!([
                "most_like_left",
                "more_like_left",
                "more_like_right",
                "most_like_right"
            ])
        );
    }

    #[test]
    fn exam_session_hides_hints_then_completes_with_report() {
        let mut s = store();
        let started = start(
            &mut s,
            &json!({ "preset": "quick_drill", "mode": "exam_simulation", "seed": 11 }),
        )
        .expect("start");
        let items = started["items"].as_array().expect("items");
        assert_eq!(items.len(), SessionPreset::QUICK_DRILL_ITEMS);
        assert!(items[0].get("left_trait").is_none());
        assert!(items[0].get("pair_kind").is_none());
        let sid = started["session_id"].as_str().expect("sid").to_owned();

        let ids: Vec<String> = items
            .iter()
            .map(|i| i["item_id"].as_str().expect("id").to_owned())
            .collect();
        let mut last = Value::Null;
        for (n, item_id) in ids.iter().enumerate() {
            last = submit(
                &mut s,
                &json!({ "session_id": sid, "item_id": item_id, "choice": ChoiceStrength::ALL[n % 4].as_str() }),
            )
            .expect("submit");
            assert!(
                last["feedback"].is_null(),
                "exam mode gives no per-answer hints"
            );
        }
        assert_eq!(last["status"], "completed");
        assert!(last["next_item"].is_null());
        assert_eq!(last["report"]["answered"], SessionPreset::QUICK_DRILL_ITEMS);

        let rep = report(&s, &json!({ "session_id": sid, "role": "tech_lead" })).expect("report");
        assert_eq!(rep["report"]["role_fit"]["role"], "tech_lead");

        let hist = history(&s, &json!({})).expect("history");
        assert_eq!(hist["count"], 1);
        assert_eq!(hist["sessions"][0]["status"], "completed");
    }

    #[test]
    fn training_session_returns_feedback_and_weak_focus_uses_history() {
        let mut s = store();
        let started = start(
            &mut s,
            &json!({ "preset": "tricky_pairs_only", "mode": "training", "seed": 5, "role": "senior_systems_engineer" }),
        )
        .expect("start");
        let first = &started["items"][0];
        assert!(first.get("left_trait").is_some());
        let sid = started["session_id"].as_str().expect("sid").to_owned();
        let res = submit(
            &mut s,
            &json!({ "session_id": sid, "item_id": first["item_id"], "choice": "more_like_right", "complete": true }),
        )
        .expect("submit");
        assert_eq!(res["feedback"]["choice"], "more_like_right");
        assert!(res["feedback"]["strength_note"].as_str().is_some());
        assert_eq!(res["status"], "completed");

        // Weak-trait focus without explicit traits derives them from the completed session.
        let weak =
            start(&mut s, &json!({ "preset": "weak_trait_focus", "seed": 1 })).expect("weak");
        assert_eq!(weak["preset"]["preset"], "weak_trait_focus");
        assert!(!weak["preset"]["traits"]
            .as_array()
            .expect("traits")
            .is_empty());
    }

    #[test]
    fn invalid_arguments_fail_with_actionable_errors() {
        let mut s = store();
        let err = start(&mut s, &json!({ "preset": "weak_trait_focus" })).expect_err("no history");
        assert!(err.contains("focus"), "{err}");
        let err = start(&mut s, &json!({ "preset": "speedrun" })).expect_err("bad preset");
        assert!(err.contains("speedrun"), "{err}");
        let err = submit(
            &mut s,
            &json!({ "session_id": "wsa-none", "item_id": "x", "choice": "most_like_left" }),
        )
        .expect_err("missing session");
        assert!(err.contains("not found"), "{err}");
        let err = submit(
            &mut s,
            &json!({ "session_id": "wsa-none", "item_id": "x", "choice": "maybe" }),
        )
        .expect_err("bad choice");
        assert!(err.contains("maybe"), "{err}");
    }
}
