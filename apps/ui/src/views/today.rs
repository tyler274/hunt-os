//! **Today**: the daily cap, the queue by status, the operator inbox with
//! inline answers, open deadlines and apply-run status.
//!
//! The view polls `hunt serve` and rebuilds [`TodayModel`] from typed
//! `hunt-api` responses each time; the server stays the only store. Inbox
//! cards render through a keyed `<For>`, so a poll never clears an answer
//! the operator is typing.

use std::collections::HashMap;
use std::time::Duration;

use hunt_api::routes::{
    CreateAnswer, GetStats, ListApplications, ListApplyRuns, ListAssessments,
    UpdateApplicationStatus,
};
use hunt_api::{
    AnswerStatus, ApplicationStatusUpdate, HuntApiError, HuntClient, NewCandidateAnswer,
};
use hunt_domain::{mark_answered, ActionNeededReason, ApplicationStatus};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::browser::loopback_client;
use crate::today::{
    campaign_time_label, status_label, CapProgress, DeadlineRow, InboxApplication, InboxGroup,
    QueueCount, RunRow, TodayInputs, TodayModel,
};

/// Seconds between polls while the Today view is visible.
pub const POLL_SECS: u64 = 15;
/// Applications listed on a hand-off card before collapsing to a count.
const HANDOFF_LIST_LIMIT: usize = 8;

fn now_secs() -> i64 {
    (js_sys::Date::now() / 1_000.0) as i64
}

async fn load_today() -> Result<TodayModel, HuntApiError> {
    let client = loopback_client();
    let stats = client.call(&GetStats).await?;
    let ledger = client.call(&ListApplications).await?;
    let assessments = client.call(&ListAssessments).await?;
    let runs = client.call(&ListApplyRuns).await?;
    Ok(TodayModel::build(TodayInputs {
        stats: &stats,
        ledger: &ledger,
        assessments: &assessments,
        runs: &runs,
        now_secs: now_secs(),
    }))
}

/// Saves the answer to the vault as verified, then re-queues every blocked
/// application with notes pointing at the saved answer. If the answer cannot
/// be saved nothing else is touched.
async fn submit_answer(
    question: String,
    text: String,
    applications: Vec<InboxApplication>,
    today: String,
) -> Result<(), String> {
    let client = loopback_client();
    let saved = client
        .call(&CreateAnswer(NewCandidateAnswer {
            id: None,
            question_pattern: question,
            category: None,
            status: Some(AnswerStatus::Verified),
            answer_text: Some(text),
            notes: Some(format!(
                "Answered in the Today view for {} application(s).",
                applications.len()
            )),
            hit_count: Some(u32::try_from(applications.len()).unwrap_or(u32::MAX)),
        }))
        .await
        .map_err(|err| format!("The answer was not saved: {err}"))?;

    let mut failed = Vec::new();
    for app in &applications {
        let update = UpdateApplicationStatus {
            id: app.id.clone(),
            body: ApplicationStatusUpdate {
                status: ApplicationStatus::Queued.as_tracker_str().to_owned(),
                notes: Some(mark_answered(&app.notes, &saved.answer.id, &today)),
                applied_date: None,
            },
        };
        if let Err(err) = client.call(&update).await {
            failed.push(format!("{} ({err})", app.company));
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Saved answer '{}', but could not re-queue: {}",
            saved.answer.id,
            failed.join("; ")
        ))
    }
}

