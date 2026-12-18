//! **Ledger**: filtered, sorted and paginated applications with an inline
//! status editor.
//!
//! The view polls `ListApplications` and rebuilds [`Ledger`] from the typed
//! response; `hunt-ledger` owns the filter, sort and page, and this module
//! only renders them. A move from a pre-submission draft to `submitted` stops
//! at an explicit approval and a pre-flight `PolicyCheck`, which surfaces a
//! `RECRUITER_LOCK` or `POLICY_CAP_EXCEEDED` exactly as the server reports it.
//! A static snapshot has nothing to write to, so the editor stays closed.

use std::time::Duration;

use hunt_api::routes::{ListApplications, PolicyCheck, UpdateApplicationStatus};
use hunt_api::{ApplicationStatusUpdate, HuntApiError, HuntClient, TransportKind};
use hunt_domain::{ApplicationStatus, AtsPlatform, RoleTrack};
use hunt_ledger::{Ledger, StatusFilter};
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;

use crate::browser::loopback_client;
use crate::ledger::{
    decide_save, edits_enabled, export_csv, export_json, ledger_page, parse_status_filter,
    policy_block, status_class, status_counts, status_filter_key, status_label,
    unknown_policy_violation, LedgerColumn, LedgerControls, LedgerPage, LedgerRow, SaveBlock,
    SaveDecision, StatusCount, EDITABLE_STATUSES, SORT_COLUMNS,
};

/// Seconds between polls while the Ledger view is visible.
pub const POLL_SECS: u64 = 15;

/// Everything one poll needs: the ledger, and whether this host can be written.
struct LedgerLoad {
    ledger: Ledger,
    /// Static snapshots have no server, so the editor stays closed.
    read_only: bool,
}

async fn load_ledger() -> Result<LedgerLoad, HuntApiError> {
    let client = loopback_client();
    let file = client.call(&ListApplications).await?;
    let ledger = Ledger::from_tracker_file(file).map_err(|err| HuntApiError::Decode {
        what: "list_applications",
        message: err.to_string(),
    })?;
    Ok(LedgerLoad {
        ledger,
        read_only: client.transport() == TransportKind::StaticSnapshot,
    })
}

/// Why a save stopped before it reached the server.
enum SaveStop {
    /// The operator has not confirmed a draft-to-submitted move.
    NeedsApproval,
    /// The lifecycle does not allow the move.
    Illegal {
        from: ApplicationStatus,
        to: ApplicationStatus,
    },
    /// The policy check refused the submission.
    Policy(String),
}

/// Applies one editor save: the approval gate first, then the policy check,
/// then the status write. Nothing is written when either gate refuses.
async fn save_edit(
    row: &LedgerRow,
    next: ApplicationStatus,
    notes: String,
    approved: bool,
) -> Result<(), SaveStop> {
    match decide_save(row.status, next, approved) {
        Err(SaveBlock::NeedsApproval) => return Err(SaveStop::NeedsApproval),
        Err(SaveBlock::IllegalTransition { from, to }) => {
            return Err(SaveStop::Illegal { from, to })
        }
        Ok(SaveDecision::Save | SaveDecision::Submit { .. }) => {}
    }
    let client = loopback_client();
    if next == ApplicationStatus::Submitted && row.status.is_pre_submission() {
        let check = client
            .call(&PolicyCheck {
                company: row.company_slug.clone(),
                opportunity: row.id.clone(),
            })
            .await
            .map_err(|err| SaveStop::Policy(format!("The policy check failed: {err}")))?;
        let violation = check.violation.as_deref();
        if let Some(block) = policy_block(check.allowed, violation) {
            return Err(SaveStop::Policy(block.message().to_owned()));
        }
        if let Some(other) = unknown_policy_violation(check.allowed, violation) {
            return Err(SaveStop::Policy(format!(
                "The policy check refused this submission: {other}"
            )));
        }
    }
    client
        .call(&UpdateApplicationStatus {
            id: row.id.clone(),
            body: ApplicationStatusUpdate {
                status: next.as_tracker_str().to_owned(),
                notes: Some(notes),
                applied_date: None,
            },
        })
        .await
        .map_err(|err| match err {
            HuntApiError::ReadOnlySnapshot { .. } => SaveStop::Policy(
                "This snapshot is read-only, so the change was not saved.".to_owned(),
            ),
            other => SaveStop::Policy(format!("The change was not saved: {other}")),
        })?;
    Ok(())
}

