//! Discover tab: scan an ATS board, show policy guards, and queue an allowed role.
//!
//! Scanning posts [`Discover`] (`POST /api/discover`). Queueing posts
//! [`QueueOpportunity`] (`POST /api/opportunities/queue`) through the loopback
//! wire so a 409 body can name `RECRUITER_LOCK` or `POLICY_CAP_EXCEEDED`. A
//! scan the host reports as blocked names the ATS and the challenge and does
//! not retry. A static snapshot or a missing host shows the static notice and
//! refuses live scan and queue actions.

use std::collections::HashSet;

use hunt_api::routes::{Discover, GetDemoInfo};
use hunt_api::{HttpRequest, HuntApiError, HuntClient, Method, TransportKind};
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;

use crate::browser::loopback_client;
use crate::client::Wire;
use crate::discover::{
    apply_queue_block, catalog_from_json, discover_payload, empty_results_copy, queue_outcome,
    queue_payload, scan_outcome, DiscoverAts, DiscoverItem, DiscoverMode, QueueOutcome,
    ScanOutcome, STATIC_NOTICE, STATIC_NOTICE_TITLE, STATIC_REFUSAL,
};

fn missing_host(error: &HuntApiError) -> bool {
    matches!(
        error,
        HuntApiError::ReadOnlySnapshot { .. }
            | HuntApiError::Transport(_)
            | HuntApiError::Http {
                status: 0 | 404 | 405,
                ..
            }
    )
}

async fn probe_mode() -> DiscoverMode {
    let client = loopback_client();
    if client.transport() == TransportKind::StaticSnapshot {
        return DiscoverMode::Static;
    }
    match client.call(&GetDemoInfo).await {
        Ok(info) if info.demo || info.demo_mode => DiscoverMode::Demo,
        Ok(_) => DiscoverMode::Live,
        Err(error) if missing_host(&error) => DiscoverMode::Static,
        Err(_) => DiscoverMode::Live,
    }
}

async fn post_json(path: &'static str, body: &Value) -> Result<(u16, Value), String> {
    let request = HttpRequest::with_json(Method::Post, path, body, path)
        .map_err(|error| error.to_string())?;
    let reply = loopback_client()
        .wire()
        .http(request)
        .await
        .map_err(|error| error.to_string())?;
    let value = serde_json::from_str::<Value>(&reply.body).unwrap_or(Value::Null);
    Ok((reply.status, value))
}

