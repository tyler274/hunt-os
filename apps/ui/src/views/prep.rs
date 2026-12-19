//! **Interview Prep**: cited study modules, the glossary, and opportunity packs.
//!
//! Modules, citations, packs, and the opportunity selector load through the
//! existing prep and ledger routes. Generating a study guide or a prep pack
//! waits for the host reply; a missing citation is labeled as missing rather
//! than invented. A static snapshot or a missing host shows the exported
//! starter catalog read-only and disables generation, authoring, and quiz
//! progress. Quiz answers stay behind an explicit reveal and are never
//! written into a public snapshot.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use hunt_api::routes::{
    CreatePrepModule, GeneratePrepPack, ListApplications, ListPrepCitations, ListPrepModules,
    ListPrepPacks, RecordPrepProgress,
};
use hunt_api::{HuntApiError, HuntClient, TransportKind};
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;
use wasm_bindgen::JsCast;

use crate::browser::loopback_client;
use crate::prep::{
    decode_citations_payload, decode_generated_pack, decode_module_reply, decode_prep_packs,
    decode_prep_studio, filter_citations, filter_modules, format_prep_pack_markdown, http_url,
    merge_pack_opportunities, missing_citation_label, opportunities_from_ledger, opportunity_label,
    parse_cited_markdown, prep_pack_filename, source_citation_label, starter_studio, CitedBlock,
    CitedToken, NewPrepStudyModule, PrepCitation, PrepDifficulty, PrepFilter, PrepOpportunityItem,
    PrepPackEntry, PrepQuizQuestion, PrepStudioLoad, PrepStudioSummary, PrepStudyModule, PrepTrack,
    HOST_MISSING_NOTE, PACK_SNAPSHOT_NOTE, STUDIO_SNAPSHOT_NOTE,
};

/// Seconds between catalog polls while Interview Prep is visible.
pub const POLL_SECS: u64 = 30;

const EMPTY_MODULES: &str =
    "No study guides match this track filter yet — click \"+ New Study Guide\" or ask Career Guide to build one.";
const EMPTY_READER: &str =
    "Select a study guide to read plain-English notes and interactive self-check quizzes.";
const EMPTY_PACKS_LIVE: &str =
    "No interview prep packs generated yet. Select an opportunity above and click Generate Fact-Checked Prep Pack.";
const EMPTY_PACKS_STATIC: &str =
    "Interview prep packs stay on the local host. Launch hunt serve or hunt demo to generate or download them.";
const EMPTY_GLOSSARY: &str = "No verified citations match that filter.";
const CREATE_NEEDS_FIELDS: &str = "Please enter both a study guide title and lesson notes.";
const GENERATE_NEEDS_OPP: &str = "Select an opportunity before generating a prep pack.";
const READ_ONLY_WRITE: &str =
    "This dashboard is read-only. Launch hunt serve or hunt demo locally to save or generate.";

struct PrepLoad {
    studio: PrepStudioLoad,
    packs: Vec<PrepPackEntry>,
    opportunities: Vec<PrepOpportunityItem>,
    read_only: bool,
    host_missing: bool,
}

#[derive(Clone, Copy, Default)]
struct QuizReveal {
    hint: bool,
    answer: bool,
}

fn missing_host(error: &HuntApiError) -> bool {
    matches!(
        error,
        HuntApiError::ReadOnlySnapshot { .. }
            | HuntApiError::Transport(_)
            | HuntApiError::Http {
                status: 0 | 404 | 405 | 502 | 503,
                ..
            }
    )
}

fn decode_error(what: &'static str, message: String) -> HuntApiError {
    HuntApiError::Decode { what, message }
}

fn static_load(host_missing: bool) -> PrepLoad {
    PrepLoad {
        studio: starter_studio(),
        packs: Vec::new(),
        opportunities: Vec::new(),
        read_only: true,
        host_missing,
    }
}

async fn load_prep() -> Result<PrepLoad, HuntApiError> {
    let client = loopback_client();
    if client.transport() == TransportKind::StaticSnapshot {
        let opportunities = match client.call(&ListApplications).await {
            Ok(file) => opportunities_from_ledger(&file.applications),
            Err(_) => Vec::new(),
        };
        let mut load = static_load(false);
        load.opportunities = opportunities;
        return Ok(load);
    }

    let studio_value = match client.call(&ListPrepModules { track: None }).await {
        Ok(value) => value,
        Err(HuntApiError::ReadOnlySnapshot { .. }) => return Ok(static_load(false)),
        Err(error) if missing_host(&error) => return Ok(static_load(true)),
        Err(error) => return Err(error),
    };
    let mut studio = decode_prep_studio(&studio_value)
        .map_err(|message| decode_error("list_prep_modules", message))?;

    if let Ok(citations_value) = client.call(&ListPrepCitations { q: None }).await {
        if let Ok(citations) = decode_citations_payload(&citations_value) {
            studio.citations = citations;
            studio.citations_by_key = studio
                .citations
                .iter()
                .map(|citation| (citation.cite_key.clone(), citation.clone()))
                .collect();
            studio.summary.total_citations =
                u32::try_from(studio.citations.len()).unwrap_or(u32::MAX);
        }
    }

    let packs = match client.call(&ListPrepPacks).await {
        Ok(value) => {
            decode_prep_packs(&value).map_err(|message| decode_error("list_prep_packs", message))?
        }
        Err(error) if missing_host(&error) => Vec::new(),
        Err(error) => return Err(error),
    };

    let ledger_rows = match client.call(&ListApplications).await {
        Ok(file) => file.applications,
        Err(error) if missing_host(&error) => Vec::new(),
        Err(error) => return Err(error),
    };
    let opportunities = merge_pack_opportunities(opportunities_from_ledger(&ledger_rows), &packs);

    Ok(PrepLoad {
        studio,
        packs,
        opportunities,
        read_only: false,
        host_missing: false,
    })
}