/// Starts a download of `contents` under `filename`. A browser without a
/// document simply does nothing; the export text itself is pure.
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

fn today_stamp() -> String {
    js_sys::Date::new_0()
        .to_iso_string()
        .as_string()
        .unwrap_or_default()
        .chars()
        .take(10)
        .collect()
}

#[component]
pub fn LedgerView(#[prop(into)] active: Signal<bool>) -> impl IntoView {
    let ledger = RwSignal::new(None::<Ledger>);
    let read_only = RwSignal::new(false);
    let controls = RwSignal::new(LedgerControls::default());
    let load_error = RwSignal::new(None::<String>);
    let editing = RwSignal::new(None::<LedgerRow>);
    let editor_status = RwSignal::new(ApplicationStatus::Queued);
    let editor_notes = RwSignal::new(String::new());
    let approved = RwSignal::new(false);
    let policy_error = RwSignal::new(None::<String>);
    let save_notice = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let tick = RwSignal::new(0_u64);
    let in_flight = StoredValue::new(false);

    Effect::new(move || {
        tick.track();
        if !active.get() || in_flight.get_value() {
            return;
        }
        in_flight.set_value(true);
        spawn_local(async move {
            let result = load_ledger().await;
            in_flight.set_value(false);
            match result {
                Ok(next) => {
                    ledger.set(Some(next.ledger));
                    read_only.set(next.read_only);
                    load_error.set(None);
                    if next.read_only {
                        editing.set(None);
                    }
                }
                // Keep the last good ledger on screen and say it is stale.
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

    let page = Memo::new(move |_| {
        ledger.with(|loaded| loaded.as_ref().map(|l| ledger_page(l, &controls.get())))
    });
    let counts = Memo::new(move |_| ledger.with(|loaded| loaded.as_ref().map(status_counts)));
    let can_edit = Memo::new(move |_| edits_enabled(read_only.get()));
    let loaded = move || ledger.with(Option::is_some);

    let refresh = move || tick.update(|n| *n += 1);

    let open_editor = Callback::new(move |row: LedgerRow| {
        if !can_edit.get_untracked() {
            return;
        }
        editor_status.set(row.status);
        editor_notes.set(row.notes.clone());
        approved.set(false);
        policy_error.set(None);
        editing.set(Some(row));
    });

    let close_editor = Callback::new(move |()| {
        editing.set(None);
        approved.set(false);
        policy_error.set(None);
    });

    let on_save = move |event: SubmitEvent| {
        event.prevent_default();
        let Some(row) = editing.get_untracked() else {
            return;
        };
        if saving.get_untracked() || !can_edit.get_untracked() {
            return;
        }
        let next = editor_status.get_untracked();
        let notes = editor_notes.get_untracked();
        let is_approved = approved.get_untracked();
        saving.set(true);
        policy_error.set(None);
        spawn_local(async move {
            let result = save_edit(&row, next, notes, is_approved).await;
            saving.set(false);
            match result {
                Ok(()) => {
                    editing.set(None);
                    approved.set(false);
                    save_notice.set(Some(format!(
                        "Updated {} — {} to {}.",
                        row.company,
                        row.role,
                        status_label(next)
                    )));
                    refresh();
                }
                Err(SaveStop::NeedsApproval) => policy_error.set(Some(
                    "Submitting sends this application to the employer. Confirm it below before saving.".to_owned(),
                )),
                Err(SaveStop::Illegal { from, to }) => policy_error.set(Some(format!(
                    "Cannot move {} to {}.",
                    status_label(from),
                    status_label(to)
                ))),
                Err(SaveStop::Policy(message)) => policy_error.set(Some(message)),
            }
        });
    };

    let export_csv_click = move |_| {
        let Some(file) = ledger.with_untracked(|loaded| {
            loaded
                .as_ref()
                .map(|l| export_csv(l, &controls.get_untracked()))
        }) else {
            return;
        };
        download(
            &format!("huntos-applications-{}.csv", today_stamp()),
            "text/csv",
            &file,
        );
    };
    let export_json_click = move |_| {
        let Some(file) = ledger.with_untracked(|loaded| {
            loaded
                .as_ref()
                .map(|l| export_json(l, &controls.get_untracked()))
        }) else {
            return;
        };
        download(
            &format!("huntos-applications-{}.json", today_stamp()),
            "application/json",
            &file,
        );
    };

    view! {
        <div class="ledger-card" data-testid="ledger-view">
            <div class="card-head">
                <p class="card-desc tabular">
                    {move || match page.get() {
                        Some(page) => page.subtitle(),
                        None => "Loading the application ledger…".to_owned(),
                    }}
                </p>
                <div class="inline-actions">
                    <Show when=move || page.get().is_some_and(|p| p.has_filters)>
                        <button
                            class="btn btn-ghost"
                            type="button"
                            on:click=move |_| controls.update(LedgerControls::clear_filters)
                        >
                            "Reset Filters"
                        </button>
                    </Show>
                    <button class="btn btn-sm" type="button" on:click=export_csv_click disabled=move || !loaded()>
                        "Export Filtered CSV"
                    </button>
                    <button class="btn btn-sm" type="button" on:click=export_json_click disabled=move || !loaded()>
                        "Export Filtered JSON"
                    </button>
                </div>
            </div>

            <Show when=move || load_error.get().is_some()>
                <div class="banner" role="alert">
                    {move || {
                        let stale = if loaded() { " Showing the last good data." } else { "" };
                        format!("Could not load the ledger: {}.{stale}", load_error.get().unwrap_or_default())
                    }}
                </div>
            </Show>
            <Show when=move || read_only.get()>
                <div class="banner" role="status">
                    "This snapshot is read-only. Filters and exports work; status changes need a live host."
                </div>
            </Show>
            <Show when=move || save_notice.get().is_some()>
                <div class="vault-feedback" role="status">
                    {move || save_notice.get().unwrap_or_default()}
                </div>
            </Show>

            <div class="controls-row">
                <input
                    class="search-input"
                    type="search"
                    placeholder="Search company, role, req ID, location, resume, notes…"
                    autocomplete="off"
                    spellcheck="false"
                    prop:value=move || controls.with(|c| c.search.clone())
                    on:input=move |ev| {
                        controls.update(|c| c.set_search(event_target_value(&ev)));
                    }
                />
                <div class="select-row">
                    <TrackSelect page=page controls=controls/>
                    <AtsSelect page=page controls=controls/>
                    <CompanySelect page=page controls=controls/>
                </div>
            </div>

            <StatusPills counts=counts controls=controls/>

            <Show when=move || editing.with(Option::is_some) && can_edit.get()>
                <EditorPanel
                    row=editing
                    status=editor_status
                    notes=editor_notes
                    approved=approved
                    error=policy_error
                    saving=saving
                    on_save=on_save
                    on_cancel=close_editor
                />
            </Show>

            <div class="table-wrap">
                <table>
                    <thead>
                        <tr>
                            {SORT_COLUMNS
                                .into_iter()
                                .map(|column| {
                                    view! { <SortHeader column=column controls=controls/> }
                                })
                                .collect_view()}
                            <th class="col-link">"Link"</th>
                            <Show when=move || can_edit.get()>
                                <th class="col-plain col-action">"Edit"</th>
                            </Show>
                        </tr>
                    </thead>
                    <tbody>
                        {move || match page.get() {
                            None => view! {
                                <tr><td class="empty-cell" colspan="10">"Loading application ledger…"</td></tr>
                            }.into_any(),
                            Some(page) if page.rows.is_empty() => view! {
                                <tr><td class="empty-cell" colspan="10">"No matching applications."</td></tr>
                            }.into_any(),
                            Some(page) => view! {
                                <For
                                    each=move || page.rows.clone()
                                    key=|row| row.id.clone()
                                    let:row
                                >
                                    <LedgerTableRow
                                        row=row
                                        editing_id=Signal::derive(move || editing.with(|e| e.as_ref().map(|r| r.id.clone())))
                                        can_edit=can_edit
                                        on_company=Callback::new(move |company: String| {
                                            controls.update(|c| c.toggle_company(&company));
                                        })
                                        on_edit=open_editor
                                    />
                                </For>
                            }.into_any(),
                        }}
                    </tbody>
                </table>
            </div>

            <LedgerFooter page=page controls=controls/>
        </div>
    }
}

#[component]
fn StatusPills(
    counts: Memo<Option<Vec<StatusCount>>>,
    controls: RwSignal<LedgerControls>,
) -> impl IntoView {
    let total = Memo::new(move |_| {
        counts.with(|c| {
            c.as_ref()
                .map(|rows| rows.iter().map(|r| r.count).sum::<usize>())
        })
    });
    view! {
        <div class="status-pills" role="tablist" aria-label="Filter by status">
            <Show when=move || total.get().is_some()>
                <Pill
                    label="All"
                    count=Signal::derive(move || total.get().unwrap_or(0))
                    active=Signal::derive(move || controls.with(|c| c.status == StatusFilter::All))
                    on_click=Callback::new(move |()| controls.update(|c| c.set_status(StatusFilter::All)))
                />
                <Pill
                    label="Ready/Action"
                    count=Signal::derive(move || {
                        counts.with(|rows| {
                            rows.as_ref()
                                .map(|rows| {
                                    rows.iter()
                                        .filter(|row| StatusFilter::ActionGroup.matches(row.status))
                                        .map(|row| row.count)
                                        .sum()
                                })
                                .unwrap_or(0)
                        })
                    })
                    active=Signal::derive(move || controls.with(|c| c.status == StatusFilter::ActionGroup))
                    on_click=Callback::new(move |()| controls.update(|c| c.set_status(StatusFilter::ActionGroup)))
                />
                <For
                    each=move || counts.get().unwrap_or_default()
                    key=|row| status_filter_key(StatusFilter::Only(row.status))
                    let:row
                >
                    <Pill
                        label=status_label(row.status)
                        count=Signal::derive(move || row.count)
                        active=Signal::derive(move || {
                            controls.with(|c| c.status == StatusFilter::Only(row.status))
                        })
                        on_click=Callback::new(move |()| {
                            controls.update(|c| c.set_status(StatusFilter::Only(row.status)));
                        })
                    />
                </For>
            </Show>
        </div>
    }
}

#[component]
fn Pill(
    label: &'static str,
    count: Signal<usize>,
    active: Signal<bool>,
    on_click: Callback<()>,
) -> impl IntoView {
    view! {
        <button
            class="status-pill-btn"
            class:is-active=move || active.get()
            type="button"
            role="tab"
            aria-selected=move || if active.get() { "true" } else { "false" }
            on:click=move |_| on_click.run(())
        >
            {label} " " <span class="tabular">{move || count.get().to_string()}</span>
        </button>
    }
}

#[component]
fn TrackSelect(
    page: Memo<Option<LedgerPage>>,
    controls: RwSignal<LedgerControls>,
) -> impl IntoView {
    view! {
        <select
            aria-label="Filter by track"
            prop:value=move || controls.with(|c| c.track.map(RoleTrack::as_str).unwrap_or("").to_owned())
            on:change=move |ev| {
                let value = event_target_value(&ev);
                let track = if value.is_empty() { None } else { RoleTrack::parse(&value).ok() };
                controls.update(|c| c.set_track(track));
            }
        >
            <option value="">"All Tracks"</option>
            {move || {
                page.with(|page| {
                    page.as_ref()
                        .map(|page| {
                            page.options
                                .tracks
                                .iter()
                                .map(|track| view! { <option value=track.clone()>{track.clone()}</option> })
                                .collect_view()
                        })
                        .unwrap_or_default()
                })
            }}
        </select>
    }
}

#[component]
fn AtsSelect(page: Memo<Option<LedgerPage>>, controls: RwSignal<LedgerControls>) -> impl IntoView {
    view! {
        <select
            aria-label="Filter by ATS"
            prop:value=move || controls.with(|c| c.ats.map(AtsPlatform::as_str).unwrap_or("").to_owned())
            on:change=move |ev| {
                let value = event_target_value(&ev);
                let ats = if value.is_empty() { None } else { AtsPlatform::parse(&value).ok() };
                controls.update(|c| c.set_ats(ats));
            }
        >
            <option value="">"All ATS"</option>
            {move || {
                page.with(|page| {
                    page.as_ref()
                        .map(|page| {
                            page.options
                                .ats
                                .iter()
                                .map(|ats| view! { <option value=ats.clone()>{ats.clone()}</option> })
                                .collect_view()
                        })
                        .unwrap_or_default()
                })
            }}
        </select>
    }
}

#[component]
fn CompanySelect(
    page: Memo<Option<LedgerPage>>,
    controls: RwSignal<LedgerControls>,
) -> impl IntoView {
    view! {
        <select
            aria-label="Filter by company"
            prop:value=move || controls.with(|c| c.company.clone().unwrap_or_default())
            on:change=move |ev| {
                let value = event_target_value(&ev);
                let company = if value.is_empty() { None } else { Some(value) };
                controls.update(|c| {
                    c.company = company;
                    c.page = 1;
                });
            }
        >
            <option value="">"All Companies"</option>
            {move || {
                page.with(|page| {
                    page.as_ref()
                        .map(|page| {
                            page.options
                                .companies
                                .iter()
                                .map(|company| view! { <option value=company.clone()>{company.clone()}</option> })
                                .collect_view()
                        })
                        .unwrap_or_default()
                })
            }}
        </select>
    }
}

#[component]
fn SortHeader(column: LedgerColumn, controls: RwSignal<LedgerControls>) -> impl IntoView {
    view! {
        <th class:is-sorted=move || controls.with(|c| c.sort_indicator(column).is_some())>
            <button class="th-btn" type="button" on:click=move |_| controls.update(|c| c.toggle_sort(column))>
                {column.label()}
                " "
                <span class="sort-ind">{move || controls.with(|c| c.sort_indicator(column).unwrap_or(""))}</span>
            </button>
        </th>
    }
}

#[component]
fn LedgerTableRow(
    row: LedgerRow,
    editing_id: Signal<Option<String>>,
    can_edit: Memo<bool>,
    on_company: Callback<String>,
    on_edit: Callback<LedgerRow>,
) -> impl IntoView {
    let id = row.id.clone();
    let company = StoredValue::new(row.company.clone());
    let company_label = display_or_dash(&row.company);
    let role = display_or_dash(&row.role);
    let track = display_or_dash(&row.track);
    let ats = display_or_dash(&row.ats);
    let location = display_or_dash(&row.location);
    let applied = display_or_dash(&row.applied_date);
    let remote = row.remote;
    let resume = StoredValue::new(row.resume.clone());
    let resume_short = StoredValue::new(row.resume_short.clone());
    let editing_row = StoredValue::new(row.clone());
    let status_slug = status_class(row.status);
    let status_text = status_label(row.status);
    let link = StoredValue::new(row.url.clone());
    view! {
        <tr class:is-editing=move || editing_id.with(|current| current.as_deref() == Some(id.as_str()))>
            <td class="tabular col-date">{applied}</td>
            <td>
                <button
                    class="company-btn"
                    type="button"
                    on:click=move |_| on_company.run(company.get_value())
                >
                    {company_label}
                </button>
            </td>
            <td>
                <div>{role}</div>
                <RoleMeta row=row/>
            </td>
            <td>{track}</td>
            <td class="col-ats"><span class="chip">{ats}</span></td>
            <td>
                <div>{location}</div>
                <Show when=move || remote>
                    <span class="remote-badge">"Remote"</span>
                </Show>
            </td>
            <td class="col-resume">
                <Show
                    when=move || !resume_short.with_value(|value| value.is_empty())
                    fallback=|| view! { <span>"—"</span> }
                >
                    <span class="chip" title=move || resume.get_value()>
                        {resume_short.with_value(|value| truncate(value, 20))}
                    </span>
                </Show>
            </td>
            <td>
                <span class=format!("status-badge status-{status_slug}")>{status_text}</span>
            </td>
            <td class="col-link">
                <Show
                    when=move || !link.with_value(String::is_empty)
                    fallback=|| view! { <span>"—"</span> }
                >
                    <a
                        class="link-a"
                        href=move || link.get_value()
                        target="_blank"
                        rel="noopener noreferrer"
                    >
                        "Open"
                    </a>
                </Show>
            </td>
            <Show when=move || can_edit.get()>
                <td class="col-action">
                    {edit_button(editing_row, on_edit)}
                </td>
            </Show>
        </tr>
    }
}

#[component]
fn RoleMeta(row: LedgerRow) -> impl IntoView {
    let has_req = !row.req_id.is_empty();
    let has_comp = !row.compensation.is_empty();
    let has_ats = !row.ats.is_empty();
    let has_resume = !row.resume_short.is_empty();
    let has_notes = row.has_notes;
    let show = has_req || has_comp || has_ats || has_resume || has_notes;
    let req_id = StoredValue::new(row.req_id);
    let compensation = StoredValue::new(row.compensation);
    let ats = StoredValue::new(row.ats);
    let resume = StoredValue::new(row.resume);
    let resume_short = StoredValue::new(truncate(&row.resume_short, 18));
    let notes = StoredValue::new(row.notes);
    view! {
        <Show when=move || show>
            <div class="role-meta">
                <Show when=move || has_req>
                    <span class="chip">{move || req_id.get_value()}</span>
                </Show>
                <Show when=move || has_comp>
                    <span class="chip">{move || compensation.get_value()}</span>
                </Show>
                <Show when=move || has_ats>
                    <span class="chip ledger-inline-chip">{move || ats.get_value()}</span>
                </Show>
                <Show when=move || has_resume>
                    <span class="chip ledger-inline-chip" title=move || resume.get_value()>
                        {move || resume_short.get_value()}
                    </span>
                </Show>
                <Show when=move || has_notes>
                    <span class="chip" title=move || notes.get_value()>"Notes"</span>
                </Show>
            </div>
        </Show>
    }
}

/// The Edit button for one row.
///
/// Built outside the row's `view!` so the click handler can own its copy of
/// the row. A handler written inline is typed as `Fn`, and moving the row
/// inside it makes that closure `FnOnce`.
fn edit_button(row: StoredValue<LedgerRow>, on_edit: Callback<LedgerRow>) -> impl IntoView {
    view! {
        <button class="btn btn-sm" type="button" on:click=move |_| on_edit.run(row.get_value())>
            "Edit"
        </button>
    }
}

#[component]
fn EditorPanel(
    row: RwSignal<Option<LedgerRow>>,
    status: RwSignal<ApplicationStatus>,
    notes: RwSignal<String>,
    approved: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    saving: RwSignal<bool>,
    on_save: impl Fn(SubmitEvent) + 'static + Copy,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let current = Memo::new(move |_| row.get());
    let needs_approval = Memo::new(move |_| {
        current.with(|row| {
            row.as_ref().is_some_and(|row| {
                row.status.is_pre_submission() && status.get() == ApplicationStatus::Submitted
            })
        })
    });
    view! {
        <section class="app-editor-panel" aria-label="Edit application status and notes">
            <div class="app-editor-head">
                <div class="app-editor-title">
                    <h3>"Edit Application"</h3>
                    <span class="chip">{move || current.with(|r| r.as_ref().map(|r| r.company.clone()).unwrap_or_default())}</span>
                    <span class="app-edit-role">{move || current.with(|r| r.as_ref().map(|r| r.role.clone()).unwrap_or_default())}</span>
                    <Show when=move || current.with(|r| r.as_ref().is_some_and(|r| !r.req_id.is_empty()))>
                        <span class="chip">{move || current.with(|r| r.as_ref().map(|r| r.req_id.clone()).unwrap_or_default())}</span>
                    </Show>
                </div>
                <span class="safety-pill-amber">"Zero-PII Enforced"</span>
            </div>
            <form class="app-edit-form" on:submit=on_save>
                <div class="app-edit-grid">
                    <div class="discover-field">
                        <label class="field-label">"Status"</label>
                        <select
                            class="discover-select"
                            aria-label="Application status"
                            prop:value=move || status.with(|s| s.as_tracker_str().to_owned())
                            on:change=move |ev| {
                                if let Some(next) = parse_status_filter(&event_target_value(&ev))
                                    .and_then(|filter| match filter {
                                        StatusFilter::Only(status) => Some(status),
                                        _ => None,
                                    })
                                {
                                    status.set(next);
                                    approved.set(false);
                                }
                            }
                        >
                            {EDITABLE_STATUSES
                                .into_iter()
                                .map(|option| {
                                    let value = option.as_tracker_str();
                                    view! { <option value=value>{status_label(option)}</option> }
                                })
                                .collect_view()}
                        </select>
                    </div>
                    <div class="discover-field">
                        <label class="field-label">"Notes"</label>
                        <textarea
                            class="draft-textarea app-edit-textarea"
                            rows="3"
                            placeholder="Track interview stage, recruiter handoff, or next action…"
                            prop:value=move || notes.get()
                            on:input=move |ev| notes.set(event_target_value(&ev))
                        ></textarea>
                    </div>
                </div>
                <Show when=move || needs_approval.get()>
                    <label class="field-label">
                        <input
                            type="checkbox"
                            prop:checked=move || approved.get()
                            on:change=move |ev| {
                                approved.set(event_target_checked(&ev));
                            }
                        />
                        " I confirm this submits the application to the employer."
                    </label>
                </Show>
                <Show when=move || error.get().is_some()>
                    <div class="banner" role="alert">{move || error.get().unwrap_or_default()}</div>
                </Show>
                <div class="draft-actions">
                    <span class="card-desc">
                        "Zero-PII enforced — no personal emails or phones. A submission stops until you confirm it, and a recruiter lock or rolling cap stops it outright."
                    </span>
                    <div class="inline-actions">
                        <button class="btn" type="button" on:click=move |_| on_cancel.run(())>"Cancel"</button>
                        <button class="btn btn-primary" type="submit" disabled=move || saving.get()>
                            {move || if saving.get() { "Saving…" } else { "Save Changes" }}
                        </button>
                    </div>
                </div>
            </form>
        </section>
    }
}

#[component]
fn LedgerFooter(
    page: Memo<Option<LedgerPage>>,
    controls: RwSignal<LedgerControls>,
) -> impl IntoView {
    view! {
        <div class="ledger-footer">
            <span class="footer-meta tabular">
                {move || page.with(|p| p.as_ref().map(LedgerPage::summary).unwrap_or_else(|| "—".to_owned()))}
            </span>
            <div class="inline-actions">
                <button
                    class="btn btn-sm"
                    type="button"
                    disabled=move || {
                        controls.with(|c| c.show_all)
                            || page.with(|p| p.as_ref().is_none_or(|p| p.page <= 1))
                    }
                    on:click=move |_| controls.update(|c| c.set_page(c.page.saturating_sub(1)))
                >
                    "Prev"
                </button>
                <span class="footer-meta tabular">
                    {move || {
                        page.with(|p| {
                            p.as_ref()
                                .map(|p| p.page_label(controls.with(|c| c.show_all)))
                                .unwrap_or_else(|| "Page 1 / 1".to_owned())
                        })
                    }}
                </span>
                <button
                    class="btn btn-sm"
                    type="button"
                    disabled=move || {
                        controls.with(|c| c.show_all)
                            || page.with(|p| p.as_ref().is_none_or(|p| p.page >= p.total_pages))
                    }
                    on:click=move |_| controls.update(|c| c.set_page(c.page + 1))
                >
                    "Next"
                </button>
                <button
                    class="btn btn-sm"
                    type="button"
                    on:click=move |_| controls.update(|c| {
                        c.show_all = !c.show_all;
                        c.page = 1;
                    })
                >
                    {move || {
                        if controls.with(|c| c.show_all) {
                            "Paginate".to_owned()
                        } else {
                            let matched = page.with(|p| p.as_ref().map(|p| p.matched).unwrap_or(0));
                            format!("Show All ({matched})")
                        }
                    }}
                </button>
            </div>
        </div>
    }
}

fn display_or_dash(value: &str) -> String {
    if value.trim().is_empty() {
        "—".to_owned()
    } else {
        value.to_owned()
    }
}

fn truncate(value: &str, limit: usize) -> String {
    let mut out = String::new();
    for (index, ch) in value.chars().enumerate() {
        if index >= limit {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}