/// The Discover tab. `active` is true while its panel is the selected one.
#[component]
pub fn DiscoverView(#[prop(into)] active: Signal<bool>) -> impl IntoView {
    let mode = RwSignal::new(DiscoverMode::Static);
    let loaded = RwSignal::new(false);
    let ats = RwSignal::new(DiscoverAts::Greenhouse);
    let board = RwSignal::new(String::new());
    let query = RwSignal::new(String::new());
    let results = RwSignal::new(Vec::<DiscoverItem>::new());
    let scanned = RwSignal::new(false);
    let queued = RwSignal::new(HashSet::<String>::new());
    let status = RwSignal::new(None::<(String, bool)>);
    let busy = RwSignal::new(false);
    let queueing = RwSignal::new(None::<String>);

    let refresh = move || {
        spawn_local(async move {
            let next = probe_mode().await;
            mode.set(next);
            loaded.set(true);
            if next.read_only() {
                results.set(Vec::new());
                scanned.set(false);
            }
        });
    };

    Effect::new(move |_| {
        if active.get() {
            refresh();
        }
    });

    let on_scan = move |event: SubmitEvent| {
        event.prevent_default();
        if mode.get_untracked().read_only() {
            status.set(Some((STATIC_REFUSAL.to_owned(), true)));
            return;
        }
        if busy.get_untracked() {
            return;
        }
        let ats_now = ats.get_untracked();
        let board_now = board.get_untracked();
        let query_now = query.get_untracked();
        if board_now.trim().is_empty() {
            let example = mode.get_untracked().board_placeholder();
            status.set(Some((
                format!("Enter a board slug (for example: {example}) before scanning."),
                true,
            )));
            return;
        }
        busy.set(true);
        status.set(Some((
            format!(
                "Scanning {} board \"{}\" and evaluating policy guards…",
                ats_now.as_str(),
                board_now.trim()
            ),
            false,
        )));
        spawn_local(async move {
            let payload = discover_payload(ats_now, &board_now, &query_now);
            match loopback_client().call(&Discover(payload)).await {
                Ok(body) => match catalog_from_json(&body) {
                    Ok(scan) => {
                        let line = scan.status_line();
                        results.set(scan.results);
                        scanned.set(true);
                        status.set(Some((line, false)));
                    }
                    Err(message) => {
                        status.set(Some((format!("Discovery scan failed: {message}"), true)));
                    }
                },
                Err(error) if missing_host(&error) => {
                    mode.set(DiscoverMode::Static);
                    status.set(Some((STATIC_REFUSAL.to_owned(), true)));
                }
                Err(error) => {
                    let detail = match &error {
                        HuntApiError::Http { message, .. } => message.clone(),
                        other => other.to_string(),
                    };
                    match scan_outcome(ats_now.as_str(), board_now.trim(), &detail) {
                        ScanOutcome::Blocked { message } | ScanOutcome::Failed { message } => {
                            status.set(Some((message, true)));
                        }
                        ScanOutcome::Scanned(_) => {}
                    }
                }
            }
            busy.set(false);
        });
    };

    let on_queue = Callback::new(move |item: DiscoverItem| {
        if mode.get_untracked().read_only() {
            status.set(Some((STATIC_REFUSAL.to_owned(), true)));
            return;
        }
        if busy.get_untracked() || !item.queueable() {
            return;
        }
        let key = item.key();
        if queued.get_untracked().contains(&key) {
            return;
        }
        busy.set(true);
        queueing.set(Some(key.clone()));
        spawn_local(async move {
            let payload = queue_payload(&item);
            match post_json("/api/opportunities/queue", &payload).await {
                Ok((http_status, body)) => {
                    let outcome = queue_outcome(http_status, &body);
                    match &outcome {
                        QueueOutcome::Queued { .. } => {
                            queued.update(|keys| {
                                keys.insert(key.clone());
                            });
                            status.set(Some((outcome.status_line(), false)));
                        }
                        QueueOutcome::Blocked { guard, reason } => {
                            results.update(|rows| {
                                apply_queue_block(rows, &key, *guard, reason);
                            });
                            status.set(Some((outcome.status_line(), true)));
                        }
                        QueueOutcome::Failed { .. } => {
                            status.set(Some((outcome.status_line(), true)));
                        }
                    }
                }
                Err(error) => {
                    if error.starts_with("transport failure:") {
                        mode.set(DiscoverMode::Static);
                        status.set(Some((STATIC_REFUSAL.to_owned(), true)));
                    } else {
                        status.set(Some((format!("Queue request failed: {error}"), true)));
                    }
                }
            }
            queueing.set(None);
            busy.set(false);
        });
    });

    view! {
        <div class="discover-card" data-testid="discover-view">
            <div class="card-head">
                <p id="discover-subtitle" class="card-desc">
                    "Scan supported ATS boards and evaluate RecruiterLock, 30-day RollingCap, and duplicate guards before queueing"
                </p>
                <span
                    id="discover-mode-pill"
                    class=move || mode.get().pill_class()
                >
                    {move || mode.get().pill()}
                </span>
            </div>

            <div
                id="discover-static-notice"
                class="info-callout"
                class:hidden=move || loaded.get() && !mode.get().read_only()
                role="note"
            >
                <div class="info-callout-title">{STATIC_NOTICE_TITLE}</div>
                <p class="card-desc">{STATIC_NOTICE}</p>
            </div>

            <div
                id="discover-live-wrap"
                class="discover-live-wrap"
                class:hidden=move || !loaded.get() || mode.get().read_only()
            >
                <form id="discover-form" class="discover-form" on:submit=on_scan>
                    <div class="discover-field discover-field-ats">
                        <label class="field-label" for="discover-ats">"ATS Platform"</label>
                        <select
                            id="discover-ats"
                            class="discover-select"
                            aria-label="ATS platform"
                            prop:value=move || ats.get().as_str()
                            on:change=move |event| {
                                ats.set(DiscoverAts::parse(&event_target_value(&event)));
                            }
                        >
                            {DiscoverAts::ALL
                                .into_iter()
                                .map(|platform| {
                                    view! { <option value=platform.as_str()>{platform.label()}</option> }
                                })
                                .collect_view()}
                        </select>
                    </div>
                    <div class="discover-field discover-field-board">
                        <label class="field-label" for="discover-board">"Board Slug"</label>
                        <input
                            id="discover-board"
                            class="search-input discover-input"
                            type="text"
                            placeholder=move || mode.get().board_placeholder()
                            autocomplete="off"
                            spellcheck="false"
                            prop:value=move || board.get()
                            on:input=move |event| board.set(event_target_value(&event))
                        />
                    </div>
                    <div class="discover-field discover-field-query">
                        <label class="field-label" for="discover-query">"Keyword (Optional)"</label>
                        <input
                            id="discover-query"
                            class="search-input discover-input"
                            type="text"
                            placeholder="rust, systems, gpu…"
                            autocomplete="off"
                            spellcheck="false"
                            prop:value=move || query.get()
                            on:input=move |event| query.set(event_target_value(&event))
                        />
                    </div>
                    <div class="discover-field discover-field-action">
                        <button
                            id="discover-submit"
                            class="btn btn-primary discover-submit-btn"
                            type="submit"
                            disabled=move || busy.get() || mode.get().read_only()
                        >
                            {move || if busy.get() && queueing.get().is_none() { "Scanning…" } else { "Scan ATS Board" }}
                        </button>
                    </div>
                </form>

                <div
                    id="discover-status"
                    class="discover-status"
                    class:hidden=move || status.get().is_none()
                    class:is-ok=move || status.get().is_some_and(|(_, error)| !error)
                    class:is-error=move || status.get().is_some_and(|(_, error)| error)
                    role="status"
                >
                    {move || status.get().map(|(message, _)| message).unwrap_or_default()}
                </div>

                <div class="table-wrap">
                    <table id="discover-table">
                        <thead>
                            <tr>
                                <th class="col-plain">"Company"</th>
                                <th class="col-plain">"Role"</th>
                                <th class="col-plain">"Location"</th>
                                <th class="col-plain">"Engagement"</th>
                                <th class="col-plain">"Policy Guard"</th>
                                <th class="col-plain col-action">"Action"</th>
                            </tr>
                        </thead>
                        <tbody id="discover-tbody">
                            {move || {
                                let rows = results.get();
                                if rows.is_empty() {
                                    let copy = empty_results_copy(scanned.get());
                                    view! {
                                        <tr>
                                            <td colspan="6" class="empty-cell">{copy}</td>
                                        </tr>
                                    }
                                        .into_any()
                                } else {
                                    rows.into_iter()
                                        .map(|item| {
                                            let key = item.key();
                                            let queued_now = queued.get().contains(&key);
                                            let queueing_now = queueing.get().as_deref() == Some(key.as_str());
                                            let allowed = item.queueable() && !queued_now;
                                            let posting = item.posting_url();
                                            let policy_label = item.policy.label();
                                            let policy_class = item.policy.badge_class();
                                            let policy_reason = item.policy_reason.clone();
                                            let engagement_label = item.engagement.label();
                                            let engagement_class = item.engagement.badge_class();
                                            let company = item.company.clone();
                                            let slug = item.company_slug.clone();
                                            let role = item.role.clone();
                                            let req_id = item.req_id.clone();
                                            let ats_label = item.ats.clone();
                                            let location = item.location.clone();
                                            let queue_item = item.clone();
                                            view! {
                                                <tr>
                                                    <td>
                                                        <strong>{company}</strong>
                                                        {(!slug.is_empty()).then(|| view! {
                                                            <div class="role-meta">
                                                                <span class="chip">{slug.clone()}</span>
                                                            </div>
                                                        })}
                                                    </td>
                                                    <td>
                                                        <div>{role}</div>
                                                        <div class="role-meta">
                                                            {(!req_id.is_empty()).then(|| view! {
                                                                <span class="chip">{req_id.clone()}</span>
                                                            })}
                                                            {(!ats_label.is_empty()).then(|| view! {
                                                                <span class="chip">{ats_label.clone()}</span>
                                                            })}
                                                            {posting.map(|href| view! {
                                                                <a class="link-a" href=href target="_blank" rel="noopener noreferrer">"Open Posting"</a>
                                                            })}
                                                        </div>
                                                    </td>
                                                    <td>{location}</td>
                                                    <td>
                                                        <span class=engagement_class>{engagement_label}</span>
                                                    </td>
                                                    <td>
                                                        <span class=policy_class title=policy_reason.clone()>{policy_label}</span>
                                                        {(!policy_reason.is_empty()).then(|| view! {
                                                            <div class="discover-reason">{policy_reason.clone()}</div>
                                                        })}
                                                    </td>
                                                    <td class="col-action">
                                                        {if queued_now {
                                                            view! {
                                                                <button class="btn btn-sm btn-queued" type="button" disabled=true>"Queued ✓"</button>
                                                            }.into_any()
                                                        } else if allowed {
                                                            view! {
                                                                <button
                                                                    class="btn btn-primary btn-sm"
                                                                    type="button"
                                                                    disabled=move || busy.get()
                                                                    on:click=move |_| on_queue.run(queue_item.clone())
                                                                >
                                                                    {if queueing_now { "Queueing…" } else { "Queue Role" }}
                                                                </button>
                                                            }.into_any()
                                                        } else {
                                                            view! {
                                                                <button
                                                                    class="btn btn-sm"
                                                                    type="button"
                                                                    disabled=true
                                                                    title=item.policy_reason.clone()
                                                                >
                                                                    "Queue Role"
                                                                </button>
                                                            }.into_any()
                                                        }}
                                                    </td>
                                                </tr>
                                            }
                                        })
                                        .collect_view()
                                        .into_any()
                                }
                            }}
                        </tbody>
                    </table>
                </div>
            </div>
        </div>
    }
}
