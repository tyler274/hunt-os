//! **Apply Queue**: ranked pre-flight queue, two-step batch approval, and live runs.
//!
//! The view loads the ledger and the server's gate verdicts through the typed
//! client. [`crate::apply`] ranks them with `hunt-ledger` and decides when a
//! review still authorizes a launch. Review is the first approval; creating
//! and starting a run is the second. Changing the selection or the execution
//! mode drops the held token. A static snapshot, or a host that cannot be
//! reached, stays read-only instead of retrying writes.

use std::collections::BTreeMap;
use std::time::Duration;

use hunt_api::routes::{
    CancelApplyRun, CreateApplyRun, GetApplyProfile, GetApplyQueue, GetApplyVaultStatus,
    ListApplications, ListApplyRuns, ProvideApplyCode, PutApplyProfile, ReviewApplyBatch,
    StartApplyRun,
};
use hunt_api::{
    ApplyBatchRequest, ApplyCapabilities, ApplyReviewResponse, ApplyRunWithItems, ApplyVaultStatus,
    HuntApiError, HuntClient, ProvideCodeRequest, TransportKind,
};
use hunt_domain::{AtsPlatform, CalendarDate, OpportunityId};
use hunt_ledger::Ledger;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::apply::{
    can_launch, can_review, capability_pills, create_run_request, queue_page, review_request,
    run_cards, suggested_ids, suggestion_feedback, valid_verification_code, vault_bar,
    ApplyBlockedRow, ApplyCandidateRow, ApplyControls, ApplyExecutionMode, ApplyProgress,
    ApplyQueuePage, ApplyRunCard, ApplyRunItemModel, BatchReview, CapabilityPills, ProfileDraft,
    ReviewItemRow, SuggestionFeedback, VaultBar, FILTER_ATS,
};
use crate::browser::loopback_client;

/// Seconds between polls while the Apply Queue is visible.
pub const POLL_SECS: u64 = 15;

/// One poll of everything the queue renders. Profile is separate so an open
/// drawer is not overwritten by the next refresh.
struct ApplyLoad {
    ledger: Ledger,
    today: CalendarDate,
    verdicts: Vec<hunt_api::ApplyVerdict>,
    runs: Vec<ApplyRunWithItems>,
    capabilities: ApplyCapabilities,
    storage_notice: String,
    vault: ApplyVaultStatus,
    read_only: bool,
}

async fn load_apply() -> Result<ApplyLoad, HuntApiError> {
    let client = loopback_client();
    if client.transport() == TransportKind::StaticSnapshot {
        return Err(HuntApiError::ReadOnlySnapshot {
            operation: "get_apply_queue",
        });
    }
    let file = client.call(&ListApplications).await?;
    let ledger = Ledger::from_tracker_file(file).map_err(|err| HuntApiError::Decode {
        what: "list_applications",
        message: err.to_string(),
    })?;
    let queue = client.call(&GetApplyQueue).await?;
    let today = CalendarDate::parse(&queue.today).map_err(|err| HuntApiError::Decode {
        what: "get_apply_queue",
        message: err.to_string(),
    })?;
    let listed = client.call(&ListApplyRuns).await?;
    let vault = client.call(&GetApplyVaultStatus).await?;
    Ok(ApplyLoad {
        ledger,
        today,
        verdicts: queue.roles,
        runs: listed.runs,
        capabilities: listed.capabilities,
        storage_notice: listed.storage_notice,
        vault,
        read_only: false,
    })
}

async fn load_profile() -> Result<ProfileDraft, HuntApiError> {
    let client = loopback_client();
    let response = client.call(&GetApplyProfile).await?;
    Ok(ProfileDraft::from_json(&response.profile))
}

/// Reviews the current selection. A blocked review is recorded without a token.
async fn review_batch(body: ApplyBatchRequest) -> Result<ApplyReviewResponse, HuntApiError> {
    loopback_client().call(&ReviewApplyBatch(body)).await
}

/// Creates the reviewed run and starts it. The token is the second approval.
async fn launch_batch(body: ApplyBatchRequest) -> Result<ApplyRunWithItems, HuntApiError> {
    let client = loopback_client();
    let created = client.call(&CreateApplyRun(body)).await?;
    let started = client
        .call(&StartApplyRun {
            id: created.run.run.id.clone(),
        })
        .await?;
    Ok(started.run)
}

async fn start_run(id: String) -> Result<(), HuntApiError> {
    loopback_client().call(&StartApplyRun { id }).await?;
    Ok(())
}

async fn cancel_run(id: String) -> Result<(), HuntApiError> {
    loopback_client().call(&CancelApplyRun { id }).await?;
    Ok(())
}

async fn provide_code(run_id: String, item_id: String, code: String) -> Result<(), HuntApiError> {
    let client = loopback_client();
    client
        .call(&ProvideApplyCode {
            id: run_id.clone(),
            body: ProvideCodeRequest { item_id, code },
        })
        .await?;
    client.call(&StartApplyRun { id: run_id }).await?;
    Ok(())
}

