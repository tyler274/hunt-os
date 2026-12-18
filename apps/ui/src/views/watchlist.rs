//! Watchlist tab.
//!
//! Companies the operator watches, the postings scans find, and the actions
//! that change either one. Reads and writes go through [`hunt_api::routes`];
//! what is on screen comes from [`crate::watchlist`]. A static snapshot shows
//! the companies and postings without their private notes and with every
//! mutation disabled. A scan that hits a login, MFA, CAPTCHA, or anti-bot
//! challenge names the block and stops.

use std::time::Duration;

use hunt_api::routes::{
    CreateWatchedCompany, DeleteWatchedCompany, DismissDiscoveredPosting, EmptyBody, GetWatchlist,
    PolicyCheck, QueueDiscoveredPosting, ScanWatchedCompany, ScanWatchlist, SyncWatchlistFromApps,
    UpdateWatchedCompany,
};
use hunt_api::{
    DiscoveredPosting, HuntApiError, HuntClient, NewWatchedCompany, ScanCompanyResponse,
    ScanWatchlistRequest, ScanWatchlistResponse, TransportKind, WatchedCompany,
    WatchedCompanyPatch, WatchlistResponse, WatchlistSummary,
};
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;

use crate::browser::loopback_client;
use crate::watchlist::{
    company_row, policy_subjects, scan_verdict, visible_companies, visible_postings, AtsFilter,
    CompanyFilter, CompanyRow, PostingFilter, PostingHold, PostingRow, ScanVerdict,
};

const POLL_INTERVAL: Duration = Duration::from_secs(30);
const SNAPSHOT_NOTICE: &str =
    "Showing the published watchlist. Company notes stay on this machine, and scanning, \
     syncing, and edits need the local host.";