fn download(filename: &str, mime: &str, contents: &str) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    let Ok(anchor) = document.create_element("a") else {
        return;
    };
    let href = format!(
        "data:{mime};charset=utf-8,{}",
        js_sys::encode_uri_component(contents)
    );
    let _ = anchor.set_attribute("href", &href);
    let _ = anchor.set_attribute("download", filename);
    let _ = anchor.set_attribute("class", "hidden");
    if let Some(body) = document.body() {
        let _ = body.append_child(&anchor);
    }
    if let Some(element) = anchor.dyn_ref::<web_sys::HtmlElement>() {
        element.click();
    }
    anchor.remove();
}

fn quiz_key(module_id: &str, question_id: &str) -> String {
    format!("{module_id}:{question_id}")
}

fn mastery_label(summary: PrepStudioSummary) -> String {
    format!(
        "{}% Mastery ({}/{} guides)",
        summary.average_mastery_pct, summary.completed_modules, summary.total_modules
    )
}

fn first_visible_id(modules: &[PrepStudyModule], filter: PrepFilter) -> Option<String> {
    filter_modules(modules, filter)
        .into_iter()
        .next()
        .map(|module| module.id)
}

fn selected_module(
    modules: &[PrepStudyModule],
    filter: PrepFilter,
    selected_id: Option<&str>,
) -> Option<PrepStudyModule> {
    let visible = filter_modules(modules, filter);
    selected_id
        .and_then(|id| visible.iter().find(|module| module.id == id).cloned())
        .or_else(|| visible.into_iter().next())
}

fn active_pack<'a>(
    packs: &'a [PrepPackEntry],
    selected_id: Option<&str>,
) -> Option<&'a PrepPackEntry> {
    selected_id
        .and_then(|id| packs.iter().find(|pack| pack.opportunity_id == id))
        .or_else(|| packs.first())
}

fn replace_module(modules: &mut [PrepStudyModule], next: PrepStudyModule) {
    if let Some(slot) = modules.iter_mut().find(|module| module.id == next.id) {
        *slot = next;
    }
}

