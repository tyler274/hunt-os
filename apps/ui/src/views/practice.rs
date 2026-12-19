//! **Practice Lab**: the local problem bank, filters, and host-scored attempts.
//!
//! Problems and attempt history load through the existing practice routes.
//! Running a solution posts the editor contents to the host runner and shows
//! only the report that host returns; this view never executes submitted code.
//! A static snapshot or a missing host keeps the bank read-only and refuses
//! new attempts. The screenshot solver is out of scope.

use std::collections::HashMap;
use std::time::Duration;

use hunt_api::routes::{
    CreatePracticeProblem, ListPracticeAttempts, ListPracticeProblems, RunPracticeSolution,
};
use hunt_api::{HuntApiError, HuntClient, TransportKind};
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::browser::loopback_client;
use crate::practice::{
    apply_scored_attempt, attempts_from_json, categories, create_payload,
    created_problem_from_json, filter_count, filtered_problems, format_timer, problems_from_json,
    progress_label, run_from_json, run_payload, CustomProblemDraft, PracticeAttempt,
    PracticeDifficulty, PracticeFilter, PracticeLanguage, PracticeProblem, PracticeRunReport,
    PracticeTestCase, PracticeWriteBlock, EMPTY_BANK_NOTE, SNAPSHOT_NOTE,
};

/// Seconds between bank polls while the Practice Lab is visible.
pub const POLL_SECS: u64 = 30;

fn missing_host(error: &HuntApiError) -> bool {
    matches!(
        error,
        HuntApiError::ReadOnlySnapshot { .. }
            | HuntApiError::Transport(_)
            | HuntApiError::Http { status: 0, .. }
    )
}

fn draft_key(problem_id: &str, language: PracticeLanguage) -> String {
    format!("{problem_id}:{}", language.as_str())
}

async fn load_problems() -> Result<Vec<PracticeProblem>, HuntApiError> {
    let client = loopback_client();
    // A published snapshot has no practice export. Refuse the call before it
    // can look like a live bank, and keep the tab read-only.
    if client.transport() == TransportKind::StaticSnapshot {
        return Err(HuntApiError::ReadOnlySnapshot {
            operation: "list_practice_problems",
        });
    }
    let value = client.call(&ListPracticeProblems).await?;
    problems_from_json(&value).map_err(|message| HuntApiError::Decode {
        what: "list_practice_problems",
        message,
    })
}

async fn load_attempts(id: String) -> Result<Vec<PracticeAttempt>, HuntApiError> {
    let value = loopback_client().call(&ListPracticeAttempts { id }).await?;
    attempts_from_json(&value).map_err(|message| HuntApiError::Decode {
        what: "list_practice_attempts",
        message,
    })
}

fn select_first_visible(
    problems: RwSignal<Vec<PracticeProblem>>,
    filter: RwSignal<PracticeFilter>,
    category: RwSignal<String>,
    selected_id: RwSignal<Option<String>>,
    select_problem: Callback<String>,
) {
    let bank = problems.get_untracked();
    let rows = filtered_problems(&bank, filter.get_untracked(), &category.get_untracked());
    if let Some(problem) = rows.first() {
        if selected_id.get_untracked().as_deref() != Some(problem.id.as_str()) {
            select_problem.run(problem.id.clone());
        }
    } else {
        selected_id.set(None);
    }
}