/// The watchlist tab. `active` is true while its panel is the selected one.
#[component]
pub fn WatchlistView(active: Signal<bool>) -> impl IntoView {
    let response = RwSignal::new(None::<WatchlistResponse>);
    let read_only = RwSignal::new(false);
    let load_error = RwSignal::new(None::<String>);
    let feedback = RwSignal::new(None::<(String, bool)>);
    let busy = RwSignal::new(false);
    let company_filter = RwSignal::new(CompanyFilter::All);
    let posting_filter = RwSignal::new(PostingFilter::New);
    let company_query = RwSignal::new(String::new());
    let posting_query = RwSignal::new(String::new());
    let creating = RwSignal::new(false);
    let confirming_id = RwSignal::new(None::<String>);
    // Companies a scan found a new posting at, so their policy can be checked.
    let holds = RwSignal::new(Vec::<(String, PostingHold)>::new());

    let loaded = move || response.get().is_some();

    let refresh = move || {
        spawn_local(async move {
            let client = loopback_client();
            // A published snapshot has no watchlist export, and a missing host
            // cannot be written. Either way the tab stays read-only instead of
            // showing a load error.
            if client.transport() == TransportKind::StaticSnapshot {
                read_only.set(true);
                load_error.set(None);
                return;
            }
            match client.call(&GetWatchlist).await {
                Ok(body) => {
                    read_only.set(body.mode == "snapshot");
                    response.set(Some(body));
                    load_error.set(None);
                }
                Err(HuntApiError::ReadOnlySnapshot { .. }) => {
                    read_only.set(true);
                    load_error.set(None);
                }
                Err(HuntApiError::Transport(_)) | Err(HuntApiError::Http { status: 0, .. }) => {
                    read_only.set(true);
                    load_error.set(None);
                }
                Err(error) => load_error.set(Some(error.to_string())),
            }
        });
    };

    Effect::new(move |_| {
        if active.get() {
            refresh();
        }
    });

    Effect::new(move |_| {
        if !active.get() {
            return;
        }
        let Some(handle) = set_interval_with_handle(move || refresh(), POLL_INTERVAL).ok() else {
            return;
        };
        on_cleanup(move || handle.clear());
    });

    // Re-check policy for companies that gained a new posting. A lock or a
    // rolling cap lists the posting but keeps it out of the apply queue.
    Effect::new(move |_| {
        let Some(body) = response.get() else {
            return;
        };
        if read_only.get_untracked() {
            holds.set(Vec::new());
            return;
        }
        let pending: Vec<(String, String, String)> =
            policy_subjects(&body.companies, &body.postings)
                .into_iter()
                .filter(|subject| {
                    !holds
                        .get_untracked()
                        .iter()
                        .any(|(id, _)| id == &subject.company_id)
                })
                .map(|subject| (subject.company_id, subject.company, subject.opportunity))
                .collect();
        if pending.is_empty() {
            return;
        }
        spawn_local(async move {
            let mut found = Vec::new();
            for (id, company, opportunity) in pending {
                // The route parses a company slug and an opportunity id. The
                // posting's own id stands in for the application it would become.
                let check = PolicyCheck {
                    company,
                    opportunity,
                };
                if let Ok(verdict) = loopback_client().call(&check).await {
                    if let Some(hold) = PostingHold::from_violation(verdict.violation.as_deref()) {
                        found.push((id, hold));
                    }
                }
            }
            if !found.is_empty() {
                holds.update(|holds| holds.extend(found));
            }
        });
    });

    let companies = Memo::new(move |_| {
        let read_only = read_only.get();
        response.with(|body| {
            let Some(body) = body else {
                return Vec::new();
            };
            visible_companies(&body.companies, company_filter.get(), &company_query.get())
                .into_iter()
                .map(|company| company_row(company, read_only))
                .collect()
        })
    });

    let postings = Memo::new(move |_| {
        response.with(|body| {
            let Some(body) = body else {
                return Vec::new();
            };
            visible_postings(
                &body.postings,
                posting_filter.get(),
                &posting_query.get(),
                &holds.get(),
            )
        })
    });

    let apply_response = move |body: WatchlistResponse| {
        read_only.set(body.mode == "snapshot");
        response.set(Some(body));
    };

    let add_company = move |event: SubmitEvent| {
        event.prevent_default();
        if read_only.get_untracked() || busy.get_untracked() {
            return;
        }
        let form = match event
            .target()
            .and_then(|target| target.dyn_ref::<web_sys::HtmlFormElement>().cloned())
        {
            Some(form) => form,
            None => return,
        };
        let value = |name: &str| form_value(&form, name);
        let name = value("name");
        if name.trim().is_empty() {
            feedback.set(Some(("A company needs a name.".to_owned(), true)));
            return;
        }
        let request = NewWatchedCompany {
            name,
            ats: blank_to_none(value("ats")),
            priority: Some(value("priority")),
            watch_enabled: Some(form_checked(&form, "watch_enabled")),
            board_token: blank_to_none(value("board_token")),
            careers_url: blank_to_none(value("careers_url")),
            keyword_filter: blank_to_none(value("keyword_filter")),
            notes: blank_to_none(value("notes")),
        };
        busy.set(true);
        spawn_local(async move {
            match loopback_client().call(&CreateWatchedCompany(request)).await {
                Ok(_) => {
                    creating.set(false);
                    feedback.set(Some(("Company added.".to_owned(), false)));
                    refresh();
                }
                Err(error) => feedback.set(Some((error.to_string(), true))),
            }
            busy.set(false);
        });
    };

    let set_priority = move |(id, priority): (String, String)| {
        if read_only.get_untracked() {
            return;
        }
        patch(
            id,
            WatchedCompanyPatch {
                priority: Some(priority),
                ..WatchedCompanyPatch::default()
            },
            feedback,
            refresh,
        );
    };

    let set_enabled = move |(id, enabled): (String, bool)| {
        if read_only.get_untracked() {
            return;
        }
        patch(
            id,
            WatchedCompanyPatch {
                watch_enabled: Some(enabled),
                ..WatchedCompanyPatch::default()
            },
            feedback,
            refresh,
        );
    };

    let remove_company = move |id: String| {
        if read_only.get_untracked() || busy.get_untracked() {
            return;
        }
        confirming_id.set(None);
        busy.set(true);
        spawn_local(async move {
            match loopback_client().call(&DeleteWatchedCompany { id }).await {
                Ok(_) => {
                    feedback.set(Some(("Company removed.".to_owned(), false)));
                    refresh();
                }
                Err(error) => feedback.set(Some((error.to_string(), true))),
            }
            busy.set(false);
        });
    };

    let scan_one = move |row: CompanyRow| {
        if read_only.get_untracked() || busy.get_untracked() {
            return;
        }
        let id = row.id.clone();
        let name = row.name.clone();
        busy.set(true);
        spawn_local(async move {
            match loopback_client().call(&ScanWatchedCompany { id }).await {
                Ok(body) => {
                    let verdict =
                        scan_verdict(&name, &body.status, &body.reason(), &body.error_text());
                    if let ScanVerdict::Blocked(blocked) = &verdict {
                        feedback.set(Some((blocked.message(), true)));
                    } else {
                        feedback.set(Some((scan_line(&name, &verdict), false)));
                    }
                    if !matches!(verdict, ScanVerdict::Blocked(_)) {
                        if let Some(body) = watchlist_from_scan(&body) {
                            apply_response(body);
                        } else {
                            refresh();
                        }
                    }
                }
                Err(error) => feedback.set(Some((error.to_string(), true))),
            }
            busy.set(false);
        });
    };

    let scan_all = move |_| {
        if read_only.get_untracked() || busy.get_untracked() {
            return;
        }
        busy.set(true);
        spawn_local(async move {
            match loopback_client()
                .call(&ScanWatchlist(ScanWatchlistRequest { limit: None }))
                .await
            {
                Ok(body) => {
                    if let Some(blocked) = body.blocked() {
                        // A challenge stops the batch. Leave the list as it was
                        // so the remaining companies are not treated as scanned.
                        feedback.set(Some((blocked.message(), true)));
                    } else {
                        feedback.set(Some((
                            format!(
                                "Scanned {} companies, {} new postings.",
                                body.scanned, body.newly_discovered
                            ),
                            false,
                        )));
                        if let Some(watchlist) = watchlist_from_batch(&body) {
                            apply_response(watchlist);
                        } else {
                            refresh();
                        }
                    }
                }
                Err(error) => feedback.set(Some((error.to_string(), true))),
            }
            busy.set(false);
        });
    };

    let sync = move |_| {
        if read_only.get_untracked() || busy.get_untracked() {
            return;
        }
        busy.set(true);
        spawn_local(async move {
            match loopback_client()
                .call(&SyncWatchlistFromApps(EmptyBody {}))
                .await
            {
                Ok(body) => {
                    feedback.set(Some((
                        format!(
                            "Synced {} companies from applications.",
                            body.report.companies_synced
                        ),
                        false,
                    )));
                    apply_response(WatchlistResponse {
                        companies: body.companies,
                        postings: body.postings,
                        summary: body.summary,
                        auto_synced: Some(body.report),
                        mode: body.mode,
                    });
                }
                Err(error) => feedback.set(Some((error.to_string(), true))),
            }
            busy.set(false);
        });
    };

    let queue_posting = move |row: PostingRow| {
        if read_only.get_untracked() || busy.get_untracked() || !row.queueable {
            return;
        }
        let id = row.id.clone();
        busy.set(true);
        spawn_local(async move {
            match loopback_client().call(&QueueDiscoveredPosting { id }).await {
                Ok(_) => {
                    feedback.set(Some(("Posting queued to apply.".to_owned(), false)));
                    refresh();
                }
                Err(error) => feedback.set(Some((error.to_string(), true))),
            }
            busy.set(false);
        });
    };

    let dismiss_posting = move |id: String| {
        if read_only.get_untracked() || busy.get_untracked() {
            return;
        }
        busy.set(true);
        spawn_local(async move {
            match loopback_client()
                .call(&DismissDiscoveredPosting { id })
                .await
            {
                Ok(_) => {
                    feedback.set(Some(("Posting dismissed.".to_owned(), false)));
                    refresh();
                }
                Err(error) => feedback.set(Some((error.to_string(), true))),
            }
            busy.set(false);
        });
    };

    view! {
        <div data-testid="watchlist-view">
            <div class="card-head">
                <p class="card-desc">
                    "Companies you watch, and the roles their boards post."
                </p>
                <div class="inline-actions">
                    <button
                        class="btn btn-sm"
                        type="button"
                        disabled=move || read_only.get() || busy.get()
                        on:click=move |_| creating.set(true)
                    >
                        "Add company"
                    </button>
                    <button
                        class="btn btn-sm"
                        type="button"
                        disabled=move || read_only.get() || !loaded() || busy.get()
                        on:click=sync
                    >
                        "Sync from applications"
                    </button>
                    <button
                        class="btn btn-primary btn-sm"
                        type="button"
                        disabled=move || read_only.get() || !loaded() || busy.get()
                        on:click=scan_all
                    >
                        "Scan all"
                    </button>
                </div>
            </div>

            <Show when=move || load_error.get().is_some()>
                <div class="banner" role="alert">
                    {move || {
                        let stale = if loaded() { " Showing the last good data." } else { "" };
                        format!(
                            "Could not load the watchlist: {}.{stale}",
                            load_error.get().unwrap_or_default()
                        )
                    }}
                </div>
            </Show>
            <Show when=move || read_only.get()>
                <div class="banner" role="status">{SNAPSHOT_NOTICE}</div>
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

            <Show when=move || loaded()>
                <SummaryStrip response=response/>
            </Show>

            <Show when=move || creating.get() && !read_only.get()>
                <form class="watchlist-create-form" on:submit=add_company>
                    <h3>"Add a company"</h3>
                    <div class="watchlist-form-grid">
                        <label>
                            "Name"
                            <input type="text" name="name" required=true autocomplete="off"/>
                        </label>
                        <label>
                            "ATS"
                            <select name="ats">
                                <option value="">"Detect later"</option>
                                <option value="greenhouse">"Greenhouse"</option>
                                <option value="ashby">"Ashby"</option>
                                <option value="workday">"Workday"</option>
                                <option value="lever">"Lever"</option>
                            </select>
                        </label>
                        <label>
                            "Priority"
                            <select name="priority">
                                <option value="normal">"Normal"</option>
                                <option value="high">"High"</option>
                                <option value="low">"Low"</option>
                            </select>
                        </label>
                        <label>
                            "Board token"
                            <input type="text" name="board_token" autocomplete="off" spellcheck="false"/>
                        </label>
                        <label class="span-2">
                            "Careers URL"
                            <input type="text" name="careers_url" autocomplete="off" spellcheck="false"/>
                        </label>
                        <label>
                            "Keyword filter"
                            <input type="text" name="keyword_filter" autocomplete="off"/>
                        </label>
                        <label class="span-2">
                            "Notes"
                            <input type="text" name="notes" autocomplete="off"/>
                        </label>
                    </div>
                    <label class="watchlist-toggle-label">
                        <input type="checkbox" name="watch_enabled" checked=true/>
                        "Scan this company"
                    </label>
                    <div class="form-actions">
                        <button class="btn btn-primary btn-sm" type="submit" disabled=move || busy.get()>
                            "Add company"
                        </button>
                        <button class="btn btn-sm" type="button" on:click=move |_| creating.set(false)>
                            "Cancel"
                        </button>
                    </div>
                </form>
            </Show>

            <Show when=move || loaded()>
                <section class="watchlist-section">
                    <div class="watchlist-section-head">
                        <h3>"Companies"</h3>
                        <div class="watchlist-toolbar">
                            <input
                                class="search-input"
                                type="search"
                                placeholder="Search companies"
                                autocomplete="off"
                                spellcheck="false"
                                prop:value=move || company_query.get()
                                on:input=move |event| company_query.set(event_target_value(&event))
                            />
                            <select
                                aria-label="Filter companies"
                                on:change=move |event| {
                                    company_filter.set(CompanyFilter::parse(&event_target_value(&event)));
                                }
                            >
                                <option value="all">"All"</option>
                                <option value="has_new">"Has new"</option>
                                <option value="high">"High priority"</option>
                                <option value="workday">"Workday"</option>
                                <option value="ashby">"Ashby"</option>
                                <option value="greenhouse">"Greenhouse"</option>
                            </select>
                        </div>
                    </div>
                    <Show when=move || companies.get().is_empty()>
                        <p class="empty-state">"No companies match."</p>
                    </Show>
                    <div class="watchlist-companies-grid">
                        <For
                            each=move || companies.get()
                            key=|row| row.id.clone()
                            let:row
                        >
                            <CompanyCard
                                row=row
                                read_only=read_only.into()
                                confirming_id=confirming_id
                                busy=busy.into()
                                on_priority=set_priority
                                on_enabled=set_enabled
                                on_scan=scan_one
                                on_remove=remove_company
                            />
                        </For>
                    </div>
                </section>
            </Show>

            <Show when=move || loaded()>
                <section class="watchlist-section">
                    <div class="watchlist-section-head">
                        <h3>"Postings"</h3>
                        <div class="watchlist-toolbar">
                            <input
                                class="search-input"
                                type="search"
                                placeholder="Search postings"
                                autocomplete="off"
                                spellcheck="false"
                                prop:value=move || posting_query.get()
                                on:input=move |event| posting_query.set(event_target_value(&event))
                            />
                            <select
                                class="watchlist-posting-select"
                                aria-label="Filter postings"
                                on:change=move |event| {
                                    posting_filter.set(PostingFilter::parse(&event_target_value(&event)));
                                }
                            >
                                <option value="new" selected>"New"</option>
                                <option value="all">"All"</option>
                                <option value="queued">"Queued"</option>
                                <option value="applied">"Applied"</option>
                                <option value="dismissed">"Dismissed"</option>
                            </select>
                        </div>
                    </div>
                    <Show when=move || postings.get().is_empty()>
                        <p class="empty-state">"No postings match."</p>
                    </Show>
                    <div class="watchlist-postings-list">
                        <For
                            each=move || postings.get()
                            key=|row| row.id.clone()
                            let:row
                        >
                            <PostingRowView
                                row=row
                                read_only=read_only.into()
                                busy=busy.into()
                                on_queue=queue_posting
                                on_dismiss=dismiss_posting
                            />
                        </For>
                    </div>
                </section>
            </Show>
        </div>
    }
}