#[component]
pub fn PrepView(#[prop(into)] active: Signal<bool>) -> impl IntoView {
    let modules = RwSignal::new(Vec::<PrepStudyModule>::new());
    let citations = RwSignal::new(Vec::<PrepCitation>::new());
    let citations_by_key = RwSignal::new(BTreeMap::<String, PrepCitation>::new());
    let summary = RwSignal::new(PrepStudioSummary::default());
    let packs = RwSignal::new(Vec::<PrepPackEntry>::new());
    let opportunities = RwSignal::new(Vec::<PrepOpportunityItem>::new());
    let loaded = RwSignal::new(false);
    let read_only = RwSignal::new(false);
    let host_missing = RwSignal::new(false);
    let load_error = RwSignal::new(None::<String>);
    let feedback = RwSignal::new(None::<(String, bool)>);
    let tick = RwSignal::new(0_u64);
    let in_flight = StoredValue::new(false);

    let filter = RwSignal::new(PrepFilter::All);
    let selected_id = RwSignal::new(None::<String>);
    let glossary_open = RwSignal::new(false);
    let glossary_query = RwSignal::new(String::new());
    let creating = RwSignal::new(false);
    let create_draft = RwSignal::new(NewPrepStudyModule {
        title: String::new(),
        track: PrepTrack::GeneralCareer,
        difficulty: PrepDifficulty::Beginner,
        plain_english_summary: String::new(),
        body_markdown: String::new(),
        quiz: Vec::new(),
    });
    let create_question = RwSignal::new(String::new());
    let create_hint = RwSignal::new(String::new());
    let create_answer = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let inspected = RwSignal::new(None::<PrepCitation>);
    let quiz_reveal = RwSignal::new(BTreeMap::<String, QuizReveal>::new());
    let selected_opp = RwSignal::new(String::new());

    let apply_load = Callback::new(move |next: PrepLoad| {
        let keep = selected_id.get_untracked();
        let keep_opp = selected_opp.get_untracked();
        modules.set(next.studio.modules);
        citations.set(next.studio.citations);
        citations_by_key.set(next.studio.citations_by_key);
        summary.set(next.studio.summary);
        packs.set(next.packs);
        opportunities.set(next.opportunities);
        read_only.set(next.read_only);
        host_missing.set(next.host_missing);
        loaded.set(true);
        load_error.set(None);
        let visible = filter_modules(&modules.get_untracked(), filter.get_untracked());
        let next_id = keep
            .filter(|id| visible.iter().any(|module| module.id == *id))
            .or_else(|| visible.first().map(|module| module.id.clone()));
        selected_id.set(next_id);
        let opps = opportunities.get_untracked();
        if keep_opp.is_empty() || !opps.iter().any(|item| item.id == keep_opp) {
            selected_opp.set(opps.first().map(|item| item.id.clone()).unwrap_or_default());
        }
        if next.read_only {
            creating.set(false);
        }
    });

    Effect::new(move |_| {
        tick.track();
        if !active.get() || in_flight.get_value() {
            return;
        }
        in_flight.set_value(true);
        spawn_local(async move {
            let result = load_prep().await;
            in_flight.set_value(false);
            match result {
                Ok(next) => apply_load.run(next),
                Err(HuntApiError::ReadOnlySnapshot { .. }) => apply_load.run(static_load(false)),
                Err(error) if missing_host(&error) => apply_load.run(static_load(true)),
                Err(error) => load_error.set(Some(error.to_string())),
            }
        });
    });

    match set_interval_with_handle(
        move || {
            if active.get_untracked() {
                tick.update(|n| *n = n.wrapping_add(1));
            }
        },
        Duration::from_secs(POLL_SECS),
    ) {
        Ok(handle) => on_cleanup(move || handle.clear()),
        Err(_) => load_error.set(Some(
            "Live refresh is unavailable; reload the page to update.".to_owned(),
        )),
    }

    let select_module = Callback::new(move |id: String| {
        selected_id.set(Some(id));
        inspected.set(None);
    });

    let save_guide = Callback::new(move |event: SubmitEvent| {
        event.prevent_default();
        if busy.get_untracked() || read_only.get_untracked() {
            feedback.set(Some((READ_ONLY_WRITE.to_owned(), true)));
            return;
        }
        let mut draft = create_draft.get_untracked();
        draft.title = draft.title.trim().to_owned();
        draft.body_markdown = draft.body_markdown.trim().to_owned();
        draft.plain_english_summary = draft.plain_english_summary.trim().to_owned();
        if draft.title.is_empty() || draft.body_markdown.is_empty() {
            feedback.set(Some((CREATE_NEEDS_FIELDS.to_owned(), true)));
            return;
        }
        let question = create_question.get_untracked().trim().to_owned();
        let answer = create_answer.get_untracked().trim().to_owned();
        draft.quiz = if !question.is_empty() && !answer.is_empty() {
            vec![PrepQuizQuestion {
                id: "q-1".to_owned(),
                question,
                hint: create_hint.get_untracked().trim().to_owned(),
                answer,
                citation_keys: Vec::new(),
            }]
        } else {
            Vec::new()
        };
        busy.set(true);
        feedback.set(None);
        spawn_local(async move {
            match loopback_client()
                .call(&CreatePrepModule(draft.to_json()))
                .await
            {
                Ok(value) => match decode_module_reply(&value) {
                    Ok((module, next_summary)) => {
                        let title = module.title.clone();
                        let id = module.id.clone();
                        modules.update(|rows| {
                            if let Some(slot) = rows.iter_mut().find(|row| row.id == id) {
                                *slot = module.clone();
                            } else {
                                rows.insert(0, module);
                            }
                        });
                        if let Some(next) = next_summary {
                            summary.set(next);
                        }
                        filter.set(PrepFilter::All);
                        selected_id.set(Some(id));
                        creating.set(false);
                        create_draft.set(NewPrepStudyModule {
                            title: String::new(),
                            track: PrepTrack::GeneralCareer,
                            difficulty: PrepDifficulty::Beginner,
                            plain_english_summary: String::new(),
                            body_markdown: String::new(),
                            quiz: Vec::new(),
                        });
                        create_question.set(String::new());
                        create_hint.set(String::new());
                        create_answer.set(String::new());
                        feedback.set(Some((
                            format!("Saved custom study guide \"{title}\" to local SQLite."),
                            false,
                        )));
                        tick.update(|n| *n = n.wrapping_add(1));
                    }
                    Err(message) => feedback.set(Some((message, true))),
                },
                Err(error) if missing_host(&error) => {
                    read_only.set(true);
                    feedback.set(Some((READ_ONLY_WRITE.to_owned(), true)));
                }
                Err(error) => feedback.set(Some((error.to_string(), true))),
            }
            busy.set(false);
        });
    });

    let record_progress = Callback::new(
        move |(module_id, question_id, understood): (String, String, bool)| {
            if busy.get_untracked() || read_only.get_untracked() {
                feedback.set(Some((READ_ONLY_WRITE.to_owned(), true)));
                return;
            }
            busy.set(true);
            spawn_local(async move {
                match loopback_client()
                    .call(&RecordPrepProgress {
                        id: module_id.clone(),
                        body: json!({ "question_id": question_id, "understood": understood }),
                    })
                    .await
                {
                    Ok(value) => match decode_module_reply(&value) {
                        Ok((module, next_summary)) => {
                            modules.update(|rows| replace_module(rows, module));
                            if let Some(next) = next_summary {
                                summary.set(next);
                            }
                        }
                        Err(message) => feedback.set(Some((message, true))),
                    },
                    Err(error) if missing_host(&error) => {
                        read_only.set(true);
                        feedback.set(Some((READ_ONLY_WRITE.to_owned(), true)));
                    }
                    Err(error) => {
                        feedback.set(Some((
                            format!("Could not save quiz progress: {error}"),
                            true,
                        )));
                    }
                }
                busy.set(false);
            });
        },
    );

    let generate_pack = Callback::new(move |()| {
        if busy.get_untracked() || read_only.get_untracked() {
            feedback.set(Some((PACK_SNAPSHOT_NOTE.to_owned(), true)));
            return;
        }
        let opportunity_id = selected_opp.get_untracked();
        if opportunity_id.trim().is_empty() {
            feedback.set(Some((GENERATE_NEEDS_OPP.to_owned(), true)));
            return;
        }
        busy.set(true);
        feedback.set(None);
        spawn_local(async move {
            match loopback_client()
                .call(&GeneratePrepPack(
                    json!({ "opportunity_id": opportunity_id }),
                ))
                .await
            {
                Ok(value) => match decode_generated_pack(&value) {
                    Ok(entry) => {
                        let company = if entry.company.is_empty() {
                            entry.opportunity_id.clone()
                        } else {
                            entry.company.clone()
                        };
                        let role = entry.role.clone();
                        let resume = entry.resume.clone();
                        let id = entry.opportunity_id.clone();
                        packs.update(|rows| {
                            rows.retain(|row| row.opportunity_id != id);
                            rows.insert(0, entry);
                        });
                        selected_opp.set(id);
                        let mut message = format!("Generated fact-checked prep pack for {company}");
                        if !role.is_empty() {
                            message.push_str(" — ");
                            message.push_str(&role);
                        }
                        if !resume.is_empty() {
                            message.push_str(" (bound to ");
                            message.push_str(&resume);
                            message.push(')');
                        }
                        message.push('.');
                        feedback.set(Some((message, false)));
                    }
                    Err(message) => feedback.set(Some((message, true))),
                },
                Err(error) if missing_host(&error) => {
                    read_only.set(true);
                    feedback.set(Some((PACK_SNAPSHOT_NOTE.to_owned(), true)));
                }
                Err(error) => {
                    feedback.set(Some((
                        format!("Prep pack generation failed: {error}"),
                        true,
                    )));
                }
            }
            busy.set(false);
        });
    });

    let export_selected = Callback::new(move |()| {
        let pack_rows = packs.get_untracked();
        let selected = selected_opp.get_untracked();
        let Some(entry) = active_pack(&pack_rows, Some(selected.as_str())) else {
            return;
        };
        download(
            &prep_pack_filename(entry),
            "text/markdown",
            &format_prep_pack_markdown(entry),
        );
    });

    view! {
        <div class="contracts-stack" data-testid="prep-view">
            <div class="card prep-studio-card">
                <div class="card-head">
                    <div>
                        <h2>"Interactive Interview Prep Studio"</h2>
                        <p class="card-desc">
                            "Plain-English study guides, verified citation sources, and interactive self-check quiz cards for non-STEM and technical roles alike"
                        </p>
                    </div>
                    <div class="inline-actions">
                        <span class="pill pill-vault-unlocked tabular">
                            {move || mastery_label(summary.get())}
                        </span>
                        <button
                            class="btn btn-sm"
                            type="button"
                            aria-expanded=move || glossary_open.get().to_string()
                            aria-controls="prep-glossary-panel"
                            on:click=move |_| glossary_open.update(|open| *open = !*open)
                        >
                            "Citation Glossary"
                        </button>
                        <Show when=move || !read_only.get()>
                            <button
                                class="btn btn-primary btn-sm"
                                type="button"
                                on:click=move |_| creating.update(|open| *open = !*open)
                            >
                                "+ New Study Guide"
                            </button>
                        </Show>
                    </div>
                </div>

                <div
                    class="prep-mastery-track"
                    role="progressbar"
                    aria-label="Overall interview prep mastery"
                    aria-valuemin="0"
                    aria-valuemax="100"
                    aria-valuenow=move || summary.get().average_mastery_pct.to_string()
                >
                    <svg class="wsa-progress-svg prep-mastery-svg" viewBox="0 0 100 8" preserveAspectRatio="none" aria-hidden="true">
                        <rect
                            class="prep-mastery-fill"
                            x="0"
                            y="0"
                            height="8"
                            width=move || format!("{}%", summary.get().average_mastery_pct.min(100))
                            rx="4"
                        />
                    </svg>
                </div>

                <Show when=move || read_only.get()>
                    <div class="readonly-note" role="note">
                        {move || {
                            if host_missing.get() {
                                HOST_MISSING_NOTE
                            } else {
                                STUDIO_SNAPSHOT_NOTE
                            }
                        }}
                    </div>
                </Show>

                <div class="status-pills" role="tablist" aria-label="Filter study guides by track">
                    {PrepFilter::ALL
                        .into_iter()
                        .map(|chip| {
                            view! {
                                <button
                                    class="status-pill"
                                    class:is-active=move || filter.get() == chip
                                    type="button"
                                    role="tab"
                                    aria-selected=move || (filter.get() == chip).to_string()
                                    on:click=move |_| {
                                        filter.set(chip);
                                        inspected.set(None);
                                        let next = first_visible_id(&modules.get_untracked(), chip);
                                        selected_id.set(next);
                                    }
                                >
                                    {chip.label()}
                                </button>
                            }
                        })
                        .collect_view()}
                </div>

                <Show when=move || load_error.get().is_some()>
                    <div class="banner" role="alert">
                        {move || {
                            format!(
                                "Could not load interview prep: {}.",
                                load_error.get().unwrap_or_default()
                            )
                        }}
                    </div>
                </Show>

                <Show when=move || feedback.get().is_some()>
                    <div
                        class="vault-feedback"
                        class:is-error=move || feedback.get().is_some_and(|(_, error)| error)
                        role=move || {
                            if feedback.get().is_some_and(|(_, error)| error) {
                                "alert"
                            } else {
                                "status"
                            }
                        }
                    >
                        {move || feedback.get().map(|(message, _)| message).unwrap_or_default()}
                    </div>
                </Show>

                <Show when=move || creating.get() && !read_only.get()>
                    <section class="answers-create-form" aria-label="Create custom study guide">
                        <div class="app-editor-head">
                            <h3>"Create Custom Cited Study Guide"</h3>
                            <span class="safety-pill-amber">
                                "Zero-PII Enforced · Supports inline [cite:star-method] tokens"
                            </span>
                        </div>
                        <form class="draft-form" novalidate on:submit=move |event| save_guide.run(event)>
                            <div class="deadlines-form-grid">
                                <div class="discover-field">
                                    <label class="field-label" for="prep-new-title">"Study Guide Title"</label>
                                    <input
                                        id="prep-new-title"
                                        class="search-input discover-input"
                                        type="text"
                                        placeholder="e.g., Clinic Front Desk Coordinator Guide"
                                        autocomplete="off"
                                        prop:value=move || create_draft.get().title
                                        on:input=move |event| {
                                            create_draft.update(|draft| {
                                                draft.title = event_target_value(&event);
                                            });
                                        }
                                    />
                                </div>
                                <div class="discover-field">
                                    <label class="field-label" for="prep-new-track">"Career Track"</label>
                                    <select
                                        id="prep-new-track"
                                        class="discover-select"
                                        aria-label="Study guide track"
                                        on:change=move |event| {
                                            if let Some(track) = PrepTrack::parse(&event_target_value(&event)) {
                                                create_draft.update(|draft| draft.track = track);
                                            }
                                        }
                                    >
                                        {PrepTrack::ALL
                                            .into_iter()
                                            .map(|track| {
                                                view! { <option value=track.as_str()>{track.label()}</option> }
                                            })
                                            .collect_view()}
                                    </select>
                                </div>
                                <div class="discover-field">
                                    <label class="field-label" for="prep-new-difficulty">"Level"</label>
                                    <select
                                        id="prep-new-difficulty"
                                        class="discover-select"
                                        aria-label="Study guide difficulty"
                                        on:change=move |event| {
                                            if let Some(difficulty) =
                                                PrepDifficulty::parse(&event_target_value(&event))
                                            {
                                                create_draft.update(|draft| draft.difficulty = difficulty);
                                            }
                                        }
                                    >
                                        {PrepDifficulty::ALL
                                            .into_iter()
                                            .map(|level| {
                                                view! { <option value=level.as_str()>{level.label()}</option> }
                                            })
                                            .collect_view()}
                                    </select>
                                </div>
                            </div>
                            <div class="discover-field">
                                <label class="field-label" for="prep-new-summary">"Plain-English Summary"</label>
                                <input
                                    id="prep-new-summary"
                                    class="search-input discover-input"
                                    type="text"
                                    placeholder="Short friendly summary of what this guide teaches…"
                                    autocomplete="off"
                                    prop:value=move || create_draft.get().plain_english_summary
                                    on:input=move |event| {
                                        create_draft.update(|draft| {
                                            draft.plain_english_summary = event_target_value(&event);
                                        });
                                    }
                                />
                            </div>
                            <div class="discover-field">
                                <label class="field-label" for="prep-new-body">
                                    "Lesson Notes (use [cite:ats-keywords], [cite:star-method], [cite:hhs-hipaa], etc.)"
                                </label>
                                <textarea
                                    id="prep-new-body"
                                    class="draft-textarea"
                                    rows="4"
                                    placeholder="Write clear bullet points with inline [cite:star-method] tokens…"
                                    prop:value=move || create_draft.get().body_markdown
                                    on:input=move |event| {
                                        create_draft.update(|draft| {
                                            draft.body_markdown = event_target_value(&event);
                                        });
                                    }
                                ></textarea>
                            </div>
                            <div class="deadlines-form-grid">
                                <div class="discover-field">
                                    <label class="field-label" for="prep-new-question">"Optional Practice Question"</label>
                                    <input
                                        id="prep-new-question"
                                        class="search-input discover-input"
                                        type="text"
                                        placeholder="Self-check question…"
                                        autocomplete="off"
                                        prop:value=move || create_question.get()
                                        on:input=move |event| create_question.set(event_target_value(&event))
                                    />
                                </div>
                                <div class="discover-field">
                                    <label class="field-label" for="prep-new-hint">"Hint"</label>
                                    <input
                                        id="prep-new-hint"
                                        class="search-input discover-input"
                                        type="text"
                                        placeholder="Gentle hint…"
                                        autocomplete="off"
                                        prop:value=move || create_hint.get()
                                        on:input=move |event| create_hint.set(event_target_value(&event))
                                    />
                                </div>
                                <div class="discover-field">
                                    <label class="field-label" for="prep-new-answer">"Cited Model Answer"</label>
                                    <input
                                        id="prep-new-answer"
                                        class="search-input discover-input"
                                        type="text"
                                        placeholder="Clear answer with [cite:star-method]…"
                                        autocomplete="off"
                                        prop:value=move || create_answer.get()
                                        on:input=move |event| create_answer.set(event_target_value(&event))
                                    />
                                </div>
                            </div>
                            <div class="draft-actions">
                                <span class="card-desc">
                                    "Saved locally in SeaORM SQLite. Click any [cite:...] pill to inspect verified sources."
                                </span>
                                <div class="inline-actions">
                                    <button
                                        class="btn btn-sm"
                                        type="button"
                                        on:click=move |_| creating.set(false)
                                    >
                                        "Cancel"
                                    </button>
                                    <button class="btn btn-primary btn-sm" type="submit" disabled=move || busy.get()>
                                        {move || if busy.get() { "Saving…" } else { "Save Study Guide" }}
                                    </button>
                                </div>
                            </div>
                        </form>
                    </section>
                </Show>

                <Show when=move || glossary_open.get()>
                    <section
                        id="prep-glossary-panel"
                        class="prep-glossary-panel"
                        aria-label="Verified educational citation glossary"
                    >
                        <div class="app-editor-head">
                            <h3>"Verified Educational Citations Glossary"</h3>
                            <input
                                id="prep-glossary-search"
                                class="search-input prep-glossary-search"
                                type="search"
                                placeholder="Search citations (ATS, STAR, HIPAA, OSHA, BLS, Rust, CUDA)…"
                                autocomplete="off"
                                spellcheck="false"
                                prop:value=move || glossary_query.get()
                                on:input=move |event| glossary_query.set(event_target_value(&event))
                            />
                        </div>
                        <div class="prep-glossary-grid">
                            {move || {
                                let rows = filter_citations(&citations.get(), &glossary_query.get());
                                if rows.is_empty() {
                                    view! { <div class="vault-item">{EMPTY_GLOSSARY}</div> }.into_any()
                                } else {
                                    rows.into_iter()
                                        .map(|citation| view! { <GlossaryCard citation=citation/> })
                                        .collect_view()
                                        .into_any()
                                }
                            }}
                        </div>
                    </section>
                </Show>

                <div class="prep-studio-workspace">
                    <div class="prep-studio-list" role="listbox" aria-label="Interactive study modules">
                        {move || {
                            if !loaded.get() {
                                return view! { <div class="vault-item">"Loading study guides…"</div> }.into_any();
                            }
                            let visible = filter_modules(&modules.get(), filter.get());
                            if visible.is_empty() {
                                let note = if read_only.get() {
                                    STUDIO_SNAPSHOT_NOTE
                                } else {
                                    EMPTY_MODULES
                                };
                                return view! { <div class="vault-item">{note}</div> }.into_any();
                            }
                            visible
                                .into_iter()
                                .map(|module| {
                                    let id = module.id.clone();
                                    let selected = selected_id.get().as_deref() == Some(module.id.as_str());
                                    let mastered = module.mastery_pct >= 100;
                                    let source = source_citation_label(
                                        &module,
                                        &citations_by_key.get(),
                                    );
                                    view! {
                                        <button
                                            class="prep-mod-btn"
                                            class:is-active=selected
                                            type="button"
                                            role="option"
                                            aria-selected=selected.to_string()
                                            on:click={
                                                let id = id.clone();
                                                move |_| select_module.run(id.clone())
                                            }
                                        >
                                            <div class="prep-mod-title">{module.title.clone()}</div>
                                            <div class="role-meta">
                                                <span class="chip">{module.track.label()}</span>
                                                <span class="chip">{module.difficulty.label()}</span>
                                                {source.map(|label| {
                                                    view! { <span class="chip">{label}</span> }
                                                })}
                                                <span
                                                    class="pill tabular"
                                                    class:pill-vault-unlocked=mastered
                                                >
                                                    {format!("{}%", module.mastery_pct)}
                                                </span>
                                            </div>
                                        </button>
                                    }
                                })
                                .collect_view()
                                .into_any()
                        }}
                    </div>
                    <article class="prep-studio-reader" aria-live="polite">
                        {move || {
                            match selected_module(
                                &modules.get(),
                                filter.get(),
                                selected_id.get().as_deref(),
                            ) {
                                Some(module) => view! {
                                    <ModuleReader
                                        module=module
                                        citations=citations_by_key.get()
                                        inspected=inspected
                                        quiz_reveal=quiz_reveal
                                        read_only=read_only.get()
                                        busy=busy.get()
                                        record_progress=record_progress
                                    />
                                }
                                .into_any(),
                                None => view! { <div class="vault-item">{EMPTY_READER}</div> }.into_any(),
                            }
                        }}
                    </article>
                </div>
            </div>

            <div class="card">
                <div class="card-head">
                    <div>
                        <h2>"Opportunity Prep Packs"</h2>
                        <p class="card-desc">
                            "Exact submitted resume artifacts, JD requirements, and talking points for interviewing opportunities"
                        </p>
                    </div>
                    <span class="pill tabular" class:hidden=move || packs.get().is_empty()>
                        {move || packs.get().len().to_string()}
                    </span>
                </div>

                <div class="prep-generator-bar">
                    <div class="prep-select-wrap">
                        <label class="field-label" for="prep-opportunity-select">"Target Opportunity"</label>
                        <select
                            id="prep-opportunity-select"
                            class="discover-select prep-select"
                            aria-label="Select opportunity for prep pack"
                            prop:value=move || selected_opp.get()
                            on:change=move |event| selected_opp.set(event_target_value(&event))
                        >
                            {move || {
                                let rows = opportunities.get();
                                if rows.is_empty() {
                                    view! { <option value="">"No opportunities loaded yet"</option> }.into_any()
                                } else {
                                    rows.into_iter()
                                        .map(|item| {
                                            let label = opportunity_label(&item);
                                            view! { <option value=item.id>{label}</option> }
                                        })
                                        .collect_view()
                                        .into_any()
                                }
                            }}
                        </select>
                    </div>
                    <div class="prep-btn-group">
                        <button
                            class="btn btn-primary"
                            type="button"
                            disabled=move || {
                                read_only.get() || busy.get() || selected_opp.get().is_empty()
                            }
                            on:click=move |_| generate_pack.run(())
                        >
                            {move || if busy.get() { "Generating…" } else { "Generate Fact-Checked Prep Pack" }}
                        </button>
                        <button
                            class="btn"
                            type="button"
                            disabled=move || {
                                active_pack(&packs.get(), Some(selected_opp.get().as_str())).is_none()
                            }
                            on:click=move |_| export_selected.run(())
                        >
                            "Download Markdown (.md)"
                        </button>
                    </div>
                </div>

                <Show when=move || read_only.get()>
                    <div class="readonly-note" role="note">{PACK_SNAPSHOT_NOTE}</div>
                </Show>

                <div class="stack-list">
                    {move || {
                        let rows = packs.get();
                        if rows.is_empty() {
                            let note = if read_only.get() {
                                EMPTY_PACKS_STATIC
                            } else {
                                EMPTY_PACKS_LIVE
                            };
                            return view! { <div class="vault-item">{note}</div> }.into_any();
                        }
                        rows.into_iter()
                            .map(|entry| view! { <PackCard entry=entry/> })
                            .collect_view()
                            .into_any()
                    }}
                </div>
            </div>
        </div>
    }
}