async fn save_profile(draft: &ProfileDraft) -> Result<ProfileDraft, HuntApiError> {
    let saved = loopback_client()
        .call(&PutApplyProfile(draft.to_json()))
        .await?;
    Ok(ProfileDraft::from_json(&saved.profile))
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

fn parse_id(raw: &str) -> Option<OpportunityId> {
    OpportunityId::parse(raw).ok()
}

#[component]
pub fn ApplyView(#[prop(into)] active: Signal<bool>) -> impl IntoView {
    let ledger = RwSignal::new(None::<Ledger>);
    let today = RwSignal::new(None::<CalendarDate>);
    let verdicts = RwSignal::new(Vec::<hunt_api::ApplyVerdict>::new());
    let runs = RwSignal::new(Vec::<ApplyRunWithItems>::new());
    let capabilities = RwSignal::new(None::<ApplyCapabilities>);
    let storage_notice = RwSignal::new(String::new());
    let vault = RwSignal::new(None::<ApplyVaultStatus>);
    let read_only = RwSignal::new(false);
    let controls = RwSignal::new(ApplyControls::default());
    let review = RwSignal::new(None::<BatchReview>);
    let profile = RwSignal::new(ProfileDraft::default());
    let profile_open = RwSignal::new(false);
    let profile_loaded = RwSignal::new(false);
    let feedback = RwSignal::new(None::<(String, bool)>);
    let load_error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let code_drafts = RwSignal::new(BTreeMap::<String, String>::new());
    let tick = RwSignal::new(0_u64);
    let in_flight = StoredValue::new(false);

    Effect::new(move || {
        tick.track();
        if !active.get() || in_flight.get_value() {
            return;
        }
        in_flight.set_value(true);
        spawn_local(async move {
            let result = load_apply().await;
            in_flight.set_value(false);
            match result {
                Ok(next) => {
                    ledger.set(Some(next.ledger));
                    today.set(Some(next.today));
                    verdicts.set(next.verdicts);
                    runs.set(next.runs);
                    capabilities.set(Some(next.capabilities));
                    storage_notice.set(next.storage_notice);
                    vault.set(Some(next.vault));
                    read_only.set(next.read_only);
                    load_error.set(None);
                }
                Err(HuntApiError::ReadOnlySnapshot { .. }) => {
                    read_only.set(true);
                    load_error.set(None);
                }
                Err(err) => load_error.set(Some(err.to_string())),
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

    let page = Memo::new(move |_| {
        let (Some(ledger), Some(today)) = (ledger.get(), today.get()) else {
            return None;
        };
        Some(queue_page(
            &ledger,
            &controls.get(),
            &verdicts.get(),
            &today,
        ))
    });
    let progress = Memo::new(move |_| {
        let (Some(ledger), Some(today)) = (ledger.get(), today.get()) else {
            return None;
        };
        Some(ApplyProgress::from_ledger(&ledger, &today))
    });
    let cards = Memo::new(move |_| {
        ledger
            .get()
            .map(|ledger| run_cards(&runs.get(), ledger.opportunities()))
            .unwrap_or_default()
    });
    let pills = Memo::new(move |_| {
        capabilities.get().map(|caps| {
            capability_pills(
                caps.playwright_available,
                caps.profile_configured,
                caps.verified_answers_count,
            )
        })
    });
    let vault_model = Memo::new(move |_| {
        vault.get().map(|status| {
            vault_bar(
                status.installed,
                status.status,
                &status.hint,
                &status.unlock_command,
                &status.supported_ats,
            )
        })
    });

    let drop_review = move |next: &ApplyControls| {
        review.update(|held| {
            if held.as_ref().is_some_and(|held| !held.covers(next)) {
                *held = None;
            }
        });
    };

    let on_search = move |ev: leptos::ev::Event| {
        let value = event_target_value(&ev);
        controls.update(|c| c.set_search(value));
    };

    let on_ats = move |ev: leptos::ev::Event| {
        let value = event_target_value(&ev);
        let ats = if value.is_empty() {
            None
        } else {
            AtsPlatform::parse(&value).ok()
        };
        controls.update(|c| c.set_ats(ats));
    };

    let on_mode = move |ev: leptos::ev::Event| {
        let value = event_target_value(&ev);
        let Some(mode) = ApplyExecutionMode::ALL
            .into_iter()
            .find(|mode| mode.as_wire().as_str() == value)
        else {
            return;
        };
        controls.update(|c| c.set_mode(mode));
        drop_review(&controls.get_untracked());
    };

    let toggle = Callback::new(move |(id, on, blocked): (String, bool, bool)| {
        let Some(id) = parse_id(&id) else {
            return;
        };
        controls.update(|c| {
            let _ = c.toggle(id, on, blocked);
        });
        drop_review(&controls.get_untracked());
    });

    let suggest = move |_| {
        let (Some(ledger), Some(page)) = (ledger.get_untracked(), page.get_untracked()) else {
            feedback.set(Some((
                SuggestionFeedback::Waiting.message(),
                SuggestionFeedback::Waiting.is_error(),
            )));
            return;
        };
        let note = suggestion_feedback(&page.suggestion, true);
        let ids = suggested_ids(&ledger, &page.suggestion);
        controls.update(|c| c.stage(ids));
        drop_review(&controls.get_untracked());
        feedback.set(Some((note.message(), note.is_error())));
    };

    let clear_selection = move |_| {
        controls.update(ApplyControls::clear_selection);
        drop_review(&controls.get_untracked());
    };

    let on_review = move |_| {
        if busy.get_untracked()
            || !can_review(
                read_only.get_untracked(),
                controls.with_untracked(|c| c.selected.len()),
            )
        {
            return;
        }
        let current = controls.get_untracked();
        let Some(body) = review_request(&current) else {
            return;
        };
        let ids: Vec<OpportunityId> = current.selected.iter().cloned().collect();
        let mode = current.mode;
        busy.set(true);
        spawn_local(async move {
            let result = review_batch(body).await;
            busy.set(false);
            match result {
                Ok(response) => {
                    let batch = BatchReview::from_response(ids, mode, &response);
                    let blocked = batch.blocked_count;
                    let authorized = batch.token().is_some();
                    review.set(Some(batch));
                    if authorized {
                        feedback.set(Some((
                            "Batch reviewed. Approve the launch to create and start the run."
                                .to_owned(),
                            false,
                        )));
                    } else {
                        feedback.set(Some((
                            format!(
                                "{blocked} role{} blocked. Uncheck them and review again before a run can be created.",
                                if blocked == 1 { "" } else { "s" }
                            ),
                            true,
                        )));
                    }
                }
                Err(HuntApiError::ReadOnlySnapshot { .. }) => {
                    read_only.set(true);
                    feedback.set(Some((
                        "This snapshot is read-only, so the batch was not reviewed.".to_owned(),
                        true,
                    )));
                }
                Err(err) => feedback.set(Some((format!("Review failed: {err}"), true))),
            }
        });
    };

    let on_launch = move |_| {
        if busy.get_untracked() {
            return;
        }
        let current = controls.get_untracked();
        let held = review.get_untracked();
        let Some(body) = create_run_request(&current, held.as_ref()) else {
            feedback.set(Some((
                "Review this exact selection and mode before launching.".to_owned(),
                true,
            )));
            return;
        };
        busy.set(true);
        spawn_local(async move {
            let result = launch_batch(body).await;
            busy.set(false);
            match result {
                Ok(run) => {
                    review.set(None);
                    feedback.set(Some((
                        format!(
                            "Run {} started in {} mode.",
                            run.run.id,
                            run.run.mode.as_str()
                        ),
                        false,
                    )));
                    refresh();
                }
                Err(HuntApiError::ReadOnlySnapshot { .. }) => {
                    read_only.set(true);
                    feedback.set(Some((
                        "This snapshot is read-only, so nothing was launched.".to_owned(),
                        true,
                    )));
                }
                Err(err) => feedback.set(Some((format!("Launch failed: {err}"), true))),
            }
        });
    };

    let on_start = Callback::new(move |id: String| {
        if read_only.get_untracked() {
            return;
        }
        spawn_local(async move {
            match start_run(id).await {
                Ok(()) => refresh(),
                Err(err) => feedback.set(Some((format!("Could not start the run: {err}"), true))),
            }
        });
    });

    let on_cancel = Callback::new(move |id: String| {
        if read_only.get_untracked() {
            return;
        }
        spawn_local(async move {
            match cancel_run(id).await {
                Ok(()) => {
                    feedback.set(Some((
                        "Run cancelled. Nothing further will be submitted.".to_owned(),
                        false,
                    )));
                    refresh();
                }
                Err(err) => feedback.set(Some((format!("Could not cancel the run: {err}"), true))),
            }
        });
    });

    let on_code = Callback::new(move |(run_id, item_id): (String, String)| {
        if read_only.get_untracked() {
            return;
        }
        let code =
            code_drafts.with_untracked(|drafts| drafts.get(&item_id).cloned().unwrap_or_default());
        if valid_verification_code(&code).is_none() {
            feedback.set(Some((
                "Verification codes are 4–12 letters or digits.".to_owned(),
                true,
            )));
            return;
        }
        spawn_local(async move {
            match provide_code(run_id, item_id, code).await {
                Ok(()) => {
                    feedback.set(Some(("Code saved. The run resumed.".to_owned(), false)));
                    refresh();
                }
                Err(err) => feedback.set(Some((format!("Could not submit the code: {err}"), true))),
            }
        });
    });

    let on_code_input = Callback::new(move |(item_id, value): (String, String)| {
        code_drafts.update(|drafts| {
            drafts.insert(item_id, value);
        });
    });

    let open_profile = move |_| {
        let opening = !profile_open.get_untracked();
        profile_open.set(opening);
        if opening && !profile_loaded.get_untracked() && !read_only.get_untracked() {
            spawn_local(async move {
                match load_profile().await {
                    Ok(draft) => {
                        profile.set(draft);
                        profile_loaded.set(true);
                    }
                    Err(HuntApiError::ReadOnlySnapshot { .. }) => read_only.set(true),
                    Err(err) => {
                        feedback.set(Some((format!("Could not load the profile: {err}"), true)))
                    }
                }
            });
        }
    };

    let on_save_profile = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if read_only.get_untracked() || busy.get_untracked() {
            return;
        }
        let draft = profile.get_untracked();
        busy.set(true);
        spawn_local(async move {
            let result = save_profile(&draft).await;
            busy.set(false);
            match result {
                Ok(saved) => {
                    profile.set(saved);
                    feedback.set(Some((
                        "Candidate profile saved on this machine.".to_owned(),
                        false,
                    )));
                }
                Err(HuntApiError::ReadOnlySnapshot { .. }) => {
                    read_only.set(true);
                    feedback.set(Some((
                        "This snapshot is read-only, so the profile was not saved.".to_owned(),
                        true,
                    )));
                }
                Err(err) => {
                    feedback.set(Some((format!("Could not save the profile: {err}"), true)))
                }
            }
        });
    };

    let check_vault = move |_| refresh();

    let review_enabled = Memo::new(move |_| {
        !busy.get() && can_review(read_only.get(), controls.with(|c| c.selected.len()))
    });
    let launch_enabled = Memo::new(move |_| {
        let current = controls.get();
        !busy.get() && review.with(|held| can_launch(read_only.get(), &current, held.as_ref()))
    });
    let live = Memo::new(move |_| !read_only.get() && ledger.with(Option::is_some));

    view! {
        <div class="contracts-stack" data-testid="apply-view">
            <div class="card apply-card">
                <div class="card-head">
                    <div>
                        <h2>"Native Browser Apply Queue"</h2>
                        <p id="apply-subtitle" class="card-desc">
                            "Preflight-gated local Playwright batch runner. Review a batch before anything runs. Recruiter locks and rolling caps stay blocked."
                        </p>
                    </div>
                    <div class="inline-actions">
                        <button
                            id="apply-profile-toggle"
                            class="btn btn-sm"
                            class:hidden=move || !live.get()
                            type="button"
                            aria-expanded=move || profile_open.get().to_string()
                            aria-controls="apply-profile-panel"
                            on:click=open_profile
                        >
                            "Candidate Profile"
                        </button>
                        <button
                            id="apply-refresh-btn"
                            class="btn btn-sm"
                            class:hidden=move || !live.get()
                            type="button"
                            on:click=move |_| refresh()
                        >
                            "Refresh Runs"
                        </button>
                    </div>
                </div>

                <div
                    id="apply-static-notice"
                    class="info-callout"
                    class:hidden=move || !read_only.get()
                    role="note"
                >
                    <div class="info-callout-title">"Native Browser Apply Queue Requires Local Server"</div>
                    <p class="card-desc">
                        "This dashboard is read-only. Candidate profile details, verification codes, and batch runs stay on the local host. Launch hunt serve or hunt demo locally to review and approve a batch."
                    </p>
                </div>

                <Show when=move || load_error.get().is_some()>
                    <div class="banner" role="alert">
                        {move || {
                            let stale = if ledger.with(Option::is_some) {
                                " Showing the last good queue."
                            } else {
                                ""
                            };
                            format!(
                                "Could not load the apply queue: {}.{stale}",
                                load_error.get().unwrap_or_default()
                            )
                        }}
                    </div>
                </Show>

                <div id="apply-live-wrap" class="answers-live-wrap" class:hidden=move || !live.get()>
                    {move || pills.get().map(|pills| view! { <CapabilityStrip pills=pills notice=storage_notice.get()/> })}
                    {move || vault_model.get().map(|bar| view! {
                        <VaultStrip bar=bar on_check=check_vault/>
                    })}
                    <Show when=move || feedback.get().is_some()>
                        <div
                            id="apply-feedback"
                            class="vault-feedback"
                            class:is-error=move || feedback.get().is_some_and(|(_, error)| error)
                            role="status"
                        >
                            {move || feedback.get().map(|(message, _)| message).unwrap_or_default()}
                        </div>
                    </Show>

                    <Show when=move || profile_open.get()>
                        <ProfileDrawer
                            draft=profile
                            read_only=read_only
                            busy=busy
                            on_save=on_save_profile
                            on_close=move |_| profile_open.set(false)
                        />
                    </Show>

                    <section id="apply-builder-card" class="apply-builder-card" aria-label="Apply batch builder">
                        <div class="apply-safety-banner">
                            <strong>"Fail-Closed Invariants:"</strong>
                            " Never bypasses CAPTCHAs or bot checks. Pauses on unverified questions. Preflight enforces recruiter locks, the rolling cap, and the 1-page PDF gate."
                        </div>
                        <ProgressBar progress=progress/>
                        <div class="answers-toolbar">
                            <input
                                id="apply-search"
                                class="search-input"
                                type="search"
                                placeholder="Filter queued roles by company, title, location, or resume…"
                                autocomplete="off"
                                spellcheck="false"
                                prop:value=move || controls.with(|c| c.search.clone())
                                on:input=on_search
                            />
                            <div class="select-row">
                                <select
                                    id="apply-ats-filter"
                                    aria-label="Filter queue by ATS"
                                    prop:value=move || {
                                        controls.with(|c| c.ats.map(AtsPlatform::as_str).unwrap_or("").to_owned())
                                    }
                                    on:change=on_ats
                                >
                                    <option value="">"All ATS"</option>
                                    {FILTER_ATS
                                        .into_iter()
                                        .map(|ats| {
                                            let value = ats.as_str();
                                            view! { <option value=value>{value}</option> }
                                        })
                                        .collect_view()}
                                </select>
                            </div>
                            <div class="inline-actions">
                                <button
                                    id="apply-suggest-btn"
                                    class="btn btn-sm"
                                    type="button"
                                    title="Stage the next safe batch from one ATS, capped by today's remaining goal. Never launches."
                                    on:click=suggest
                                >
                                    "Suggest Safe Batch"
                                </button>
                                <button
                                    id="apply-clear-selection"
                                    class="btn btn-sm btn-ghost"
                                    type="button"
                                    on:click=clear_selection
                                >
                                    "Clear Selection"
                                </button>
                                <span id="apply-selected-count" class="pill swarm-pill-connected tabular" aria-live="polite">
                                    {move || {
                                        page.with(|page| {
                                            format!("{} selected", page.as_ref().map(|p| p.selected_count).unwrap_or(0))
                                        })
                                    }}
                                </span>
                            </div>
                        </div>

                        <h4 class="apply-list-heading">"Ready for review"</h4>
                        <div id="apply-queue-candidates" class="apply-candidates-list">
                            <Show
                                when=move || page.with(|p| p.as_ref().is_some_and(|p| !p.ready.is_empty()))
                                fallback=move || view! {
                                    <div class="vault-item">
                                        {move || {
                                            page.with(|p| {
                                                p.as_ref()
                                                    .map(ApplyQueuePage::ready_empty_message)
                                                    .unwrap_or("Loading the ranked queue…")
                                                    .to_owned()
                                            })
                                        }}
                                    </div>
                                }
                            >
                                <For
                                    each=move || page.with(|p| p.as_ref().map(|p| p.ready.clone()).unwrap_or_default())
                                    key=|row| row.id.clone()
                                    let:row
                                >
                                    <CandidateRow row=row on_toggle=toggle/>
                                </For>
                            </Show>
                        </div>

                        <section
                            id="apply-blocked-section"
                            class="apply-blocked-section"
                            class:hidden=move || page.with(|p| p.as_ref().is_none_or(|p| p.blocked.is_empty()))
                            aria-label="Roles blocked from batching"
                        >
                            <h4 class="apply-list-heading">
                                "Blocked from batch ("
                                <span id="apply-blocked-count" class="tabular">
                                    {move || page.with(|p| p.as_ref().map(|p| p.blocked.len()).unwrap_or(0))}
                                </span>
                                ")"
                            </h4>
                            <div id="apply-blocked-candidates" class="apply-candidates-list">
                                <For
                                    each=move || page.with(|p| p.as_ref().map(|p| p.blocked.clone()).unwrap_or_default())
                                    key=|row| row.id.clone()
                                    let:row
                                >
                                    <BlockedRow row=row on_toggle=toggle/>
                                </For>
                            </div>
                        </section>

                        <Show when=move || review.with(Option::is_some)>
                            <ReviewPanel review=review/>
                        </Show>

                        <div class="apply-launch-bar">
                            <div class="inline-actions">
                                <label class="field-label" for="apply-mode-select">"Execution Mode"</label>
                                <select
                                    id="apply-mode-select"
                                    class="discover-select"
                                    aria-label="Apply execution mode"
                                    prop:value=move || controls.with(|c| c.mode.as_wire().as_str().to_owned())
                                    on:change=on_mode
                                >
                                    {ApplyExecutionMode::ALL
                                        .into_iter()
                                        .map(|mode| {
                                            let value = mode.as_wire().as_str();
                                            view! { <option value=value>{mode.label()}</option> }
                                        })
                                        .collect_view()}
                                </select>
                            </div>
                            <div class="inline-actions">
                                <button
                                    id="apply-review-btn"
                                    class="btn"
                                    type="button"
                                    disabled=move || !review_enabled.get()
                                    on:click=on_review
                                >
                                    "Review Batch"
                                </button>
                                <button
                                    id="apply-launch-btn"
                                    class="btn btn-primary"
                                    type="button"
                                    disabled=move || !launch_enabled.get()
                                    on:click=on_launch
                                >
                                    "Approve & Launch Reviewed Batch"
                                </button>
                            </div>
                        </div>
                    </section>

                    <section class="apply-runs-section" aria-label="Live apply batch runs">
                        <div class="app-editor-head">
                            <h3>"Batch Runs & Pause Resolution"</h3>
                            <span class="card-desc">
                                "Resolve verification codes, record missing questions, or open a manual bot-check link. Nothing here bypasses a challenge."
                            </span>
                        </div>
                        <div id="apply-runs-list" class="stack-list">
                            <Show
                                when=move || !cards.with(Vec::is_empty)
                                fallback=|| view! {
                                    <div class="vault-item">
                                        "No apply batch runs yet. Select queued roles, review the batch, then approve the launch."
                                    </div>
                                }
                            >
                                <For
                                    each=move || cards.get()
                                    key=|card| card.id.clone()
                                    let:card
                                >
                                    <RunCard
                                        card=card
                                        read_only=read_only
                                        drafts=code_drafts
                                        on_start=on_start
                                        on_cancel=on_cancel
                                        on_code=on_code
                                        on_code_input=on_code_input
                                    />
                                </For>
                            </Show>
                        </div>
                    </section>
                </div>
            </div>
        </div>
    }
}

#[component]
fn CapabilityStrip(pills: CapabilityPills, notice: String) -> impl IntoView {
    let playwright_class = pills.playwright_class.clone();
    let profile_class = pills.profile_class.clone();
    view! {
        <div id="apply-capabilities-strip" class="swarm-status-strip" aria-label="Apply runner capabilities">
            <span class=playwright_class>{pills.playwright}</span>
            <span class=profile_class>{pills.profile}</span>
            <span class="pill swarm-pill-connected tabular">{pills.answers}</span>
            <span class="safety-pill-amber">
                {if notice.trim().is_empty() {
                    "Local host only — never published".to_owned()
                } else {
                    notice
                }}
            </span>
        </div>
    }
}

#[component]
fn VaultStrip(
    bar: VaultBar,
    on_check: impl Fn(leptos::ev::MouseEvent) + Copy + 'static,
) -> impl IntoView {
    let class_name = bar.class_name.clone();
    let hint = bar.hint.clone();
    let label = bar.label.clone();
    let show_unlock = bar.show_unlock;
    let command = StoredValue::new(bar.unlock_command);
    let copy_label = StoredValue::new("Copy unlock command".to_owned());
    let badges = bar.supported_ats;
    view! {
        <div id="apply-vault-bar" class="apply-vault-bar" aria-label="Bitwarden vault status and supported ATS">
            <div class="apply-vault-left">
                <span class=class_name title=hint>{label}</span>
                <Show when=move || show_unlock>
                    <code class="apply-vault-cmd">{move || command.get_value()}</code>
                    {copy_button("Copy Unlock Cmd", command, copy_label)}
                </Show>
                <button class="btn btn-sm btn-ghost" type="button" on:click=on_check>
                    "Check Vault"
                </button>
            </div>
            <div class="apply-ats-badges">
                <span class="card-desc">"Supported ATS:"</span>
                {badges
                    .into_iter()
                    .map(|ats| view! { <span class="apply-ats-badge">{ats}</span> })
                    .collect_view()}
            </div>
        </div>
    }
}

#[component]
fn ProgressBar(progress: Memo<Option<ApplyProgress>>) -> impl IntoView {
    view! {
        <div class="apply-progress" aria-label="Today's confirmed applications">
            <div class="apply-progress-figures">
                <span class="apply-progress-label">
                    "Campaign day "
                    <span id="apply-progress-date" class="tabular">
                        {move || progress.with(|p| p.as_ref().map(|p| p.date.clone()).unwrap_or_else(|| "—".to_owned()))}
                    </span>
                </span>
                <strong id="apply-progress-confirmed" class="tabular">
                    {move || progress.with(|p| p.as_ref().map(|p| p.confirmed).unwrap_or(0))}
                </strong>
                <span id="apply-progress-goal" class="tabular">
                    {move || progress.with(|p| p.as_ref().map(ApplyProgress::goal_label).unwrap_or_else(|| "/ 0".to_owned()))}
                </span>
                <span id="apply-progress-remaining" class="pill tabular">
                    {move || progress.with(|p| p.as_ref().map(ApplyProgress::remaining_label).unwrap_or_default())}
                </span>
            </div>
            <progress
                class="today-bar"
                max=move || progress.with(|p| p.as_ref().map(|p| p.goal.max(1)).unwrap_or(1)).to_string()
                value=move || progress.with(|p| p.as_ref().map(|p| p.confirmed).unwrap_or(0)).to_string()
                aria-label="Confirmed applications toward today's goal"
            ></progress>
        </div>
    }
}

#[component]
fn CandidateRow(
    row: ApplyCandidateRow,
    on_toggle: Callback<(String, bool, bool)>,
) -> impl IntoView {
    let checked = row.selected;
    let checkbox_id = format!("apply-cb-{}", row.id);
    let title = row.title();
    let req_id = row.req_id.clone();
    let readiness_class = row.readiness_class();
    let readiness_label = row.readiness_label();
    let has_ats = !row.ats.is_empty();
    let has_location = !row.location.is_empty();
    let has_resume = !row.resume.is_empty();
    let ats = StoredValue::new(row.ats);
    let location = StoredValue::new(row.location);
    let resume = StoredValue::new(row.resume);
    let id = StoredValue::new(row.id);
    let href = StoredValue::new(row.url);
    view! {
        <div class="apply-candidate-row" class:is-checked=checked>
            <div class="apply-candidate-left">
                {toggle_box(checkbox_id.clone(), checked, false, false, id, on_toggle)}
                <div>
                    <label class="apply-candidate-title" for=checkbox_id>{title}</label>
                    <ReqId req_id=req_id/>
                    <div class="role-meta">
                        <span class=readiness_class>{readiness_label}</span>
                        <Show when=move || has_ats>
                            <span class="chip">{move || ats.get_value()}</span>
                        </Show>
                        <Show when=move || has_location>
                            <span class="chip">{move || location.get_value()}</span>
                        </Show>
                        <Show when=move || has_resume>
                            <span class="chip">{move || resume.get_value()}</span>
                        </Show>
                    </div>
                </div>
            </div>
            {open_link(href)}
        </div>
    }
}

#[component]
fn BlockedRow(row: ApplyBlockedRow, on_toggle: Callback<(String, bool, bool)>) -> impl IntoView {
    let checked = row.selected;
    let checkbox_id = format!("apply-cb-{}", row.id);
    let title = row.title();
    let req_id = row.req_id.clone();
    let next = StoredValue::new(row.next_step());
    let has_next = !next.with_value(String::is_empty);
    let has_ats = !row.ats.is_empty();
    let ats = StoredValue::new(row.ats);
    let reason = row.reason;
    let policy = row.policy.map(|block| block.message().to_owned());
    let has_policy = policy.is_some();
    let policy_text = StoredValue::new(policy.unwrap_or_default());
    let id = StoredValue::new(row.id);
    let href = StoredValue::new(row.url);
    view! {
        <div class="apply-candidate-row is-blocked" class:is-checked=checked>
            <div class="apply-candidate-left">
                {toggle_box(checkbox_id.clone(), checked, !checked, true, id, on_toggle)}
                <div>
                    <label class="apply-candidate-title" for=checkbox_id>{title}</label>
                    <ReqId req_id=req_id/>
                    <div class="role-meta">
                        <Show when=move || has_ats>
                            <span class="chip">{move || ats.get_value()}</span>
                        </Show>
                        <Show when=move || has_policy>
                            <span class="pill swarm-pill-warn">{move || policy_text.get_value()}</span>
                        </Show>
                    </div>
                    <div class="apply-block-reason">{reason}</div>
                    <Show when=move || has_next>
                        <div class="apply-block-next">{move || next.get_value()}</div>
                    </Show>
                </div>
            </div>
            {open_link(href)}
        </div>
    }
}

#[component]
fn ReqId(req_id: String) -> impl IntoView {
    let present = !req_id.trim().is_empty();
    let label = StoredValue::new(format!("Copy requisition ID {req_id}"));
    let value = StoredValue::new(req_id);
    view! {
        <span class="apply-req-id">
            <Show
                when=move || present
                fallback=|| view! { <span class="apply-req-missing">"No requisition ID"</span> }
            >
                <code class="apply-req-code">{move || value.get_value()}</code>
                {copy_button("Copy", value, label)}
            </Show>
        </span>
    }
}

/// A checkbox whose change handler reads its id from a `StoredValue`.
///
/// Built outside the row's `view!` so the handler stays `Fn`. Moving the id
/// inside an inline handler makes that closure `FnOnce`.
fn toggle_box(
    checkbox_id: String,
    checked: bool,
    disabled: bool,
    blocked: bool,
    id: StoredValue<String>,
    on_toggle: Callback<(String, bool, bool)>,
) -> impl IntoView {
    view! {
        <input
            id=checkbox_id
            type="checkbox"
            prop:checked=checked
            disabled=disabled
            on:change=move |ev| {
                on_toggle.run((id.get_value(), event_target_checked(&ev), blocked));
            }
        />
    }
}

/// An external posting link, omitted when the URL is empty.
fn open_link(href: StoredValue<String>) -> impl IntoView {
    view! {
        <Show when=move || !href.with_value(String::is_empty)>
            <a
                class="link-a"
                href=move || href.get_value()
                target="_blank"
                rel="noopener noreferrer"
            >
                "Open"
            </a>
        </Show>
    }
}

/// Copies `value` to the clipboard. The click handler reads a `StoredValue`
/// so the button can render more than once.
fn copy_button(
    label: &'static str,
    value: StoredValue<String>,
    aria: StoredValue<String>,
) -> impl IntoView {
    view! {
        <button
            class="btn btn-sm btn-ghost apply-copy-btn"
            type="button"
            aria-label=move || aria.get_value()
            on:click=move |ev| {
                ev.prevent_default();
                copy_text(value.get_value());
            }
        >
            {label}
        </button>
    }
}

#[component]
fn ReviewPanel(review: RwSignal<Option<BatchReview>>) -> impl IntoView {
    let items = Memo::new(move |_| {
        review.with(|held| held.as_ref().map(|r| r.items.clone()).unwrap_or_default())
    });
    view! {
        <div id="apply-review-panel" class="apply-review-panel" aria-live="polite">
            <div class="apply-review-head">
                <strong>
                    {move || {
                        review.with(|held| match held {
                            Some(held) => format!(
                                "Reviewed {} role(s) · {} · campaign day {}",
                                held.items.len(),
                                held.mode_label(),
                                if held.today.is_empty() { "—" } else { held.today.as_str() }
                            ),
                            None => String::new(),
                        })
                    }}
                </strong>
                <Show when=move || review.with(|held| held.as_ref().is_some_and(|r| r.blocked_count > 0))>
                    <span class="pill apply-review-blocked">
                        {move || {
                            review.with(|held| {
                                format!("{} blocked", held.as_ref().map(|r| r.blocked_count).unwrap_or(0))
                            })
                        }}
                    </span>
                </Show>
            </div>
            <ol class="apply-review-list">
                <For each=move || items.get() key=|item| format!("{}-{}", item.req_id, item.role) let:item>
                    <ReviewLine item=item/>
                </For>
            </ol>
        </div>
    }
}

#[component]
fn ReviewLine(item: ReviewItemRow) -> impl IntoView {
    let blocked = !item.eligible;
    let title = item.title();
    let next = StoredValue::new(item.next_step());
    let req_id = item.req_id;
    let reason = StoredValue::new(item.reason);
    let has_next = !next.with_value(String::is_empty);
    view! {
        <li class="apply-review-item" class:is-blocked=blocked>
            <span class="apply-review-name">{title}</span>
            <ReqId req_id=req_id/>
            <Show when=move || blocked>
                <div class="apply-block-reason">{move || reason.get_value()}</div>
                <Show when=move || has_next>
                    <div class="apply-block-next">{move || next.get_value()}</div>
                </Show>
            </Show>
        </li>
    }
}

#[component]
fn RunCard(
    card: ApplyRunCard,
    read_only: RwSignal<bool>,
    drafts: RwSignal<BTreeMap<String, String>>,
    on_start: Callback<String>,
    on_cancel: Callback<String>,
    on_code: Callback<(String, String)>,
    on_code_input: Callback<(String, String)>,
) -> impl IntoView {
    let actionable = card.actionable;
    let status_class = card.status_class.clone();
    let run_id = card.id.clone();
    let mode_label = card.mode_label;
    let status_label = card.status_label;
    let updated_at = card.updated_at;
    let confirmed = format!("Confirmed: {}", card.confirmed);
    let paused = format!("Paused: {}", card.paused);
    let failed = format!("Failed / Blocked: {}", card.failed);
    let total = format!("Total: {}", card.total);
    let items = card.items;
    let start_id = StoredValue::new(run_id.clone());
    let cancel_id = StoredValue::new(run_id.clone());
    let item_run = StoredValue::new(run_id);
    view! {
        <article class="apply-run-card">
            <div class="vault-item-head">
                <div class="role-meta">
                    <strong class="tabular">{move || start_id.get_value()}</strong>
                    <span class="chip">{mode_label}</span>
                    <span class=status_class>{status_label}</span>
                    <span class="card-desc tabular">{updated_at}</span>
                </div>
                <Show when=move || actionable && !read_only.get()>
                    <div class="inline-actions">
                        {run_action("btn btn-primary btn-sm", "Start / Resume", start_id, on_start)}
                        {run_action("btn btn-sm btn-danger-ghost", "Cancel", cancel_id, on_cancel)}
                    </div>
                </Show>
            </div>
            <div class="role-meta">
                <span class="pill pill-vault-unlocked tabular">{confirmed}</span>
                <span class="pill swarm-pill-warn tabular">{paused}</span>
                <span class="pill tabular">{failed}</span>
                <span class="pill tabular">{total}</span>
            </div>
            <div class="apply-items-list">
                {items
                    .into_iter()
                    .map(|item| {
                        let run_id = item_run.get_value();
                        view! {
                            <RunItem
                                item=item
                                run_id=run_id
                                drafts=drafts
                                on_code=on_code
                                on_code_input=on_code_input
                            />
                        }
                    })
                    .collect_view()}
            </div>
        </article>
    }
}

/// Starts or cancels one run. Built outside `view!` so the id stays `Fn`.
fn run_action(
    class_name: &'static str,
    label: &'static str,
    id: StoredValue<String>,
    on_click: Callback<String>,
) -> impl IntoView {
    view! {
        <button class=class_name type="button" on:click=move |_| on_click.run(id.get_value())>
            {label}
        </button>
    }
}

#[component]
fn RunItem(
    item: ApplyRunItemModel,
    run_id: String,
    drafts: RwSignal<BTreeMap<String, String>>,
    on_code: Callback<(String, String)>,
    on_code_input: Callback<(String, String)>,
) -> impl IntoView {
    let title = item.title.clone();
    let has_ats = !item.ats.is_empty();
    let has_resume = !item.resume.is_empty();
    let has_message = !item.message.is_empty();
    let ats = StoredValue::new(item.ats);
    let resume = StoredValue::new(item.resume);
    let status_class = item.status_class;
    let status_label = item.status_label;
    let message = StoredValue::new(item.message);
    let needs_code = item.needs_code;
    let needs_input = item.needs_input;
    let needs_bot_check = item.needs_bot_check;
    let questions = StoredValue::new(if item.missing_questions.is_empty() {
        vec!["Unverified ATS question".to_owned()]
    } else {
        item.missing_questions
    });
    let code_label = StoredValue::new(format!("Verification code for {title}"));
    let item_id = StoredValue::new(item.id);
    let submit = StoredValue::new((run_id, item_id.get_value()));
    let manual = StoredValue::new(item.manual_url);
    view! {
        <div class="apply-item-row">
            <div class="vault-item-head">
                <span>{title.clone()}</span>
                <div class="role-meta">
                    <Show when=move || has_ats>
                        <span class="chip">{move || ats.get_value()}</span>
                    </Show>
                    <Show when=move || has_resume>
                        <span class="chip">{move || resume.get_value()}</span>
                    </Show>
                    <span class=status_class>{status_label}</span>
                </div>
            </div>
            <Show when=move || has_message>
                <div class="card-desc">{move || message.get_value()}</div>
            </Show>
            <Show when=move || needs_code>
                <div class="apply-code-row">
                    <input
                        class="search-input apply-code-input"
                        type="text"
                        maxlength="12"
                        placeholder="Verification code"
                        autocomplete="off"
                        spellcheck="false"
                        aria-label=move || code_label.get_value()
                        prop:value=move || {
                            drafts.with(|d| d.get(&item_id.get_value()).cloned().unwrap_or_default())
                        }
                        on:input=move |ev| {
                            on_code_input.run((item_id.get_value(), event_target_value(&ev)));
                        }
                    />
                    {code_button(submit, on_code)}
                </div>
            </Show>
            <Show when=move || needs_input>
                <div class="apply-missing-list">
                    {move || {
                        questions
                            .get_value()
                            .into_iter()
                            .map(|question| {
                                view! {
                                    <div class="apply-missing-item">
                                        <span>{question}</span>
                                    </div>
                                }
                            })
                            .collect_view()
                    }}
                </div>
            </Show>
            <Show when=move || needs_bot_check>
                <div class="inline-actions">
                    <span class="safety-pill-amber">"Human verification required — never bypassed"</span>
                    {manual_link(manual)}
                </div>
            </Show>
        </div>
    }
}

/// Submits a verification code. Built outside `view!` so the pair stays `Fn`.
fn code_button(
    submit: StoredValue<(String, String)>,
    on_code: Callback<(String, String)>,
) -> impl IntoView {
    view! {
        <button
            class="btn btn-primary btn-sm"
            type="button"
            on:click=move |_| on_code.run(submit.get_value())
        >
            "Submit Code & Resume"
        </button>
    }
}

/// Opens the ATS form for a human to finish a bot check. Omitted when empty.
fn manual_link(href: StoredValue<String>) -> impl IntoView {
    view! {
        <Show when=move || !href.with_value(String::is_empty)>
            <a
                class="btn btn-sm"
                href=move || href.get_value()
                target="_blank"
                rel="noopener noreferrer"
            >
                "Open Form Manually"
            </a>
        </Show>
    }
}

#[component]
fn ProfileDrawer(
    draft: RwSignal<ProfileDraft>,
    read_only: RwSignal<bool>,
    busy: RwSignal<bool>,
    on_save: impl Fn(leptos::ev::SubmitEvent) + Copy + 'static,
    on_close: impl Fn(leptos::ev::MouseEvent) + Copy + 'static,
) -> impl IntoView {
    view! {
        <section id="apply-profile-panel" class="answers-create-form" aria-label="Local candidate profile">
            <div class="app-editor-head">
                <h3>"Local Candidate Profile"</h3>
                <span class="safety-pill-amber">"Local disk only — never committed or published"</span>
            </div>
            <form id="apply-profile-form" class="draft-form" novalidate on:submit=on_save>
                <div class="deadlines-form-grid">
                    <ProfileText id="apply-prof-first" label="First Name" value=Signal::derive(move || draft.with(|d| d.first_name.clone())) set=move |v| draft.update(|d| d.first_name = v)/>
                    <ProfileText id="apply-prof-last" label="Last Name" value=Signal::derive(move || draft.with(|d| d.last_name.clone())) set=move |v| draft.update(|d| d.last_name = v)/>
                    <ProfileText id="apply-prof-email" label="Email" value=Signal::derive(move || draft.with(|d| d.email.clone())) set=move |v| draft.update(|d| d.email = v)/>
                    <ProfileText id="apply-prof-phone" label="Phone" value=Signal::derive(move || draft.with(|d| d.phone.clone())) set=move |v| draft.update(|d| d.phone = v)/>
                    <ProfileText id="apply-prof-location" label="Location" value=Signal::derive(move || draft.with(|d| d.location.clone())) set=move |v| draft.update(|d| d.location = v)/>
                    <ProfileText id="apply-prof-start" label="Earliest Start" value=Signal::derive(move || draft.with(|d| d.earliest_start.clone())) set=move |v| draft.update(|d| d.earliest_start = v)/>
                </div>
                <div class="deadlines-form-grid">
                    <ProfileText id="apply-prof-linkedin" label="LinkedIn URL" value=Signal::derive(move || draft.with(|d| d.linkedin.clone())) set=move |v| draft.update(|d| d.linkedin = v)/>
                    <ProfileText id="apply-prof-github" label="GitHub URL" value=Signal::derive(move || draft.with(|d| d.github.clone())) set=move |v| draft.update(|d| d.github = v)/>
                    <ProfileText id="apply-prof-website" label="Website / Portfolio URL" value=Signal::derive(move || draft.with(|d| d.website.clone())) set=move |v| draft.update(|d| d.website = v)/>
                </div>
                <div class="draft-actions">
                    <div class="inline-actions">
                        <label class="swarm-checkbox-label" for="apply-prof-work-auth">
                            <input
                                id="apply-prof-work-auth"
                                type="checkbox"
                                prop:checked=move || draft.with(|d| d.work_authorized)
                                on:change=move |ev| draft.update(|d| d.work_authorized = event_target_checked(&ev))
                            />
                            <span>"Authorized to work in US"</span>
                        </label>
                        <label class="swarm-checkbox-label" for="apply-prof-sponsorship">
                            <input
                                id="apply-prof-sponsorship"
                                type="checkbox"
                                prop:checked=move || draft.with(|d| d.needs_sponsorship)
                                on:change=move |ev| draft.update(|d| d.needs_sponsorship = event_target_checked(&ev))
                            />
                            <span>"Requires visa sponsorship"</span>
                        </label>
                    </div>
                    <div class="inline-actions">
                        <button id="apply-prof-cancel" class="btn btn-sm" type="button" on:click=on_close>
                            "Close"
                        </button>
                        <button
                            id="apply-prof-save"
                            class="btn btn-primary btn-sm"
                            type="submit"
                            disabled=move || read_only.get() || busy.get()
                        >
                            "Save Local Profile"
                        </button>
                    </div>
                </div>
            </form>
        </section>
    }
}

#[component]
fn ProfileText(
    id: &'static str,
    label: &'static str,
    value: Signal<String>,
    set: impl Fn(String) + Copy + 'static,
) -> impl IntoView {
    view! {
        <div class="discover-field">
            <label class="field-label" for=id>{label}</label>
            <input
                id=id
                class="search-input discover-input"
                type="text"
                autocomplete="off"
                prop:value=move || value.get()
                on:input=move |ev| set(event_target_value(&ev))
            />
        </div>
    }
}
