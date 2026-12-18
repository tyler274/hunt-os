//! **Answer Vault**: reusable local-only candidate answers.
//!
//! The view loads `ListAnswers` through the typed client and renders the
//! filtered page from [`crate::answers`]. Category, status, and search stay in
//! the browser. Creates, edits, and deletes go through `CreateAnswer`,
//! `UpdateAnswer`, and `DeleteAnswer`. A write the server rejects — including
//! the zero-PII guard — leaves the draft on screen with the error and stores
//! nothing. A static snapshot has no answer export, so the tab stays locked
//! and refuses writes instead of inventing an unlock path.

use std::time::Duration;

use hunt_api::routes::{CreateAnswer, DeleteAnswer, ListAnswers, UpdateAnswer};
use hunt_api::{
    AnswerCategory, AnswerFilter, AnswerListResponse, AnswerStatus, HuntApiError, HuntClient,
    TransportKind,
};
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::answers::{
    answer_page, answer_update, category_label, new_answer, status_badge_class, status_class,
    status_label, subtitle, validate_draft, verified_swarm_markdown, AnswerCard, AnswerControls,
    AnswerDraft, AnswerPage, CATEGORIES, SNAPSHOT_NOTICE, STATUSES, STORAGE_NOTICE,
};
use crate::browser::loopback_client;

/// Seconds between polls while the Answer Vault is visible.
pub const POLL_SECS: u64 = 15;

/// How long a second-click delete stays armed.
const DELETE_ARM_MS: u32 = 4_000;

async fn load_answers() -> Result<AnswerListResponse, HuntApiError> {
    let client = loopback_client();
    if client.transport() == TransportKind::StaticSnapshot {
        return Err(HuntApiError::ReadOnlySnapshot {
            operation: "list_answers",
        });
    }
    client.call(&ListAnswers(AnswerFilter::default())).await
}

fn copy_text(text: String) {
    spawn_local(async move {
        let Some(window) = web_sys::window() else {
            return;
        };
        let promise = window.navigator().clipboard().write_text(&text);
        let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
    });
}