#[component]
fn GlossaryCard(citation: PrepCitation) -> impl IntoView {
    let href = http_url(&citation.url).map(ToOwned::to_owned);
    view! {
        <article class="prep-glossary-card">
            <div class="role-meta">
                <span class="chip">{format!("[cite:{}]", citation.cite_key)}</span>
                <span class="chip">
                    {if citation.topic_tag.is_empty() {
                        "reference".to_owned()
                    } else {
                        citation.topic_tag.clone()
                    }}
                </span>
            </div>
            <strong>{citation.title.clone()}</strong>
            <div class="cite-popover-org">{citation.source_org.clone()}</div>
            <div>{citation.plain_english_note.clone()}</div>
            {(!citation.key_takeaway.is_empty()).then(|| {
                view! { <div class="cite-popover-takeaway">{citation.key_takeaway.clone()}</div> }
            })}
            {href.map(|url| {
                view! {
                    <a class="link-a" href=url target="_blank" rel="noopener noreferrer">
                        "Open verified source ↗"
                    </a>
                }
            })}
        </article>
    }
}

#[component]
fn ModuleReader(
    module: PrepStudyModule,
    citations: BTreeMap<String, PrepCitation>,
    inspected: RwSignal<Option<PrepCitation>>,
    quiz_reveal: RwSignal<BTreeMap<String, QuizReveal>>,
    read_only: bool,
    busy: bool,
    record_progress: Callback<(String, String, bool)>,
) -> impl IntoView {
    let completed: BTreeSet<String> = module.completed_questions.iter().cloned().collect();
    let blocks = parse_cited_markdown(&module.body_markdown, &citations);
    let quiz_count = module.quiz.len();
    let mastered = completed.len();
    let source = source_citation_label(&module, &citations);
    view! {
        <div class="app-editor-head">
            <div>
                <h3>{module.title.clone()}</h3>
                <p class="card-desc">{module.plain_english_summary.clone()}</p>
            </div>
            <div class="inline-actions">
                <span class="chip">{module.track.label()}</span>
                {source.map(|label| view! { <span class="chip">{label}</span> })}
                <span class="pill pill-vault-unlocked tabular">
                    {format!("{}% Mastery", module.mastery_pct)}
                </span>
            </div>
        </div>
        <div class="prep-reader-body">
            {blocks
                .into_iter()
                .map(|block| view! { <CitedBlockView block=block inspected=inspected/> })
                .collect_view()}
        </div>
        <Show when=move || inspected.get().is_some()>
            {move || {
                inspected.get().map(|citation| {
                    view! { <CitationInspector citation=citation inspected=inspected/> }
                })
            }}
        </Show>
        <div class="app-editor-head">
            <h3>{format!("Interactive Self-Check Quiz ({mastered}/{quiz_count} mastered)")}</h3>
            <span class="card-desc">"Click superscript pills like [1] for verified citations"</span>
        </div>
        <div class="prep-quiz-list">
            {module
                .quiz
                .iter()
                .enumerate()
                .map(|(index, question)| {
                    view! {
                        <QuizCard
                            module_id=module.id.clone()
                            index=index
                            question=question.clone()
                            citations=citations.clone()
                            understood=completed.contains(&question.id)
                            inspected=inspected
                            quiz_reveal=quiz_reveal
                            read_only=read_only
                            busy=busy
                            record_progress=record_progress
                        />
                    }
                })
                .collect_view()}
        </div>
    }
}

