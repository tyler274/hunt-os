#![forbid(unsafe_code)]

//! Work Style Assessment bindings. Session generation, per-answer coaching, scoring, auditing
//! and role fit all run in `hunt_domain::assessment`; these exports only translate JSON.

use hunt_domain::assessment::{
    build_report, generate_session, item_feedback, Corpus, ItemResponse, LeadershipPrinciple,
    PairKind, ResponseSet, RolePreset, SessionMode, SessionPreset, TraitScore, WorkTrait,
    LEADERSHIP_PRINCIPLES_URL, PROVENANCE_STATEMENT, THURSTONIAN_IRT_CITATION,
};
use serde_json::{json, Value};
use wasm_bindgen::prelude::*;

const PAIR_KINDS: [PairKind; 4] = [
    PairKind::PositiveVsNegative,
    PairKind::PositiveVsNeutral,
    PairKind::PositiveVsPositive,
    PairKind::NegativeVsNegative,
];

const PRESETS: [SessionPreset; 3] = [
    SessionPreset::QuickDrill,
    SessionPreset::FullSimulation,
    SessionPreset::TrickyPairsOnly,
];

/// Static reference data for the guide drawer, preset pickers and chart labels.
#[wasm_bindgen(js_name = wsaGuideJson)]
pub fn guide_json() -> Result<String, JsError> {
    let traits: Vec<Value> = WorkTrait::ALL
        .iter()
        .map(|t| {
            json!({
                "id": t,
                "label": t.label(),
                "description": t.description(),
                "coaching_anchor": t.coaching_anchor(),
                "principles": t.principles(),
            })
        })
        .collect();
    let principles: Vec<Value> = LeadershipPrinciple::ALL
        .iter()
        .map(|p| json!({ "id": p, "label": p.label(), "summary": p.summary() }))
        .collect();
    let pair_kinds: Vec<Value> = PAIR_KINDS
        .iter()
        .map(|k| json!({ "id": k, "label": k.label(), "explanation": k.explanation() }))
        .collect();
    let mut presets: Vec<Value> = PRESETS
        .iter()
        .map(|p| json!({ "id": p.name(), "label": p.label(), "items": p.item_count() }))
        .collect();
    presets.push(json!({
        "id": "weak_trait_focus",
        "label": "Weak-Trait Focus",
        "items": SessionPreset::WEAK_TRAIT_FOCUS_ITEMS,
    }));
    let roles: Vec<Value> = RolePreset::ALL
        .iter()
        .map(|r| {
            let targets: Vec<Value> = r
                .targets()
                .into_iter()
                .map(|(t, band)| json!({ "trait_id": t, "band": band }))
                .collect();
            json!({ "id": r, "label": r.label(), "targets": targets })
        })
        .collect();
    Ok(serde_json::to_string(&json!({
        "traits": traits,
        "principles": principles,
        "pair_kinds": pair_kinds,
        "presets": presets,
        "roles": roles,
        "corpus": Corpus::builtin().stats(),
        "provenance": {
            "statement": PROVENANCE_STATEMENT,
            "leadership_principles_url": LEADERSHIP_PRINCIPLES_URL,
            "methodology_citation": THURSTONIAN_IRT_CITATION,
        },
    }))?)
}

/// Generates a seeded session. `seed` is a decimal `u64` string so JS never rounds it.
/// `focus_json` is a JSON array of trait ids; `prior_scores_json` is a prior report's `traits`
/// array (or empty) used when weak-trait focus has no explicit traits.
#[wasm_bindgen(js_name = wsaStartSessionJson)]
pub fn start_session_json(
    preset: &str,
    mode: &str,
    seed: &str,
    focus_json: &str,
    prior_scores_json: &str,
) -> Result<String, JsError> {
    let seed: u64 = seed
        .trim()
        .parse()
        .map_err(|err| JsError::new(&format!("seed must be a non-negative integer: {err}")))?;
    let focus: Vec<WorkTrait> = parse_or_default(focus_json)?;
    let prior: Vec<TraitScore> = parse_or_default(prior_scores_json)?;
    let preset = SessionPreset::parse(
        preset,
        &focus,
        (!prior.is_empty()).then_some(prior.as_slice()),
    )?;
    let corpus = Corpus::builtin();
    let plan = generate_session(corpus, preset, SessionMode::parse(mode)?, seed)?;
    let items = plan
        .item_ids
        .iter()
        .map(|id| corpus.get(id))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(serde_json::to_string(&json!({
        "plan": plan,
        "seed": plan.seed.to_string(),
        "items": items,
    }))?)
}