#[component]
pub fn TodayView(#[prop(into)] active: Signal<bool>) -> impl IntoView {
    let model = RwSignal::new(None::<TodayModel>);
    let load_error = RwSignal::new(None::<String>);
    let updated_at = RwSignal::new(None::<String>);
    let tick = RwSignal::new(0_u64);
    let in_flight = StoredValue::new(false);
    // Typed answers keyed by inbox group, kept across polls and card re-keys.
    let drafts = RwSignal::new(HashMap::<String, String>::new());

    Effect::new(move || {
        tick.track();
        if !active.get() || in_flight.get_value() {
            return;
        }
        in_flight.set_value(true);
        spawn_local(async move {
            let result = load_today().await;
            in_flight.set_value(false);
            match result {
                Ok(next) => {
                    model.set(Some(next));
                    load_error.set(None);
                    updated_at.set(Some(campaign_time_label(now_secs())));
                }
                // Keep the last good data on screen and say it is stale.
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
            "Live refresh is unavailable; use Refresh to update.".to_owned(),
        )),
    }

    let refresh = Callback::new(move |()| tick.update(|n| *n += 1));
    let today = Memo::new(move |_| model.with(|m| m.as_ref().map(|m| m.today.clone())));
    let cap = Memo::new(move |_| model.with(|m| m.as_ref().map(|m| m.cap.clone())));
    let queue = Memo::new(move |_| model.with(|m| m.as_ref().map(|m| m.queue.clone())));
    let inbox =
        Memo::new(move |_| model.with(|m| m.as_ref().map(|m| m.inbox.clone()).unwrap_or_default()));
    let deadlines = Memo::new(move |_| model.with(|m| m.as_ref().map(|m| m.deadlines.clone())));
    let runs = Memo::new(move |_| model.with(|m| m.as_ref().map(|m| m.runs.clone())));
    let loaded = move || model.with(Option::is_some);

    view! {
        <div class="today-view" data-testid="today-view">
            <div class="today-toolbar">
                <p class="card-desc">
                    {move || match (today.get(), updated_at.get()) {
                        (Some(day), Some(at)) => format!("Campaign day {day} · updated {at} · refreshes every {POLL_SECS}s"),
                        _ => "Loading today's progress…".to_owned(),
                    }}
                </p>
                <button class="btn btn-sm" type="button" on:click=move |_| refresh.run(())>
                    "Refresh"
                </button>
            </div>
            <Show when=move || load_error.get().is_some()>
                <div class="banner today-error" role="alert">
                    {move || {
                        let stale = if loaded() { " Showing the last good data." } else { "" };
                        format!("Could not load today's data: {}.{stale}", load_error.get().unwrap_or_default())
                    }}
                </div>
            </Show>
            <Show when=loaded>
                <div class="today-grid">
                    <CapPanel cap=cap/>
                    <QueuePanel queue=queue/>
                </div>
                <InboxPanel inbox=inbox today=today drafts=drafts on_change=refresh/>
                <div class="today-grid">
                    <DeadlinesPanel deadlines=deadlines/>
                    <RunsPanel runs=runs/>
                </div>
            </Show>
        </div>
    }
}

#[component]
fn CapPanel(cap: Memo<Option<CapProgress>>) -> impl IntoView {
    let cap = move || {
        cap.get().unwrap_or(CapProgress {
            submitted: 0,
            goal: 0,
            by_channel: Vec::new(),
        })
    };
    view! {
        <section class="card today-panel" data-testid="today-cap">
            <div class="card-head"><h3>"Submitted today"</h3></div>
            <div class="today-cap-value">{move || cap().label()}</div>
            <progress
                class="today-bar st-submitted"
                max=move || cap().goal.max(1).to_string()
                value=move || cap().submitted.min(usize::from(cap().goal.max(1))).to_string()
            ></progress>
            <p class="kpi-sub">
                {move || {
                    let c = cap();
                    let left = usize::from(c.goal).saturating_sub(c.submitted);
                    if left == 0 { "Daily cap reached.".to_owned() } else { format!("{left} left under today's cap.") }
                }}
            </p>
            <div class="today-chips">
                {move || {
                    cap()
                        .by_channel
                        .into_iter()
                        .map(|(who, n)| view! { <span class="chip">{format!("{who}: {n}")}</span> })
                        .collect_view()
                }}
            </div>
        </section>
    }
}

#[component]
fn QueuePanel(queue: Memo<Option<Vec<QueueCount>>>) -> impl IntoView {
    let rows = move || queue.get().unwrap_or_default();
    let total = move || rows().iter().map(|r| r.count).sum::<usize>().max(1);
    view! {
        <section class="card today-panel" data-testid="today-queue">
            <div class="card-head"><h3>"Queue by status"</h3></div>
            <div class="today-queue">
                {move || {
                    let total = total();
                    rows()
                        .into_iter()
                        .map(|row| {
                            let slug = row.status.as_tracker_str();
                            view! {
                                <div class="today-queue-row" data-status=slug>
                                    <span>{status_label(row.status)}</span>
                                    <progress
                                        class=format!("today-bar st-{slug}")
                                        max=total.to_string()
                                        value=row.count.to_string()
                                    ></progress>
                                    <span class="today-count">{row.count}</span>
                                </div>
                            }
                        })
                        .collect_view()
                }}
            </div>
        </section>
    }
}

#[component]
fn InboxPanel(
    inbox: Memo<Vec<InboxGroup>>,
    today: Memo<Option<String>>,
    drafts: RwSignal<HashMap<String, String>>,
    on_change: Callback<()>,
) -> impl IntoView {
    let blocked =
        move || inbox.with(|groups| groups.iter().map(|g| g.applications.len()).sum::<usize>());
    view! {
        <section class="card today-panel" data-testid="today-inbox">
            <div class="card-head">
                <div>
                    <h3>"Waiting on you"</h3>
                    <p class="card-desc">
                        {move || format!(
                            "{} blocked application(s) in {} group(s). Answers are saved to the Answer Vault as verified and the applications go back to the queue.",
                            blocked(),
                            inbox.with(Vec::len),
                        )}
                    </p>
                </div>
            </div>
            <Show
                when=move || inbox.with(|g| !g.is_empty())
                fallback=|| view! { <p class="empty-state">"Nothing is waiting on you."</p> }
            >
                <div class="today-inbox">
                    <For
                        each=move || inbox.get()
                        key=|group| {
                            let ids: Vec<&str> = group.applications.iter().map(|a| a.id.as_str()).collect();
                            format!("{}#{}", group.key(), ids.join(","))
                        }
                        let:group
                    >
                        <InboxCard group=group today=today drafts=drafts on_change=on_change/>
                    </For>
                </div>
            </Show>
        </section>
    }
}

#[component]
fn InboxCard(
    group: InboxGroup,
    today: Memo<Option<String>>,
    drafts: RwSignal<HashMap<String, String>>,
    on_change: Callback<()>,
) -> impl IntoView {
    let key = group.key();
    let kind = group.reason.kind();
    let heading = group.reason.to_string();
    let count = group.applications.len();
    let applications = group.applications.clone();

    let form = match &group.reason {
        ActionNeededReason::Question(question) => {
            let question = question.clone();
            Some(view! {
                <AnswerForm
                    question=question
                    applications=applications.clone()
                    group_key=key.clone()
                    today=today
                    drafts=drafts
                    on_change=on_change
                />
            })
        }
        _ => None,
    };
    let hint = match &group.reason {
        ActionNeededReason::Question(_) => None,
        ActionNeededReason::LegalAgreement => {
            Some("Read and accept the agreement on the application itself. It is never answered from the vault.")
        }
        ActionNeededReason::AccountLogin => {
            Some("Sign in on the career site yourself; agents never get past sign-in, MFA or CAPTCHAs.")
        }
        ActionNeededReason::Unspecified => Some("Open the application to see what it needs."),
    };

    let shown = if group.reason.accepts_answer() {
        count
    } else {
        count.min(HANDOFF_LIST_LIMIT)
    };
    let hidden = count - shown;
    view! {
        <article class=format!("answer-card today-inbox-card is-{kind}") data-reason=kind>
            <div class="today-inbox-head">
                <span class="pill">{format!("{count} app(s)")}</span>
                <h4>{heading}</h4>
            </div>
            {hint.map(|text| view! { <p class="kpi-sub">{text}</p> })}
            <ul class="today-inbox-apps">
                {applications
                    .into_iter()
                    .take(shown)
                    .map(|app| {
                        let label = format!("{} — {}", app.company, app.role);
                        view! {
                            <li>
                                {if app.url.is_empty() {
                                    view! { <span>{label}</span> }.into_any()
                                } else {
                                    view! {
                                        <a class="link-a" href=app.url target="_blank" rel="noopener noreferrer">
                                            {label}
                                            " ↗"
                                        </a>
                                    }
                                        .into_any()
                                }}
                            </li>
                        }
                    })
                    .collect_view()}
                {(hidden > 0).then(|| view! { <li class="kpi-sub">{format!("and {hidden} more in the Ledger")}</li> })}
            </ul>
            {form}
        </article>
    }
}

#[component]
fn AnswerForm(
    question: String,
    applications: Vec<InboxApplication>,
    group_key: String,
    today: Memo<Option<String>>,
    drafts: RwSignal<HashMap<String, String>>,
    on_change: Callback<()>,
) -> impl IntoView {
    let pending = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let field_id = format!(
        "today-answer-{}",
        group_key.replace(|c: char| !c.is_ascii_alphanumeric(), "-")
    );
    let read_key = group_key.clone();
    let write_key = group_key.clone();
    let draft = move || drafts.with(|d| d.get(&read_key).cloned().unwrap_or_default());

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let text = drafts.with_untracked(|d| d.get(&group_key).cloned().unwrap_or_default());
        let text = text.trim().to_owned();
        if text.is_empty() {
            error.set(Some("Type an answer first.".to_owned()));
            return;
        }
        let Some(day) = today.get_untracked() else {
            error.set(Some("Today's data has not loaded yet.".to_owned()));
            return;
        };
        pending.set(true);
        error.set(None);
        let question = question.clone();
        let applications = applications.clone();
        let group_key = group_key.clone();
        spawn_local(async move {
            let result = submit_answer(question, text, applications, day).await;
            pending.set(false);
            match result {
                Ok(()) => {
                    drafts.update(|d| {
                        d.remove(&group_key);
                    });
                    on_change.run(());
                }
                Err(message) => {
                    // Partial re-queues changed the ledger; refresh so the panel tells the truth.
                    let partial = message.starts_with("Saved answer");
                    error.set(Some(message));
                    if partial {
                        on_change.run(());
                    }
                }
            }
        });
    };

    view! {
        <form class="today-answer-form" on:submit=on_submit>
            <label class="field-label" for=field_id.clone()>"Your answer"</label>
            <textarea
                id=field_id
                rows="3"
                prop:value=draft
                prop:disabled=move || pending.get()
                on:input=move |ev| {
                    let value = event_target_value(&ev);
                    drafts.update(|d| {
                        d.insert(write_key.clone(), value);
                    });
                }
            ></textarea>
            <Show when=move || error.get().is_some()>
                <p class="today-error" role="alert">{move || error.get()}</p>
            </Show>
            <div class="inline-actions">
                <button class="btn btn-primary btn-sm" type="submit" prop:disabled=move || pending.get()>
                    {move || if pending.get() { "Saving…" } else { "Save answer & re-queue" }}
                </button>
            </div>
        </form>
    }
}

#[component]
fn DeadlinesPanel(deadlines: Memo<Option<Vec<DeadlineRow>>>) -> impl IntoView {
    let rows = move || deadlines.get().unwrap_or_default();
    view! {
        <section class="card today-panel" data-testid="today-deadlines">
            <div class="card-head">
                <div>
                    <h3>"Deadlines · next 7 days"</h3>
                    <p class="card-desc">"Open assessments and interviews in campaign time (MST)."</p>
                </div>
            </div>
            <Show
                when=move || !rows().is_empty()
                fallback=|| view! { <p class="empty-state">"No open deadlines in the next 7 days."</p> }
            >
                <ol class="today-deadlines">
                    {move || {
                        rows()
                            .into_iter()
                            .map(|row| {
                                view! {
                                    <li class=format!("today-deadline {}", row.urgency.class())>
                                        <div class="today-deadline-when">
                                            <strong>{row.when}</strong>
                                            <span class="kpi-sub">{row.relative}</span>
                                        </div>
                                        <div>
                                            <div>{format!("{} — {}", row.company, row.title)}</div>
                                            <span class="chip">{row.kind}</span>
                                        </div>
                                    </li>
                                }
                            })
                            .collect_view()
                    }}
                </ol>
            </Show>
        </section>
    }
}

#[component]
fn RunsPanel(runs: Memo<Option<Vec<RunRow>>>) -> impl IntoView {
    let rows = move || runs.get().unwrap_or_default();
    view! {
        <section class="card today-panel" data-testid="today-runs">
            <div class="card-head"><h3>"Apply runs"</h3></div>
            <Show
                when=move || !rows().is_empty()
                fallback=|| view! { <p class="empty-state">"No apply runs are queued, running or paused."</p> }
            >
                <ul class="today-runs">
                    {move || {
                        rows()
                            .into_iter()
                            .map(|run| {
                                let status = run.status.as_str();
                                view! {
                                    <li class="today-run" data-status=status>
                                        <div class="today-inbox-head">
                                            <span class=format!("pill apply-st-{status}")>{status}</span>
                                            <code>{run.id}</code>
                                            <span class="kpi-sub">{run.mode}</span>
                                        </div>
                                        <p class="kpi-sub">{run.progress}</p>
                                        {(!run.last_step.is_empty()).then(|| view! { <p class="today-last-step">{run.last_step}</p> })}
                                    </li>
                                }
                            })
                            .collect_view()
                    }}
                </ul>
            </Show>
        </section>
    }
}