#[component]
fn CitedBlockView(block: CitedBlock, inspected: RwSignal<Option<PrepCitation>>) -> impl IntoView {
    match block {
        CitedBlock::Paragraph(tokens) => view! {
            <p>
                {tokens
                    .into_iter()
                    .map(|token| view! { <CitedTokenView token=token inspected=inspected/> })
                    .collect_view()}
            </p>
        }
        .into_any(),
        CitedBlock::ListItem(tokens) => view! {
            <ul>
                <li>
                    {tokens
                        .into_iter()
                        .map(|token| view! { <CitedTokenView token=token inspected=inspected/> })
                        .collect_view()}
                </li>
            </ul>
        }
        .into_any(),
    }
}

#[component]
fn CitedTokenView(token: CitedToken, inspected: RwSignal<Option<PrepCitation>>) -> impl IntoView {
    match token {
        CitedToken::Text(text) => view! { <span>{text}</span> }.into_any(),
        CitedToken::Strong(text) => view! { <strong>{text}</strong> }.into_any(),
        CitedToken::Emphasis(text) => view! { <em>{text}</em> }.into_any(),
        CitedToken::Code(text) => view! { <code>{text}</code> }.into_any(),
        CitedToken::CitationPill {
            number, citation, ..
        } => {
            let citation_for_click = (*citation).clone();
            view! {
                <button
                    class="cite-pill"
                    type="button"
                    aria-expanded=move || {
                        inspected
                            .get()
                            .as_ref()
                            .is_some_and(|open| open.cite_key == citation.cite_key)
                            .to_string()
                    }
                    on:click=move |_| {
                        inspected.update(|open| {
                            if open.as_ref().is_some_and(|current| {
                                current.cite_key == citation_for_click.cite_key
                            }) {
                                *open = None;
                            } else {
                                *open = Some(citation_for_click.clone());
                            }
                        });
                    }
                >
                    {format!("[{number}]")}
                </button>
            }
            .into_any()
        }
        CitedToken::MissingCitation(key) => view! {
            <span class="cite-pill cite-pill-missing">{missing_citation_label(&key)}</span>
        }
        .into_any(),
    }
}