/// Training-mode breakdown for the answer at zero-based `position` in `responses_json`.
#[wasm_bindgen(js_name = wsaFeedbackJson)]
pub fn feedback_json(responses_json: &str, position: usize) -> Result<String, JsError> {
    let responses: Vec<ItemResponse> = serde_json::from_str(responses_json)?;
    let set = ResponseSet::new(Corpus::builtin(), &responses)?;
    let feedback = item_feedback(&set, position)
        .ok_or_else(|| JsError::new(&format!("no answer at position {position}")))?;
    Ok(serde_json::to_string(&feedback)?)
}

/// Full end-of-session report: scores, LP clusters, consistency audit, role fit and debrief.
#[wasm_bindgen(js_name = wsaReportJson)]
pub fn report_json(responses_json: &str, role: &str) -> Result<String, JsError> {
    let responses: Vec<ItemResponse> = serde_json::from_str(responses_json)?;
    let set = ResponseSet::new(Corpus::builtin(), &responses)?;
    Ok(serde_json::to_string(&build_report(
        &set,
        RolePreset::parse(role)?,
    ))?)
}

fn parse_or_default<T: serde::de::DeserializeOwned + Default>(raw: &str) -> Result<T, JsError> {
    if raw.trim().is_empty() {
        Ok(T::default())
    } else {
        Ok(serde_json::from_str(raw)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_session_feedback_and_report_round_trip_through_json() {
        let guide: Value = serde_json::from_str(&guide_json().expect("guide")).expect("json");
        assert_eq!(guide["traits"].as_array().expect("traits").len(), 10);
        assert_eq!(guide["pair_kinds"].as_array().expect("kinds").len(), 4);
        assert_eq!(guide["roles"].as_array().expect("roles").len(), 3);

        let started: Value = serde_json::from_str(
            &start_session_json("quick_drill", "training", "18446744073709551615", "", "")
                .expect("start"),
        )
        .expect("json");
        assert_eq!(started["seed"], "18446744073709551615");
        let items = started["items"].as_array().expect("items");
        assert_eq!(items.len(), SessionPreset::QUICK_DRILL_ITEMS);

        const CHOICES: [&str; 4] = [
            "most_like_left",
            "more_like_left",
            "more_like_right",
            "most_like_right",
        ];
        let responses: Vec<Value> = items
            .iter()
            .enumerate()
            .map(|(i, it)| {
                json!({
                    "item_id": it["id"],
                    "choice": CHOICES[i % 4],
                })
            })
            .collect();
        let responses = Value::Array(responses).to_string();
        let fb: Value =
            serde_json::from_str(&feedback_json(&responses, 3).expect("feedback")).expect("json");
        assert_eq!(fb["position"], 4);
        let report: Value =
            serde_json::from_str(&report_json(&responses, "amazon_sde").expect("report"))
                .expect("json");
        assert_eq!(report["answered"], SessionPreset::QUICK_DRILL_ITEMS);

        // Weak-trait focus derives its traits from a prior report.
        let weak: Value = serde_json::from_str(
            &start_session_json(
                "weak_trait_focus",
                "exam_simulation",
                "3",
                "",
                &report["traits"].to_string(),
            )
            .expect("weak"),
        )
        .expect("json");
        assert_eq!(weak["plan"]["preset"]["preset"], "weak_trait_focus");
    }
}