#[component]
fn SummaryStrip(response: RwSignal<Option<WatchlistResponse>>) -> impl IntoView {
    let summary = move || response.get().map(|body| body.summary).unwrap_or_default();
    view! {
        <div class="watchlist-summary-strip">
            <Stat label="Companies" value=move || summary().total_companies accent=false/>
            <Stat label="Watching" value=move || summary().enabled_companies accent=false/>
            <Stat label="High priority" value=move || summary().high_priority accent=false/>
            <Stat label="New postings" value=move || summary().total_new accent=true/>
            <Stat label="Open" value=move || summary().total_open accent=false/>
            <Stat label="Applied" value=move || summary().total_applied accent=false/>
        </div>
    }
}

#[component]
fn Stat<V>(label: &'static str, value: V, accent: bool) -> impl IntoView
where
    V: Fn() -> usize + Copy + Send + Sync + 'static,
{
    view! {
        <div class="watchlist-stat" class:watchlist-stat-accent=accent>
            <span class="watchlist-stat-label">{label}</span>
            <span class="watchlist-stat-val">{move || value().to_string()}</span>
        </div>
    }
}

#[component]
fn CompanyCard<P, E, S, R>(
    row: CompanyRow,
    read_only: Signal<bool>,
    confirming_id: RwSignal<Option<String>>,
    busy: Signal<bool>,
    on_priority: P,
    on_enabled: E,
    on_scan: S,
    on_remove: R,
) -> impl IntoView
where
    P: Fn((String, String)) + Copy + Send + Sync + 'static,
    E: Fn((String, bool)) + Copy + Send + Sync + 'static,
    S: Fn(CompanyRow) + Copy + Send + Sync + 'static,
    R: Fn(String) + Copy + Send + Sync + 'static,
{
    let id = StoredValue::new(row.id.clone());
    let scan_row = StoredValue::new(row.clone());
    let priority = StoredValue::new(row.priority.clone());
    let notes = StoredValue::new(row.notes.clone());
    let paused = !row.watch_enabled;

    view! {
        <article class="watchlist-company-card" class:is-paused=paused>
            <div class="watchlist-company-head">
                <span class="watchlist-company-name">{row.name.clone()}</span>
                <Show when=move || priority.get_value() == "high">
                    <span class="badge watchlist-badge-high">"High"</span>
                </Show>
                <Show when=move || { row.new_count > 0 }>
                    <span class="badge watchlist-badge-new">{format!("{} new", row.new_count)}</span>
                </Show>
            </div>
            <p class="watchlist-company-meta">
                {format!(
                    "{} · {} open · {} applied · last scan {}",
                    row.ats_label,
                    row.open_count,
                    row.applied_count,
                    row.last_scanned_at
                )}
            </p>
            <Show when=move || !notes.with_value(String::is_empty)>
                <p class="watchlist-company-notes">{move || notes.get_value()}</p>
            </Show>
            <div class="watchlist-company-controls">
                <select
                    class="watchlist-priority-select"
                    aria-label="Priority"
                    disabled=move || read_only.get()
                    prop:value=move || priority.get_value()
                    on:change=move |event| {
                        on_priority((id.get_value(), event_target_value(&event)));
                    }
                >
                    <option value="high">"High"</option>
                    <option value="normal">"Normal"</option>
                    <option value="low">"Low"</option>
                </select>
                <label class="watchlist-toggle-label">
                    <input
                        type="checkbox"
                        checked=row.watch_enabled
                        disabled=move || read_only.get()
                        on:change=move |event| {
                            on_enabled((id.get_value(), event_target_checked(&event)));
                        }
                    />
                    "Auto-scan"
                </label>
                <button
                    class="btn btn-sm"
                    type="button"
                    disabled=move || read_only.get() || busy.get()
                    on:click=move |_| on_scan(scan_row.get_value())
                >
                    "Scan"
                </button>
                <Show when=move || confirming_id.get() != Some(id.get_value())>
                    <button
                        class="btn btn-sm"
                        type="button"
                        disabled=move || read_only.get() || busy.get()
                        on:click=move |_| confirming_id.set(Some(id.get_value()))
                    >
                        "Remove"
                    </button>
                </Show>
                <Show when=move || confirming_id.get() == Some(id.get_value())>
                    <button
                        class="btn btn-sm"
                        type="button"
                        disabled=move || busy.get()
                        on:click=move |_| on_remove(id.get_value())
                    >
                        "Confirm remove"
                    </button>
                </Show>
            </div>
        </article>
    }
}

#[component]
fn PostingRowView<Q, D>(
    row: PostingRow,
    read_only: Signal<bool>,
    busy: Signal<bool>,
    on_queue: Q,
    on_dismiss: D,
) -> impl IntoView
where
    Q: Fn(PostingRow) + Copy + Send + Sync + 'static,
    D: Fn(String) + Copy + Send + Sync + 'static,
{
    let queue_row = StoredValue::new(row.clone());
    let posting_id = StoredValue::new(row.id.clone());
    let hold_label = row.hold.map(PostingHold::label);
    let is_new = row.is_new;
    let queueable = row.queueable;

    view! {
        <article class="watchlist-posting-row" class:is-new=is_new>
            <div class="watchlist-posting-main">
                <span class="watchlist-posting-title">{row.title.clone()}</span>
                <span class="watchlist-posting-meta">
                    {format!("{} · {} · {}", row.company_name, row.location, row.ats)}
                </span>
            </div>
            <div class="watchlist-posting-actions">
                <Show when=move || hold_label.is_some()>
                    <span class="policy-badge">{hold_label.clone().unwrap_or_default()}</span>
                </Show>
                <a href=row.url.clone() target="_blank" rel="noopener noreferrer">"Open"</a>
                <button
                    class="btn btn-sm"
                    type="button"
                    disabled=move || read_only.get() || busy.get() || !queueable
                    on:click=move |_| on_queue(queue_row.get_value())
                >
                    "Queue"
                </button>
                <button
                    class="btn btn-sm"
                    type="button"
                    disabled=move || read_only.get() || busy.get()
                    on:click=move |_| on_dismiss(posting_id.get_value())
                >
                    "Dismiss"
                </button>
            </div>
        </article>
    }
}

/// `PATCH /api/watchlist/{id}` followed by a reload.
fn patch<R>(
    id: String,
    body: WatchedCompanyPatch,
    feedback: RwSignal<Option<(String, bool)>>,
    refresh: R,
) where
    R: Fn() + Copy + Send + Sync + 'static,
{
    spawn_local(async move {
        match loopback_client()
            .call(&UpdateWatchedCompany { id, body })
            .await
        {
            Ok(_) => refresh(),
            Err(error) => feedback.set(Some((error.to_string(), true))),
        }
    });
}

/// One line describing a scan that was not blocked.
fn scan_line(company: &str, verdict: &ScanVerdict) -> String {
    match verdict {
        ScanVerdict::Skipped { reason } => format!("Skipped {company}: {reason}"),
        ScanVerdict::Failed { error } => format!("Scan failed for {company}: {error}"),
        ScanVerdict::Scanned | ScanVerdict::Blocked(_) => format!("Scanned {company}."),
    }
}

/// A single-company scan response carries the refreshed watchlist only when
/// the server included it.
fn watchlist_from_scan(body: &ScanCompanyResponse) -> Option<WatchlistResponse> {
    Some(WatchlistResponse {
        companies: vec![body.company.clone()?],
        postings: body.postings.clone(),
        summary: body.summary?,
        auto_synced: None,
        mode: body.mode.clone(),
    })
}

/// A batch scan response carries the refreshed watchlist only when the server
/// included the summary.
fn watchlist_from_batch(body: &ScanWatchlistResponse) -> Option<WatchlistResponse> {
    Some(WatchlistResponse {
        companies: body.companies.clone(),
        postings: body.postings.clone(),
        summary: body.summary?,
        auto_synced: None,
        mode: body.mode.clone(),
    })
}

fn form_value(form: &web_sys::HtmlFormElement, name: &str) -> String {
    form.elements()
        .named_item(name)
        .and_then(|element| element.dyn_into::<web_sys::HtmlInputElement>().ok())
        .map(|input| input.value())
        .or_else(|| {
            form.elements()
                .named_item(name)
                .and_then(|element| element.dyn_into::<web_sys::HtmlSelectElement>().ok())
                .map(|select| select.value())
        })
        .unwrap_or_default()
}

fn form_checked(form: &web_sys::HtmlFormElement, name: &str) -> bool {
    form.elements()
        .named_item(name)
        .and_then(|element| element.dyn_into::<web_sys::HtmlInputElement>().ok())
        .is_some_and(|input| input.checked())
}

fn blank_to_none(value: String) -> Option<String> {
    let trimmed = value.trim().to_owned();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

trait ScanText {
    fn reason(&self) -> String;
    fn error_text(&self) -> String;
}

impl ScanText for ScanCompanyResponse {
    fn reason(&self) -> String {
        self.skipped_reason.clone().unwrap_or_default()
    }

    fn error_text(&self) -> String {
        self.error.clone().unwrap_or_default()
    }
}

trait BatchBlocks {
    fn blocked(&self) -> Option<crate::watchlist::BlockedScan>;
}

impl BatchBlocks for ScanWatchlistResponse {
    fn blocked(&self) -> Option<crate::watchlist::BlockedScan> {
        self.results.iter().find_map(|item| {
            match scan_verdict(
                &item.company_name,
                &item.status,
                &item.reason.clone().unwrap_or_default(),
                &item.error.clone().unwrap_or_default(),
            ) {
                ScanVerdict::Blocked(blocked) => Some(blocked),
                ScanVerdict::Scanned | ScanVerdict::Skipped { .. } | ScanVerdict::Failed { .. } => {
                    None
                }
            }
        })
    }
}

// These imports keep the component file honest about which records it renders
// without pulling them into the view logic.
#[allow(dead_code)]
fn _records(company: &WatchedCompany, posting: &DiscoveredPosting, summary: &WatchlistSummary) {
    let _ = (company, posting, summary);
}

// `AtsFilter` is part of the filter vocabulary the toolbar exposes.
#[allow(dead_code)]
fn _ats(filter: AtsFilter) -> AtsFilter {
    filter
}