#[component]
fn CitationInspector(
    citation: PrepCitation,
    inspected: RwSignal<Option<PrepCitation>>,
) -> impl IntoView {
    let href = http_url(&citation.url).map(ToOwned::to_owned);
    view! {
        <aside class="cite-popover prep-cite-inspector" role="dialog" aria-label="Verified educational citation">
            <div class="cite-popover-head">
                <div>
                    <strong>{citation.title.clone()}</strong>
                    <div class="cite-popover-org">{citation.source_org.clone()}</div>
                </div>
                <button class="btn btn-sm btn-ghost" type="button" on:click=move |_| inspected.set(None)>
                    "Close"
                </button>
            </div>
            <div>{citation.plain_english_note.clone()}</div>
            {(!citation.key_takeaway.is_empty()).then(|| {
                view! { <div class="cite-popover-takeaway">{citation.key_takeaway.clone()}</div> }
            })}
            {href.map(|url| {
                view! {
                    <a class="link-a" href=url target="_blank" rel="noopener noreferrer">
                        "Open verified source ↗"
                    </a>
                }
            })}
        </aside>
    }
}

#[component]
fn QuizCard(
    module_id: String,
    index: usize,
    question: PrepQuizQuestion,
    citations: BTreeMap<String, PrepCitation>,
    understood: bool,
    inspected: RwSignal<Option<PrepCitation>>,
    quiz_reveal: RwSignal<BTreeMap<String, QuizReveal>>,
    read_only: bool,
    busy: bool,
    record_progress: Callback<(String, String, bool)>,
) -> impl IntoView {
    let key = quiz_key(&module_id, &question.id);
    let hint_key = key.clone();
    let answer_key = key.clone();
    let reveal_hint_key = key.clone();
    let reveal_answer_key = key.clone();
    let has_hint = !question.hint.is_empty();
    let answer_blocks = parse_cited_markdown(&question.answer, &citations);
    view! {
        <section class="prep-quiz-card" class:is-understood=understood>
            <div class="prep-quiz-q">{format!("{}. {}", index + 1, question.question)}</div>
            <div class="inline-actions">
                {has_hint.then(|| {
                    let hint_key = hint_key.clone();
                    view! {
                        <button
                            class="btn btn-sm btn-ghost"
                            type="button"
                            on:click=move |_| {
                                quiz_reveal.update(|map| {
                                    let entry = map.entry(hint_key.clone()).or_default();
                                    entry.hint = !entry.hint;
                                });
                            }
                        >
                            {move || {
                                if quiz_reveal
                                    .get()
                                    .get(&reveal_hint_key)
                                    .is_some_and(|state| state.hint)
                                {
                                    "Hide Hint"
                                } else {
                                    "Reveal Hint"
                                }
                            }}
                        </button>
                    }
                })}
                <button
                    class="btn btn-sm"
                    type="button"
                    on:click=move |_| {
                        quiz_reveal.update(|map| {
                            let entry = map.entry(answer_key.clone()).or_default();
                            entry.answer = !entry.answer;
                        });
                    }
                >
                    {move || {
                        if quiz_reveal
                            .get()
                            .get(&reveal_answer_key)
                            .is_some_and(|state| state.answer)
                        {
                            "Hide Answer"
                        } else {
                            "Reveal Cited Answer"
                        }
                    }}
                </button>
                <button
                    class="btn btn-sm"
                    class:btn-primary=understood
                    type="button"
                    disabled=read_only || busy
                    on:click={
                        let module_id = module_id.clone();
                        let question_id = question.id.clone();
                        move |_| {
                            record_progress.run((module_id.clone(), question_id.clone(), !understood));
                        }
                    }
                >
                    {if understood { "Understood ✓" } else { "I understand this" }}
                </button>
            </div>
            <Show when=move || {
                quiz_reveal
                    .get()
                    .get(&key)
                    .is_some_and(|state| state.hint)
                    && has_hint
            }>
                <div class="prep-quiz-box is-hint">
                    <strong>"Hint: "</strong>
                    {question.hint.clone()}
                </div>
            </Show>
            <Show when=move || {
                quiz_reveal
                    .get()
                    .get(&quiz_key(&module_id, &question.id))
                    .is_some_and(|state| state.answer)
            }>
                <div class="prep-quiz-box">
                    {answer_blocks
                        .clone()
                        .into_iter()
                        .map(|block| view! { <CitedBlockView block=block inspected=inspected/> })
                        .collect_view()}
                </div>
            </Show>
        </section>
    }
}