#[component]
pub fn AnswersView(#[prop(into)] active: Signal<bool>) -> impl IntoView {
    let response = RwSignal::new(None::<AnswerListResponse>);
    let controls = RwSignal::new(AnswerControls::default());
    let read_only = RwSignal::new(false);
    let load_error = RwSignal::new(None::<String>);
    let editing_id = RwSignal::new(None::<String>);
    let confirming_id = RwSignal::new(None::<String>);
    let creating = RwSignal::new(false);
    let create_draft = RwSignal::new(AnswerDraft::default());
    let edit_draft = RwSignal::new(AnswerDraft::default());
    let saved_pattern = RwSignal::new(String::new());
    let feedback = RwSignal::new(None::<(String, bool)>);
    let busy = RwSignal::new(false);
    let copied = RwSignal::new(false);
    let tick = RwSignal::new(0_u64);
    let in_flight = StoredValue::new(false);

    let page = Memo::new(move |_| {
        response
            .get()
            .as_ref()
            .map(|loaded| answer_page(loaded, &controls.get()))
    });

    Effect::new(move |_| {
        tick.track();
        if !active.get() || in_flight.get_value() {
            return;
        }
        in_flight.set_value(true);
        spawn_local(async move {
            let result = load_answers().await;
            in_flight.set_value(false);
            match result {
                Ok(loaded) => {
                    response.set(Some(loaded));
                    read_only.set(false);
                    load_error.set(None);
                }
                Err(HuntApiError::ReadOnlySnapshot { .. }) => {
                    read_only.set(true);
                    load_error.set(None);
                }
                Err(error) => load_error.set(Some(error.to_string())),
            }
        });
    });

    match set_interval_with_handle(
        move || tick.update(|n| *n += 1),
        Duration::from_secs(POLL_SECS),
    ) {
        Ok(handle) => on_cleanup(move || handle.clear()),
        Err(_) => load_error.set(Some(
            "Live refresh is unavailable; reload the page to update.".to_owned(),
        )),
    }

    let refresh = move || tick.update(|n| *n += 1);
    let loaded = move || response.get().is_some();

    let disarm = StoredValue::new(None::<TimeoutHandle>);
    let confirming = StoredValue::new(confirming_id);
    let arm_delete = move |id: String| {
        if let Some(handle) = disarm.get_value() {
            handle.clear();
        }
        confirming.get_value().set(Some(id));
        if let Ok(handle) = set_timeout_with_handle(
            move || confirming.get_value().set(None),
            Duration::from_millis(u64::from(DELETE_ARM_MS)),
        ) {
            disarm.set_value(Some(handle));
        }
    };
    on_cleanup(move || {
        if let Some(handle) = disarm.get_value() {
            handle.clear();
        }
    });

    let start_create = move |_| {
        feedback.set(None);
        editing_id.set(None);
        confirming_id.set(None);
        create_draft.set(AnswerDraft::default());
        creating.set(true);
    };
    let cancel_create = move |_| creating.set(false);

    let save_create = move |event: SubmitEvent| {
        event.prevent_default();
        if busy.get_untracked() || read_only.get_untracked() {
            return;
        }
        let draft = create_draft.get_untracked();
        if let Err(block) = validate_draft(&draft) {
            feedback.set(Some((block.message().to_owned(), true)));
            return;
        }
        let body = new_answer(&draft);
        busy.set(true);
        feedback.set(None);
        spawn_local(async move {
            match loopback_client().call(&CreateAnswer(body)).await {
                Ok(_) => {
                    creating.set(false);
                    create_draft.set(AnswerDraft::default());
                    feedback.set(Some(("Answer saved.".to_owned(), false)));
                    refresh();
                }
                Err(error) => {
                    // The draft stays in its signal; the server stored nothing.
                    feedback.set(Some((error.to_string(), true)));
                }
            }
            busy.set(false);
        });
    };

    let start_edit = move |id: String, draft: AnswerDraft| {
        feedback.set(None);
        creating.set(false);
        confirming_id.set(None);
        saved_pattern.set(draft.pattern.clone());
        edit_draft.set(draft);
        editing_id.set(Some(id));
    };
    let cancel_edit = move |_| editing_id.set(None);

    let save_edit = move |event: SubmitEvent| {
        event.prevent_default();
        if busy.get_untracked() || read_only.get_untracked() {
            return;
        }
        let Some(id) = editing_id.get_untracked() else {
            return;
        };
        let draft = edit_draft.get_untracked();
        if let Err(block) = validate_draft(&draft) {
            feedback.set(Some((block.message().to_owned(), true)));
            return;
        }
        let body = answer_update(&draft, &saved_pattern.get_untracked());
        busy.set(true);
        feedback.set(None);
        spawn_local(async move {
            match loopback_client().call(&UpdateAnswer { id, body }).await {
                Ok(_) => {
                    editing_id.set(None);
                    feedback.set(Some(("Answer updated.".to_owned(), false)));
                    refresh();
                }
                Err(error) => {
                    feedback.set(Some((error.to_string(), true)));
                }
            }
            busy.set(false);
        });
    };

    let confirm_delete = move |id: String| {
        if busy.get_untracked() || read_only.get_untracked() {
            return;
        }
        busy.set(true);
        feedback.set(None);
        if let Some(handle) = disarm.get_value() {
            handle.clear();
        }
        spawn_local(async move {
            match loopback_client()
                .call(&DeleteAnswer { id: id.clone() })
                .await
            {
                Ok(_) => {
                    if editing_id.get_untracked().as_deref() == Some(id.as_str()) {
                        editing_id.set(None);
                    }
                    confirming_id.set(None);
                    feedback.set(Some(("Answer deleted.".to_owned(), false)));
                    refresh();
                }
                Err(error) => {
                    confirming_id.set(None);
                    feedback.set(Some((error.to_string(), true)));
                }
            }
            busy.set(false);
        });
    };

    let copy_swarm = move |_| {
        let Some(loaded) = response.get_untracked() else {
            return;
        };
        let Some(markdown) = verified_swarm_markdown(&loaded.answers) else {
            feedback.set(Some((
                "No verified answers with text to copy.".to_owned(),
                true,
            )));
            return;
        };
        copy_text(markdown);
        copied.set(true);
        feedback.set(Some((
            "Copied the verified vault for the swarm.".to_owned(),
            false,
        )));
        let _ = set_timeout_with_handle(move || copied.set(false), Duration::from_millis(1_400));
    };

    view! {
        <div class="answers-card" data-testid="answers-view">
            <div class="card-head">
                <p class="card-desc">{move || subtitle(page.get().as_ref(), read_only.get())}</p>
                <div class="inline-actions">
                    <button
                        class="btn btn-sm"
                        type="button"
                        disabled=move || read_only.get() || !loaded() || busy.get()
                        on:click=start_create
                    >
                        "New answer"
                    </button>
                    <button
                        class="btn btn-sm"
                        type="button"
                        class:is-copied=move || copied.get()
                        disabled=move || !loaded()
                        on:click=copy_swarm
                    >
                        {move || if copied.get() { "Copied" } else { "Copy for swarm" }}
                    </button>
                </div>
            </div>

            <Show when=move || load_error.get().is_some()>
                <div class="banner" role="alert">
                    {move || {
                        let stale = if loaded() { " Showing the last good data." } else { "" };
                        format!(
                            "Could not load the answer vault: {}.{stale}",
                            load_error.get().unwrap_or_default()
                        )
                    }}
                </div>
            </Show>
            <Show when=move || read_only.get()>
                <div class="banner" role="status">{SNAPSHOT_NOTICE}</div>
            </Show>
            <Show when=move || loaded() && !read_only.get()>
                <div class="banner" role="status">{STORAGE_NOTICE}</div>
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

            <Show when=move || loaded() && !read_only.get()>
                <AnswersStats page=page controls=controls/>
            </Show>
            <Show when=move || loaded() && !read_only.get()>
                <AnswersToolbar controls=controls/>
            </Show>
            <Show when=move || creating.get() && !read_only.get()>
                <CreateForm
                    draft=create_draft
                    busy=busy.into()
                    on_submit=save_create
                    on_cancel=cancel_create
                />
            </Show>

            <Show when=move || {
                loaded()
                    && !read_only.get()
                    && page
                        .get()
                        .is_some_and(|page| page.has_filters && page.cards.is_empty())
            }>
                <p class="empty-state">"No answers match these filters."</p>
            </Show>
            <Show when=move || {
                loaded()
                    && !read_only.get()
                    && page
                        .get()
                        .is_some_and(|page| page.cards.is_empty() && !page.has_filters)
            }>
                <p class="empty-state">"No answers yet. Add the questions you answer over and over."</p>
            </Show>
            <Show when=move || loaded() && !read_only.get()>
                <div class="answers-grid">
                    <For
                        each=move || page.get().map(|page| page.cards).unwrap_or_default()
                        key=|card| card.id.clone()
                        let:card
                    >
                        <AnswerCardView
                            card=card
                            editing_id=editing_id.into()
                            confirming_id=confirming_id.into()
                            edit_draft=edit_draft
                            busy=busy.into()
                            on_edit=start_edit
                            on_cancel_edit=cancel_edit
                            on_save_edit=save_edit
                            on_ask_delete=arm_delete
                            on_confirm_delete=confirm_delete
                        />
                    </For>
                </div>
            </Show>
        </div>
    }
}