/// The Practice Lab tab. `active` is true while its panel is the selected one.
#[component]
pub fn PracticeView(#[prop(into)] active: Signal<bool>) -> impl IntoView {
    let problems = RwSignal::new(Vec::<PracticeProblem>::new());
    let read_only = RwSignal::new(false);
    let loaded = RwSignal::new(false);
    let load_error = RwSignal::new(None::<String>);
    let feedback = RwSignal::new(None::<(String, bool)>);
    let filter = RwSignal::new(PracticeFilter::All);
    let category = RwSignal::new(String::new());
    let selected_id = RwSignal::new(None::<String>);
    let language = RwSignal::new(PracticeLanguage::Python);
    let code = RwSignal::new(String::new());
    let notes = RwSignal::new(String::new());
    let drafts = RwSignal::new(HashMap::<String, String>::new());
    let dirty = RwSignal::new(HashMap::<String, bool>::new());
    let hints_open = RwSignal::new(false);
    let attempts = RwSignal::new(Vec::<PracticeAttempt>::new());
    let last_run = RwSignal::new(None::<PracticeRunReport>);
    let creating = RwSignal::new(false);
    let create_draft = RwSignal::new(CustomProblemDraft::default());
    let busy = RwSignal::new(false);
    let timer_seconds = RwSignal::new(0_u64);
    let timer_running = RwSignal::new(false);
    let tick = RwSignal::new(0_u64);
    let in_flight = StoredValue::new(false);

    let visible = Memo::new(move |_| {
        let bank = problems.get();
        filtered_problems(&bank, filter.get(), &category.get())
            .into_iter()
            .cloned()
            .collect::<Vec<_>>()
    });
    let category_options = Memo::new(move |_| categories(&problems.get()));
    let selected = Memo::new(move |_| {
        let id = selected_id.get()?;
        problems.get().into_iter().find(|problem| problem.id == id)
    });

    let remember_draft = Callback::new(move |()| {
        let Some(id) = selected_id.get_untracked() else {
            return;
        };
        let key = draft_key(&id, language.get_untracked());
        drafts.update(|map| {
            map.insert(key.clone(), code.get_untracked());
        });
        if dirty.get_untracked().get(&key).copied().unwrap_or(false) {
            return;
        }
        let starter = problems
            .get_untracked()
            .into_iter()
            .find(|problem| problem.id == id)
            .map(|problem| problem.starter_code(language.get_untracked()).to_owned())
            .unwrap_or_default();
        if code.get_untracked() != starter {
            dirty.update(|map| {
                map.insert(key, true);
            });
        }
    });

    let show_code_for = Callback::new(
        move |(problem, lang): (PracticeProblem, PracticeLanguage)| {
            let key = draft_key(&problem.id, lang);
            let next = if dirty.get_untracked().get(&key).copied().unwrap_or(false) {
                drafts
                    .get_untracked()
                    .get(&key)
                    .cloned()
                    .unwrap_or_default()
            } else {
                problem.starter_code(lang).to_owned()
            };
            code.set(next);
        },
    );

    let fetch_attempts = Callback::new(move |id: String| {
        if read_only.get_untracked() {
            attempts.set(Vec::new());
            return;
        }
        spawn_local(async move {
            match load_attempts(id.clone()).await {
                Ok(rows) => {
                    if selected_id.get_untracked().as_deref() == Some(id.as_str()) {
                        attempts.set(rows);
                    }
                }
                Err(error) if missing_host(&error) => attempts.set(Vec::new()),
                Err(error) => feedback.set(Some((error.to_string(), true))),
            }
        });
    });

    let select_problem = Callback::new(move |id: String| {
        remember_draft.run(());
        selected_id.set(Some(id.clone()));
        hints_open.set(false);
        last_run.set(None);
        if let Some(problem) = problems
            .get_untracked()
            .into_iter()
            .find(|problem| problem.id == id)
        {
            show_code_for.run((problem, language.get_untracked()));
        }
        fetch_attempts.run(id);
    });

    Effect::new(move |_| {
        tick.track();
        if !active.get() || in_flight.get_value() {
            return;
        }
        in_flight.set_value(true);
        spawn_local(async move {
            let result = load_problems().await;
            in_flight.set_value(false);
            match result {
                Ok(next) => {
                    let keep = selected_id.get_untracked();
                    problems.set(next);
                    read_only.set(false);
                    loaded.set(true);
                    load_error.set(None);
                    let bank = problems.get_untracked();
                    let rows =
                        filtered_problems(&bank, filter.get_untracked(), &category.get_untracked());
                    let next_id = keep
                        .filter(|id| rows.iter().any(|problem| problem.id == *id))
                        .or_else(|| rows.first().map(|problem| problem.id.clone()));
                    if let Some(id) = next_id {
                        if selected_id.get_untracked().as_deref() != Some(id.as_str()) {
                            select_problem.run(id);
                        } else if let Some(problem) = bank.iter().find(|problem| problem.id == id) {
                            // A poll must not wipe an in-progress draft.
                            if !dirty
                                .get_untracked()
                                .get(&draft_key(&id, language.get_untracked()))
                                .copied()
                                .unwrap_or(false)
                                && code.get_untracked().is_empty()
                            {
                                show_code_for.run((problem.clone(), language.get_untracked()));
                            }
                        }
                    } else {
                        selected_id.set(None);
                        attempts.set(Vec::new());
                    }
                }
                Err(HuntApiError::ReadOnlySnapshot { .. }) => {
                    problems.set(Vec::new());
                    read_only.set(true);
                    loaded.set(true);
                    load_error.set(None);
                    attempts.set(Vec::new());
                }
                Err(error) if missing_host(&error) => {
                    problems.set(Vec::new());
                    read_only.set(true);
                    loaded.set(true);
                    load_error.set(None);
                    attempts.set(Vec::new());
                }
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

    if let Ok(handle) = set_interval_with_handle(
        move || {
            if timer_running.get_untracked() {
                timer_seconds.update(|seconds| *seconds = seconds.saturating_add(1));
            }
        },
        Duration::from_secs(1),
    ) {
        on_cleanup(move || handle.clear());
    }

    let run_tests = Callback::new(move |()| {
        if busy.get_untracked() || read_only.get_untracked() {
            feedback.set(Some((
                PracticeWriteBlock::ReadOnly.message().to_owned(),
                true,
            )));
            return;
        }
        let Some(id) = selected_id.get_untracked() else {
            return;
        };
        let body = match run_payload(
            language.get_untracked(),
            &code.get_untracked(),
            &notes.get_untracked(),
        ) {
            Ok(body) => body,
            Err(block) => {
                feedback.set(Some((block.message().to_owned(), true)));
                return;
            }
        };
        remember_draft.run(());
        busy.set(true);
        feedback.set(None);
        spawn_local(async move {
            match loopback_client()
                .call(&RunPracticeSolution {
                    id: id.clone(),
                    body,
                })
                .await
            {
                Ok(value) => match run_from_json(&value) {
                    Ok(report) => {
                        problems.update(|bank| {
                            if let Some(problem) = bank.iter_mut().find(|problem| problem.id == id)
                            {
                                apply_scored_attempt(problem, &report);
                            }
                        });
                        last_run.set(Some(report));
                        feedback.set(Some(("Host recorded the attempt.".to_owned(), false)));
                        fetch_attempts.run(id);
                        tick.update(|n| *n = n.wrapping_add(1));
                    }
                    Err(message) => feedback.set(Some((message, true))),
                },
                Err(error) if missing_host(&error) => {
                    read_only.set(true);
                    feedback.set(Some((
                        PracticeWriteBlock::ReadOnly.message().to_owned(),
                        true,
                    )));
                }
                Err(error) => feedback.set(Some((error.to_string(), true))),
            }
            busy.set(false);
        });
    });

    let save_custom = Callback::new(move |event: SubmitEvent| {
        event.prevent_default();
        if busy.get_untracked() || read_only.get_untracked() {
            feedback.set(Some((
                PracticeWriteBlock::ReadOnly.message().to_owned(),
                true,
            )));
            return;
        }
        let body = match create_payload(&create_draft.get_untracked()) {
            Ok(body) => body,
            Err(block) => {
                feedback.set(Some((block.message().to_owned(), true)));
                return;
            }
        };
        busy.set(true);
        feedback.set(None);
        spawn_local(async move {
            match loopback_client().call(&CreatePracticeProblem(body)).await {
                Ok(value) => match created_problem_from_json(&value) {
                    Ok(problem) => {
                        let id = problem.id.clone();
                        creating.set(false);
                        create_draft.set(CustomProblemDraft::default());
                        filter.set(PracticeFilter::All);
                        feedback.set(Some(("Custom problem saved.".to_owned(), false)));
                        problems.update(|bank| bank.push(problem));
                        select_problem.run(id);
                        tick.update(|n| *n = n.wrapping_add(1));
                    }
                    Err(message) => feedback.set(Some((message, true))),
                },
                Err(error) if missing_host(&error) => {
                    read_only.set(true);
                    feedback.set(Some((
                        PracticeWriteBlock::ReadOnly.message().to_owned(),
                        true,
                    )));
                }
                Err(error) => feedback.set(Some((error.to_string(), true))),
            }
            busy.set(false);
        });
    });

    let reset_starter = Callback::new(move |()| {
        if let Some(problem) = selected.get_untracked() {
            let lang = language.get_untracked();
            let key = draft_key(&problem.id, lang);
            dirty.update(|map| {
                map.insert(key.clone(), false);
            });
            drafts.update(|map| {
                map.remove(&key);
            });
            code.set(problem.starter_code(lang).to_owned());
        }
    });

    let change_language = Callback::new(move |next: PracticeLanguage| {
        remember_draft.run(());
        language.set(next);
        if let Some(problem) = selected.get_untracked() {
            show_code_for.run((problem, next));
        }
    });

    view! {
        <div class="practice-card" data-testid="practice-view">
            <PracticeHeader
                problems=problems
                read_only=read_only
                busy=busy
                creating=creating
                timer_seconds=timer_seconds
                timer_running=timer_running
            />

            <Show when=move || read_only.get()>
                <div class="info-callout" role="note">
                    <div class="info-callout-title">"Offline Coding Practice Lab Requires Local Server"</div>
                    <p class="card-desc">{SNAPSHOT_NOTE}</p>
                </div>
            </Show>

            <Show when=move || load_error.get().is_some()>
                <div class="banner" role="alert">
                    {move || {
                        format!(
                            "Could not load the practice bank: {}.",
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

            <Show when=move || loaded.get() && !read_only.get()>
                <div class="practice-live-wrap">
                    <PracticeFilterPills
                        problems=problems
                        filter=filter
                        category=category
                        selected_id=selected_id
                        select_problem=select_problem
                    />
                    <CategorySelect
                        options=category_options
                        category=category
                        problems=problems
                        filter=filter
                        selected_id=selected_id
                        select_problem=select_problem
                    />
                    <Show when=move || creating.get()>
                        <CustomProblemDrawer
                            create_draft=create_draft
                            creating=creating
                            busy=busy
                            save_custom=save_custom
                        />
                    </Show>
                    <div class="practice-workspace">
                        <ProblemSidebar
                            problems=problems
                            visible=visible
                            selected_id=selected_id
                            select_problem=select_problem
                        />
                        <section class="practice-detail" aria-label="Practice problem workspace">
                            <ProblemWorkspace
                                selected=selected
                                language=language
                                code=code
                                notes=notes
                                hints_open=hints_open
                                busy=busy
                                read_only=read_only
                                remember_draft=remember_draft
                                change_language=change_language
                                reset_starter=reset_starter
                                run_tests=run_tests
                            />
                            <PracticeResultsView last_run=last_run selected_id=selected_id/>
                            <RecentAttemptsList attempts=attempts/>
                        </section>
                    </div>
                </div>
            </Show>
        </div>
    }
}

#[component]
fn PracticeHeader(
    problems: RwSignal<Vec<PracticeProblem>>,
    read_only: RwSignal<bool>,
    busy: RwSignal<bool>,
    creating: RwSignal<bool>,
    timer_seconds: RwSignal<u64>,
    timer_running: RwSignal<bool>,
) -> impl IntoView {
    view! {
        <div class="card-head">
            <div>
                <h2>"Offline Coding Practice Lab"</h2>
                <p class="card-desc">
                    "Self-paced drills. The local host runs the submitted solution; this tab only shows that report."
                </p>
            </div>
            <div class="practice-head-controls">
                <span class="pill pill-vault-unlocked tabular">
                    {move || {
                        if read_only.get() {
                            "Static Mode".to_owned()
                        } else {
                            progress_label(&problems.get())
                        }
                    }}
                </span>
                <div class="practice-timer" aria-label="Mock interview stopwatch">
                    <span class="practice-timer-display tabular">
                        {move || format_timer(timer_seconds.get())}
                    </span>
                    <button
                        class="btn btn-sm"
                        type="button"
                        on:click=move |_| timer_running.update(|running| *running = !*running)
                    >
                        {move || if timer_running.get() { "Pause" } else { "Start" }}
                    </button>
                    <button
                        class="btn btn-sm btn-ghost"
                        type="button"
                        on:click=move |_| {
                            timer_running.set(false);
                            timer_seconds.set(0);
                        }
                    >
                        "Reset"
                    </button>
                </div>
                <Show when=move || !read_only.get()>
                    <button
                        class="btn btn-primary btn-sm"
                        type="button"
                        disabled=move || busy.get()
                        on:click=move |_| creating.update(|open| *open = !*open)
                    >
                        "+ Add Custom Problem"
                    </button>
                </Show>
            </div>
        </div>
    }
}

#[component]
fn PracticeFilterPills(
    problems: RwSignal<Vec<PracticeProblem>>,
    filter: RwSignal<PracticeFilter>,
    category: RwSignal<String>,
    selected_id: RwSignal<Option<String>>,
    select_problem: Callback<String>,
) -> impl IntoView {
    view! {
        <div class="status-pills" role="tablist" aria-label="Filter practice problems">
            {PracticeFilter::ALL
                .into_iter()
                .map(|pill| {
                    view! {
                        <button
                            class="status-pill-btn"
                            class:is-active=move || filter.get() == pill
                            type="button"
                            on:click=move |_| {
                                filter.set(pill);
                                select_first_visible(
                                    problems,
                                    filter,
                                    category,
                                    selected_id,
                                    select_problem,
                                );
                            }
                        >
                            {pill.label()}
                            " "
                            <span class="tabular">
                                {move || filter_count(&problems.get(), pill).to_string()}
                            </span>
                        </button>
                    }
                })
                .collect_view()}
        </div>
    }
}

#[component]
fn CategorySelect(
    options: Memo<Vec<String>>,
    category: RwSignal<String>,
    problems: RwSignal<Vec<PracticeProblem>>,
    filter: RwSignal<PracticeFilter>,
    selected_id: RwSignal<Option<String>>,
    select_problem: Callback<String>,
) -> impl IntoView {
    view! {
        <div class="discover-field">
            <label class="field-label" for="practice-category">"Category"</label>
            <select
                id="practice-category"
                class="discover-select"
                aria-label="Filter practice problems by category"
                on:change=move |event| {
                    category.set(event_target_value(&event));
                    select_first_visible(problems, filter, category, selected_id, select_problem);
                }
            >
                <option value="" selected=move || category.get().is_empty()>
                    "All categories"
                </option>
                {move || {
                    options
                        .get()
                        .into_iter()
                        .map(|name| {
                            let selected_name = name.clone();
                            let option_value = name.clone();
                            view! {
                                <option
                                    value=option_value
                                    selected=move || category.get() == selected_name
                                >
                                    {name}
                                </option>
                            }
                        })
                        .collect_view()
                }}
            </select>
        </div>
    }
}

#[component]
fn CustomProblemDrawer(
    create_draft: RwSignal<CustomProblemDraft>,
    creating: RwSignal<bool>,
    busy: RwSignal<bool>,
    save_custom: Callback<SubmitEvent>,
) -> impl IntoView {
    view! {
        <section class="practice-create-panel" aria-label="Add custom practice problem">
            <div class="app-editor-head">
                <div class="app-editor-title">
                    <h3>"Author Custom Practice Problem"</h3>
                    <span class="chip">"source_tag: user_custom"</span>
                </div>
                <span class="safety-pill-amber">
                    "Zero-PII Enforced · Stored in Local SQLite"
                </span>
            </div>
            <form class="draft-form" novalidate on:submit=move |event| save_custom.run(event)>
                <div class="practice-create-grid">
                    <div class="discover-field">
                        <label class="field-label" for="practice-new-title">"Title"</label>
                        <input
                            id="practice-new-title"
                            class="search-input discover-input"
                            type="text"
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
                        <label class="field-label" for="practice-new-difficulty">
                            "Difficulty"
                        </label>
                        <select
                            id="practice-new-difficulty"
                            class="discover-select"
                            aria-label="Problem difficulty"
                            on:change=move |event| {
                                if let Some(difficulty) =
                                    PracticeDifficulty::parse(&event_target_value(&event))
                                {
                                    create_draft.update(|draft| {
                                        draft.difficulty = difficulty;
                                    });
                                }
                            }
                        >
                            <option value="easy">"Easy"</option>
                            <option value="medium" selected>"Medium"</option>
                            <option value="hard">"Hard"</option>
                        </select>
                    </div>
                    <div class="discover-field">
                        <label class="field-label" for="practice-new-category">
                            "Category"
                        </label>
                        <input
                            id="practice-new-category"
                            class="search-input discover-input"
                            type="text"
                            autocomplete="off"
                            prop:value=move || create_draft.get().category
                            on:input=move |event| {
                                create_draft.update(|draft| {
                                    draft.category = event_target_value(&event);
                                });
                            }
                        />
                    </div>
                </div>
                <label class="field-label" for="practice-new-prompt">
                    "Problem Statement"
                </label>
                <textarea
                    id="practice-new-prompt"
                    class="draft-textarea"
                    rows="4"
                    prop:value=move || create_draft.get().prompt_md
                    on:input=move |event| {
                        create_draft.update(|draft| {
                            draft.prompt_md = event_target_value(&event);
                        });
                    }
                ></textarea>
                <div class="practice-create-two-col">
                    <div class="discover-field">
                        <label class="field-label" for="practice-new-constraints">
                            "Constraints (Optional)"
                        </label>
                        <textarea
                            id="practice-new-constraints"
                            class="draft-textarea app-edit-textarea"
                            rows="3"
                            prop:value=move || create_draft.get().constraints
                            on:input=move |event| {
                                create_draft.update(|draft| {
                                    draft.constraints = event_target_value(&event);
                                });
                            }
                        ></textarea>
                    </div>
                    <div class="discover-field">
                        <label class="field-label" for="practice-new-hints">
                            "Hints (Optional, one per line)"
                        </label>
                        <textarea
                            id="practice-new-hints"
                            class="draft-textarea app-edit-textarea"
                            rows="3"
                            prop:value=move || create_draft.get().hints
                            on:input=move |event| {
                                create_draft.update(|draft| {
                                    draft.hints = event_target_value(&event);
                                });
                            }
                        ></textarea>
                    </div>
                </div>
                <div class="practice-cases-head">
                    <span class="field-label">"Test Cases (At least 1 required)"</span>
                    <button
                        class="btn btn-sm"
                        type="button"
                        on:click=move |_| {
                            create_draft.update(|draft| {
                                let n = draft.cases.len() + 1;
                                draft.cases.push(PracticeTestCase {
                                    label: format!("Case {n}"),
                                    input: String::new(),
                                    expected_output: String::new(),
                                });
                            });
                        }
                    >
                        "+ Add Test Case"
                    </button>
                </div>
                <div class="practice-cases-list">
                    {move || {
                        create_draft
                            .get()
                            .cases
                            .into_iter()
                            .enumerate()
                            .map(|(index, case)| {
                                view! {
                                    <CustomCaseRow
                                        index=index
                                        case=case
                                        create_draft=create_draft
                                    />
                                }
                            })
                            .collect_view()
                    }}
                </div>
                <div class="draft-actions">
                    <span class="card-desc">
                        "Starter code defaults for Python, Rust, and C++20."
                    </span>
                    <div class="inline-actions">
                        <button
                            class="btn"
                            type="button"
                            on:click=move |_| creating.set(false)
                        >
                            "Cancel"
                        </button>
                        <button
                            class="btn btn-primary"
                            type="submit"
                            disabled=move || busy.get()
                        >
                            "Save Problem to Lab"
                        </button>
                    </div>
                </div>
            </form>
        </section>
    }
}

#[component]
fn CustomCaseRow(
    index: usize,
    case: PracticeTestCase,
    create_draft: RwSignal<CustomProblemDraft>,
) -> impl IntoView {
    view! {
        <div class="practice-case-row">
            <label class="field-label">{case.label}</label>
            <textarea
                class="practice-case-textarea"
                rows="2"
                prop:value=case.input
                on:input=move |event| {
                    create_draft.update(|draft| {
                        if let Some(row) = draft.cases.get_mut(index) {
                            row.input = event_target_value(&event);
                        }
                    });
                }
            ></textarea>
            <textarea
                class="practice-case-textarea"
                rows="2"
                prop:value=case.expected_output
                on:input=move |event| {
                    create_draft.update(|draft| {
                        if let Some(row) = draft.cases.get_mut(index) {
                            row.expected_output = event_target_value(&event);
                        }
                    });
                }
            ></textarea>
        </div>
    }
}

#[component]
fn ProblemSidebar(
    problems: RwSignal<Vec<PracticeProblem>>,
    visible: Memo<Vec<PracticeProblem>>,
    selected_id: RwSignal<Option<String>>,
    select_problem: Callback<String>,
) -> impl IntoView {
    view! {
        <aside class="practice-sidebar" aria-label="Practice problem list">
            <Show
                when=move || !visible.get().is_empty()
                fallback=move || {
                    view! {
                        <div class="vault-item">
                            {move || {
                                if problems.get().is_empty() {
                                    EMPTY_BANK_NOTE
                                } else {
                                    "No practice problems match this filter."
                                }
                            }}
                        </div>
                    }
                }
            >
                {move || {
                    visible
                        .get()
                        .into_iter()
                        .map(|problem| {
                            view! {
                                <ProblemCard
                                    problem=problem
                                    selected_id=selected_id
                                    select_problem=select_problem
                                />
                            }
                        })
                        .collect_view()
                }}
            </Show>
        </aside>
    }
}

#[component]
fn ProblemCard(
    problem: PracticeProblem,
    selected_id: RwSignal<Option<String>>,
    select_problem: Callback<String>,
) -> impl IntoView {
    let id = problem.id.clone();
    let selected_for_class = problem.id.clone();
    let category = problem.category.clone();
    let show_category = !category.is_empty();
    let custom = problem.is_custom();
    let score = if problem.solved {
        view! { <span class="practice-solved-badge">"Solved"</span> }.into_any()
    } else if problem.attempt_count > 0 {
        view! { <span class="chip tabular">{problem.best_score_label()}</span> }.into_any()
    } else {
        view! { <span class="chip">{problem.attempt_label()}</span> }.into_any()
    };
    view! {
        <button
            class="practice-problem-card"
            class:is-selected=move || {
                selected_id.get().as_deref() == Some(selected_for_class.as_str())
            }
            type="button"
            on:click=move |_| select_problem.run(id.clone())
        >
            <div class="practice-problem-title">{problem.title.clone()}</div>
            <div class="role-meta">
                <span class=problem.difficulty.badge_class()>
                    {problem.difficulty.as_str()}
                </span>
                {show_category.then(|| view! { <span class="chip">{category.clone()}</span> })}
                {custom.then(|| view! { <span class="practice-custom-badge">"Custom"</span> })}
                {score}
            </div>
        </button>
    }
}

#[component]
fn ProblemWorkspace(
    selected: Memo<Option<PracticeProblem>>,
    language: RwSignal<PracticeLanguage>,
    code: RwSignal<String>,
    notes: RwSignal<String>,
    hints_open: RwSignal<bool>,
    busy: RwSignal<bool>,
    read_only: RwSignal<bool>,
    remember_draft: Callback<()>,
    change_language: Callback<PracticeLanguage>,
    reset_starter: Callback<()>,
    run_tests: Callback<()>,
) -> impl IntoView {
    view! {
        {move || match selected.get() {
            None => view! {
                <div class="practice-detail-head">
                    <h3>"Select a problem"</h3>
                </div>
                <p class="practice-prompt">
                    "Select a problem from the sidebar or add a custom problem to begin."
                </p>
            }
                .into_any(),
            Some(problem) => view! {
                <SelectedProblem
                    problem=problem
                    language=language
                    code=code
                    notes=notes
                    hints_open=hints_open
                    busy=busy
                    read_only=read_only
                    remember_draft=remember_draft
                    change_language=change_language
                    reset_starter=reset_starter
                    run_tests=run_tests
                />
            }
                .into_any(),
        }}
    }
}

#[component]
fn SelectedProblem(
    problem: PracticeProblem,
    language: RwSignal<PracticeLanguage>,
    code: RwSignal<String>,
    notes: RwSignal<String>,
    hints_open: RwSignal<bool>,
    busy: RwSignal<bool>,
    read_only: RwSignal<bool>,
    remember_draft: Callback<()>,
    change_language: Callback<PracticeLanguage>,
    reset_starter: Callback<()>,
    run_tests: Callback<()>,
) -> impl IntoView {
    let hints = problem.hints.clone();
    let hint_count = hints.len();
    let cases = problem
        .test_cases
        .iter()
        .take(3)
        .cloned()
        .collect::<Vec<_>>();
    let category = problem.category.clone();
    let show_category = !category.is_empty();
    let custom = problem.is_custom();
    let constraints = problem.constraints.clone();
    let show_constraints = !constraints.trim().is_empty();
    view! {
        <div class="practice-detail-head">
            <h3>{problem.title.clone()}</h3>
            <div class="role-meta">
                <span class=problem.difficulty.badge_class()>
                    {problem.difficulty.as_str()}
                </span>
                {show_category.then(|| view! { <span class="chip">{category.clone()}</span> })}
                {custom.then(|| view! { <span class="practice-custom-badge">"Custom"</span> })}
                <span class="chip tabular">
                    {format!(
                        "{} · best {}",
                        problem.attempt_label(),
                        problem.best_score_label()
                    )}
                </span>
            </div>
        </div>
        <pre class="practice-prompt">{problem.prompt_md.clone()}</pre>
        {show_constraints.then(|| {
            view! {
                <pre class="practice-constraints">
                    {format!("Constraints:\n{constraints}")}
                </pre>
            }
        })}
        {(hint_count > 0).then(|| {
            view! {
                <div class="practice-hints-wrap">
                    <button
                        class="btn btn-sm"
                        type="button"
                        on:click=move |_| hints_open.update(|open| *open = !*open)
                    >
                        {move || {
                            if hints_open.get() {
                                format!("Hide Hints ({hint_count})")
                            } else {
                                format!("Show Hints ({hint_count})")
                            }
                        }}
                    </button>
                    <ul
                        class="practice-hints-list"
                        class:hidden=move || !hints_open.get()
                    >
                        {hints
                            .iter()
                            .map(|hint| view! { <li>{hint.clone()}</li> })
                            .collect_view()}
                    </ul>
                </div>
            }
        })}
        <div class="practice-sample-cases">
            {cases
                .into_iter()
                .map(|case| {
                    view! {
                        <div class="practice-sample-card">
                            <strong>{case.label}</strong>
                            <span class="card-desc">"Input"</span>
                            <pre class="practice-io-pre">{case.input}</pre>
                            <span class="card-desc">"Expected Output"</span>
                            <pre class="practice-io-pre">{case.expected_output}</pre>
                        </div>
                    }
                })
                .collect_view()}
        </div>
        <div class="practice-editor-bar">
            <div class="practice-editor-left">
                <label class="field-label" for="practice-lang">"Language"</label>
                <select
                    id="practice-lang"
                    class="discover-select practice-lang-select"
                    aria-label="Solution language"
                    on:change=move |event| {
                        if let Some(next) = PracticeLanguage::parse(&event_target_value(&event)) {
                            change_language.run(next);
                        }
                    }
                >
                    {PracticeLanguage::ALL
                        .into_iter()
                        .map(|lang| {
                            view! {
                                <option
                                    value=lang.as_str()
                                    selected=move || language.get() == lang
                                >
                                    {lang.label()}
                                </option>
                            }
                        })
                        .collect_view()}
                </select>
                <button
                    class="btn btn-sm"
                    type="button"
                    on:click=move |_| reset_starter.run(())
                >
                    "Reset Starter"
                </button>
            </div>
            <div class="practice-editor-right">
                <input
                    class="search-input practice-notes-input"
                    type="text"
                    placeholder="Optional attempt notes (zero-PII)…"
                    autocomplete="off"
                    prop:value=move || notes.get()
                    on:input=move |event| notes.set(event_target_value(&event))
                />
                <button
                    class="btn btn-primary btn-sm"
                    type="button"
                    disabled=move || busy.get() || read_only.get()
                    on:click=move |_| run_tests.run(())
                >
                    "Run Tests Locally"
                </button>
            </div>
        </div>
        <textarea
            class="practice-code-editor"
            rows="14"
            spellcheck="false"
            autocomplete="off"
            aria-label="Code editor"
            prop:value=move || code.get()
            on:input=move |event| {
                code.set(event_target_value(&event));
                remember_draft.run(());
            }
        ></textarea>
    }
}

#[component]
fn PracticeResultsView(
    last_run: RwSignal<Option<PracticeRunReport>>,
    selected_id: RwSignal<Option<String>>,
) -> impl IntoView {
    view! {
        <Show when=move || {
            last_run.get().is_some_and(|report| {
                selected_id.get().as_deref() == Some(report.problem_id.as_str())
                    || report.problem_id.is_empty()
            })
        }>
            {move || last_run.get().map(|report| view! { <RunReportCard report=report/> })}
        </Show>
    }
}

#[component]
fn RunReportCard(report: PracticeRunReport) -> impl IntoView {
    let all_passed = report.all_passed;
    let summary = report.summary_label();
    let runtime = format!("{} ms", report.runtime_ms);
    let compile_error = report.compile_error.clone();
    view! {
        <div class="practice-results" aria-live="polite">
            <div
                class="practice-results-summary"
                class:is-pass=all_passed
                class:is-fail=!all_passed
            >
                <span>{summary}</span>
                <span class="tabular">{runtime}</span>
            </div>
            {compile_error.map(|error| {
                view! {
                    <div class="practice-result-card is-fail">
                        <strong>"Compiler / Runtime Error"</strong>
                        <pre class="practice-io-pre">{error}</pre>
                    </div>
                }
            })}
            {report
                .results
                .into_iter()
                .map(|case| view! { <CaseResultCard case=case/> })
                .collect_view()}
        </div>
    }
}

#[component]
fn CaseResultCard(case: crate::practice::PracticeCaseResult) -> impl IntoView {
    let status = if case.timed_out {
        "TIMEOUT"
    } else if case.passed {
        "PASS"
    } else {
        "FAIL"
    };
    let passed = case.passed;
    let stderr = case.stderr.clone();
    let show_stderr = !stderr.trim().is_empty();
    view! {
        <div
            class="practice-result-card"
            class:is-pass=passed
            class:is-fail=!passed
        >
            <div class="vault-item-head">
                <span>{case.label.clone()}</span>
                <div class="role-meta">
                    <span class=if passed {
                        "gate-badge gate-pass"
                    } else {
                        "gate-badge gate-fail"
                    }>
                        {status}
                    </span>
                    <span class="chip tabular">{format!("{} ms", case.elapsed_ms)}</span>
                </div>
            </div>
            <div class="practice-result-grid">
                <div>
                    <span class="card-desc">"Input"</span>
                    <pre class="practice-io-pre">{case.input.clone()}</pre>
                </div>
                <div>
                    <span class="card-desc">"Expected Output"</span>
                    <pre class="practice-io-pre">{case.expected_output.clone()}</pre>
                </div>
                <div>
                    <span class="card-desc">"Actual Output"</span>
                    <pre class="practice-io-pre">{case.actual_output.clone()}</pre>
                </div>
            </div>
            {show_stderr.then(|| {
                view! {
                    <span class="card-desc">"stderr"</span>
                    <pre class="practice-io-pre">{stderr.clone()}</pre>
                }
            })}
        </div>
    }
}

#[component]
fn RecentAttemptsList(attempts: RwSignal<Vec<PracticeAttempt>>) -> impl IntoView {
    view! {
        <div class="practice-attempts-section">
            <h4>"Recent Attempts"</h4>
            <div class="stack-list">
                <Show
                    when=move || !attempts.get().is_empty()
                    fallback=|| {
                        view! {
                            <div class="vault-item">
                                "No local test runs recorded for this problem yet."
                            </div>
                        }
                    }
                >
                    {move || {
                        attempts
                            .get()
                            .into_iter()
                            .map(|attempt| view! { <AttemptCard attempt=attempt/> })
                            .collect_view()
                    }}
                </Show>
            </div>
        </div>
    }
}

#[component]
fn AttemptCard(attempt: PracticeAttempt) -> impl IntoView {
    let passed = attempt.all_passed();
    let notes = attempt.notes.clone();
    let show_notes = !notes.trim().is_empty();
    view! {
        <div class="vault-item">
            <div class="vault-item-head">
                <div class="role-meta">
                    <span class=if passed {
                        "gate-badge gate-pass"
                    } else {
                        "gate-badge gate-fail"
                    }>
                        {attempt.score_label()}
                    </span>
                    <span class="chip">{attempt.language.as_str()}</span>
                    <span class="chip tabular">{format!("{} ms", attempt.runtime_ms)}</span>
                </div>
                <span class="card-desc tabular">{attempt.created_at.clone()}</span>
            </div>
            {show_notes.then(|| view! { <div class="vault-msg">{notes.clone()}</div> })}
        </div>
    }
}