#[component]
fn PackCard(entry: PrepPackEntry) -> impl IntoView {
    let markdown = format_prep_pack_markdown(&entry);
    let filename = prep_pack_filename(&entry);
    let title = if entry.company.is_empty() {
        entry.opportunity_id.clone()
    } else if entry.role.is_empty() {
        entry.company.clone()
    } else {
        format!("{} — {}", entry.company, entry.role)
    };
    view! {
        <article class="vault-item">
            <div class="app-editor-head">
                <div>
                    <strong>{title}</strong>
                    {(!entry.resume.is_empty()).then(|| {
                        view! { <div class="card-desc">{format!("Bound to {}", entry.resume)}</div> }
                    })}
                </div>
                <button
                    class="btn btn-sm"
                    type="button"
                    on:click={
                        let markdown = markdown.clone();
                        let filename = filename.clone();
                        move |_| download(&filename, "text/markdown", &markdown)
                    }
                >
                    "Download Markdown (.md)"
                </button>
            </div>
            {(!entry.jd_summary.is_empty()).then(|| view! { <p>{entry.jd_summary.clone()}</p> })}
            {(!entry.company_brief.is_empty()).then(|| view! { <p>{entry.company_brief.clone()}</p> })}
            {(!entry.prep_topics.is_empty()).then(|| {
                view! {
                    <ul>
                        {entry
                            .prep_topics
                            .iter()
                            .cloned()
                            .map(|topic| view! { <li>{topic}</li> })
                            .collect_view()}
                    </ul>
                }
            })}
            {(!markdown.trim().is_empty()).then(|| {
                view! { <pre class="prep-markdown">{markdown.clone()}</pre> }
            })}
        </article>
    }
}