#[component]
fn AnswersStats(
    page: Memo<Option<AnswerPage>>,
    controls: RwSignal<AnswerControls>,
) -> impl IntoView {
    let count = move |status: Option<AnswerStatus>| {
        page.get()
            .map(|page| match status {
                None => page.counts.total,
                Some(AnswerStatus::NeedsInput) => page.counts.needs_input,
                Some(AnswerStatus::Verified) => page.counts.verified,
                Some(AnswerStatus::SkipAlways) => page.counts.skip_always,
            })
            .unwrap_or(0)
    };
    let pressed =
        move |status: Option<AnswerStatus>| controls.with(|controls| controls.status == status);
    let select = move |status: Option<AnswerStatus>| {
        controls.update(|controls| controls.toggle_status(status));
    };

    view! {
        <div class="answers-stats-strip" role="group" aria-label="Filter by answer status">
            <StatButton
                label="Needs Input"
                count=move || count(Some(AnswerStatus::NeedsInput))
                pressed=move || pressed(Some(AnswerStatus::NeedsInput))
                on_click=move |_| select(Some(AnswerStatus::NeedsInput))
            />
            <StatButton
                label="Verified"
                count=move || count(Some(AnswerStatus::Verified))
                pressed=move || pressed(Some(AnswerStatus::Verified))
                on_click=move |_| select(Some(AnswerStatus::Verified))
            />
            <StatButton
                label="Total"
                count=move || count(None)
                pressed=move || pressed(None)
                on_click=move |_| select(None)
            />
        </div>
    }
}

#[component]
fn StatButton<C, P, F>(label: &'static str, count: C, pressed: P, on_click: F) -> impl IntoView
where
    C: Fn() -> usize + Copy + Send + Sync + 'static,
    P: Fn() -> bool + Copy + Send + Sync + 'static,
    F: Fn(leptos::ev::MouseEvent) + Copy + Send + Sync + 'static,
{
    view! {
        <button
            class="stat-filter-btn"
            class:is-active=move || pressed()
            type="button"
            aria-pressed=move || if pressed() { "true" } else { "false" }
            on:click=on_click
        >
            <span class="stat-filter-label">{label}</span>
            <span class="stat-filter-value">{move || count().to_string()}</span>
        </button>
    }
}

#[component]
fn AnswersToolbar(controls: RwSignal<AnswerControls>) -> impl IntoView {
    view! {
        <div class="answers-toolbar">
            <input
                class="search-input"
                type="search"
                placeholder="Search questions, answers, notes…"
                autocomplete="off"
                spellcheck="false"
                prop:value=move || controls.with(|controls| controls.search.clone())
                on:input=move |event| {
                    let value = event_target_value(&event);
                    controls.update(|controls| controls.set_search(value));
                }
            />
            <select
                aria-label="Category"
                prop:value=move || {
                    controls.with(|controls| {
                        controls
                            .category
                            .map(|category| category.as_str().to_owned())
                            .unwrap_or_default()
                    })
                }
                on:change=move |event| {
                    let value = event_target_value(&event);
                    controls.update(|controls| {
                        controls.set_category(AnswerCategory::parse(&value).ok());
                    });
                }
            >
                <option value="">"All categories"</option>
                {CATEGORIES
                    .iter()
                    .map(|category| {
                        view! { <option value=category.as_str()>{category_label(*category)}</option> }
                    })
                    .collect_view()}
            </select>
            <select
                aria-label="Status"
                prop:value=move || {
                    controls.with(|controls| {
                        controls
                            .status
                            .map(|status| status.as_str().to_owned())
                            .unwrap_or_default()
                    })
                }
                on:change=move |event| {
                    let value = event_target_value(&event);
                    controls.update(|controls| {
                        controls.status = AnswerStatus::parse(&value).ok();
                    });
                }
            >
                <option value="">"All statuses"</option>
                {STATUSES
                    .iter()
                    .map(|status| {
                        view! { <option value=status.as_str()>{status_label(*status)}</option> }
                    })
                    .collect_view()}
            </select>
        </div>
    }
}

#[component]
fn CreateForm<S, C>(
    draft: RwSignal<AnswerDraft>,
    busy: Signal<bool>,
    on_submit: S,
    on_cancel: C,
) -> impl IntoView
where
    S: Fn(SubmitEvent) + Copy + Send + Sync + 'static,
    C: Fn(leptos::ev::MouseEvent) + Copy + Send + Sync + 'static,
{
    view! {
        <form class="answers-create-form" on:submit=on_submit>
            <h3>"New answer"</h3>
            <DraftFields draft=draft/>
            <p class="card-desc">"Typing an answer into Needs Input selects Verified."</p>
            <div class="form-actions">
                <button class="btn btn-primary btn-sm" type="submit" disabled=move || busy.get()>
                    "Save answer"
                </button>
                <button class="btn btn-sm" type="button" on:click=on_cancel>"Cancel"</button>
            </div>
        </form>
    }
}

#[component]
fn DraftFields(draft: RwSignal<AnswerDraft>) -> impl IntoView {
    view! {
        <div class="answers-form-grid">
            <label class="span-2">
                "Question pattern"
                <input
                    type="text"
                    required=true
                    placeholder="How the question is usually phrased"
                    prop:value=move || draft.with(|draft| draft.pattern.clone())
                    on:input=move |event| {
                        let value = event_target_value(&event);
                        draft.update(|draft| draft.set_pattern(value));
                    }
                />
            </label>
            <label>
                "Category"
                <select
                    prop:value=move || draft.with(|draft| draft.category.as_str().to_owned())
                    on:change=move |event| {
                        let value = event_target_value(&event);
                        if let Ok(category) = AnswerCategory::parse(&value) {
                            draft.update(|draft| draft.set_category(category));
                        }
                    }
                >
                    {CATEGORIES
                        .iter()
                        .map(|category| {
                            view! { <option value=category.as_str()>{category_label(*category)}</option> }
                        })
                        .collect_view()}
                </select>
            </label>
            <label>
                "Status"
                <select
                    prop:value=move || draft.with(|draft| draft.status.as_str().to_owned())
                    on:change=move |event| {
                        let value = event_target_value(&event);
                        if let Ok(status) = AnswerStatus::parse(&value) {
                            draft.update(|draft| draft.set_status(status));
                        }
                    }
                >
                    {STATUSES
                        .iter()
                        .map(|status| {
                            view! { <option value=status.as_str()>{status_label(*status)}</option> }
                        })
                        .collect_view()}
                </select>
            </label>
            <label class="span-2">
                "Answer"
                <textarea
                    rows="4"
                    placeholder="The answer you want to reuse"
                    prop:value=move || draft.with(|draft| draft.answer_text.clone())
                    on:input=move |event| {
                        let value = event_target_value(&event);
                        draft.update(|draft| draft.set_answer_text(value));
                    }
                />
            </label>
            <label class="span-2">
                "Notes"
                <input
                    type="text"
                    placeholder="Optional context for yourself"
                    prop:value=move || draft.with(|draft| draft.notes.clone())
                    on:input=move |event| {
                        let value = event_target_value(&event);
                        draft.update(|draft| draft.set_notes(value));
                    }
                />
            </label>
        </div>
    }
}

#[component]
fn AnswerCardView<E, CE, SE, AD, CD>(
    card: AnswerCard,
    editing_id: Signal<Option<String>>,
    confirming_id: Signal<Option<String>>,
    edit_draft: RwSignal<AnswerDraft>,
    busy: Signal<bool>,
    on_edit: E,
    on_cancel_edit: CE,
    on_save_edit: SE,
    on_ask_delete: AD,
    on_confirm_delete: CD,
) -> impl IntoView
where
    E: Fn(String, AnswerDraft) + Copy + Send + Sync + 'static,
    CE: Fn(leptos::ev::MouseEvent) + Copy + Send + Sync + 'static,
    SE: Fn(SubmitEvent) + Copy + Send + Sync + 'static,
    AD: Fn(String) + Copy + Send + Sync + 'static,
    CD: Fn(String) + Copy + Send + Sync + 'static,
{
    let card = StoredValue::new(card);
    let id = StoredValue::new(card.with_value(|card| card.id.clone()));
    let draft = StoredValue::new(card.with_value(AnswerDraft::from_card));
    let editing = Signal::derive(move || {
        editing_id
            .get()
            .is_some_and(|editing| id.with_value(|id| editing == *id))
    });
    let confirming = Signal::derive(move || {
        confirming_id
            .get()
            .is_some_and(|confirming| id.with_value(|id| confirming == *id))
    });
    let status_class =
        card.with_value(|card| format!("answer-card is-{}", status_class(card.status)));
    let badge_class = card.with_value(|card| status_badge_class(card.status));
    let status_text = card.with_value(|card| status_label(card.status));
    let category_text = card.with_value(|card| category_label(card.category));
    let hits = card.with_value(|card| format!("Seen in {}x apps", card.hit_count));

    view! {
        <article class=status_class>
            <div>
                <div class="vault-item-head">
                    <div class="role-meta">
                        <span class="chip">{category_text}</span>
                        <span class=badge_class>{status_text}</span>
                    </div>
                    <span class="chip tabular">{hits}</span>
                </div>
                <Show when=move || !editing.get()>
                    <h4 class="answer-pattern">{move || card.with_value(|card| card.pattern.clone())}</h4>
                    <Show when=move || card.with_value(|card| !card.answer_text.trim().is_empty())>
                        <div class="answer-body">{move || card.with_value(|card| card.answer_text.clone())}</div>
                    </Show>
                    <Show when=move || card.with_value(|card| card.answer_text.trim().is_empty())>
                        <div class="answer-placeholder">
                            "Needs your verified answer — swarm will pause rather than guess"
                        </div>
                    </Show>
                    <Show when=move || card.with_value(|card| !card.notes.trim().is_empty())>
                        <div class="vault-msg">
                            {move || card.with_value(|card| format!("Notes: {}", card.notes))}
                        </div>
                    </Show>
                </Show>
                <Show when=move || editing.get()>
                    <form class="answer-inline-editor" on:submit=on_save_edit>
                        <DraftFields draft=edit_draft/>
                        <div class="draft-actions">
                            <span class="card-desc">"Esc to cancel · Typing an answer auto-selects Verified."</span>
                            <div class="inline-actions">
                                <button class="btn btn-sm" type="button" on:click=on_cancel_edit>"Cancel"</button>
                                <button class="btn btn-primary btn-sm" type="submit" disabled=move || busy.get()>"Save"</button>
                            </div>
                        </div>
                    </form>
                </Show>
            </div>
            <Show when=move || !editing.get()>
                <div class="resume-card-footer">
                    <span class="card-desc tabular">
                        {move || card.with_value(|card| {
                            if card.updated_at.is_empty() {
                                card.id.clone()
                            } else {
                                format!("Updated {}", card.updated_at)
                            }
                        })}
                    </span>
                    <div class="inline-actions">
                        {edit_button(id, draft, busy, on_edit)}
                        <Show when=move || !confirming.get()>
                            {id_button("btn btn-sm btn-danger-ghost", "Delete", id, busy, on_ask_delete)}
                        </Show>
                        <Show when=move || confirming.get()>
                            {id_button(
                                "btn btn-sm btn-confirm-delete",
                                "Confirm delete",
                                id,
                                busy,
                                on_confirm_delete,
                            )}
                        </Show>
                    </div>
                </div>
            </Show>
        </article>
    }
}

/// The Edit button for one card.
///
/// Built outside the card's `view!` so the click handler stays `Fn`. Moving
/// the id inside an inline handler makes that closure `FnOnce`.
fn edit_button<E>(
    id: StoredValue<String>,
    draft: StoredValue<AnswerDraft>,
    busy: Signal<bool>,
    on_edit: E,
) -> impl IntoView
where
    E: Fn(String, AnswerDraft) + Copy + Send + Sync + 'static,
{
    view! {
        <button
            class="btn btn-sm"
            type="button"
            disabled=move || busy.get()
            on:click=move |_| on_edit(id.get_value(), draft.get_value())
        >
            "Edit"
        </button>
    }
}

/// A delete or confirm button whose click handler reads its id from storage.
fn id_button<F>(
    class_name: &'static str,
    label: &'static str,
    id: StoredValue<String>,
    busy: Signal<bool>,
    on_click: F,
) -> impl IntoView
where
    F: Fn(String) + Copy + Send + Sync + 'static,
{
    view! {
        <button
            class=class_name
            type="button"
            disabled=move || busy.get()
            on:click=move |_| on_click(id.get_value())
        >
            {label}
        </button>
    }
}
