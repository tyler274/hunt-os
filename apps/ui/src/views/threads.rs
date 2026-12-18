//! **Threads**: recruiter correspondence with human-gated replies.
//!
//! The view polls `ListThreads` and renders [`ThreadPage`]. Staging a reply
//! posts `DraftThreadReply`, which only ever stores a draft; approving one
//! posts `ApproveThreadReply`, which records the decision and sends nothing.
//! A company on the locked list shows `RECRUITER_LOCK` and offers neither
//! action. A static snapshot has no thread export, so the tab renders the
//! read-only note instead of failing.

use std::time::Duration;

use hunt_api::routes::{ApproveThreadReply, DraftThreadReply, ListThreads};
use hunt_api::{ApproveReplyRequest, DraftReplyRequest, HuntApiError, HuntClient, TransportKind};
use hunt_domain::events::MessageDirection;
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::browser::loopback_client;
use crate::threads::{
    approve_reply, stage_reply, thread_page, MessageView, ReplyDraft, ThreadCard, ThreadPage,
    ThreadWriteBlock, READONLY_NOTE, RECRUITER_LOCK_BADGE, RECRUITER_LOCK_CLASS,
};

/// Seconds between polls while the Threads view is visible.
pub const POLL_SECS: u64 = 15;

/// Everything one poll needs.
struct ThreadLoad {
    page: ThreadPage,
    /// Static snapshots have no server, so the composer stays closed.
    read_only: bool,
}

async fn load_threads() -> Result<ThreadLoad, HuntApiError> {
    let client = loopback_client();
    // A static snapshot publishes no thread export, so the tab renders an
    // empty, read-only page instead of reporting the missing file as a failure.
    if client.transport() == TransportKind::StaticSnapshot {
        return Ok(ThreadLoad {
            page: thread_page(&[], &[]),
            read_only: true,
        });
    }
    let threads = client.call(&ListThreads).await?;
    let locked = locked_companies(&client).await;
    Ok(ThreadLoad {
        page: thread_page(&threads, &locked),
        read_only: false,
    })
}

/// Companies whose recruiter lock is active, from the demo state. A host
/// without that route, or a snapshot, simply locks nobody.
async fn locked_companies(client: &crate::browser::BrowserClient) -> Vec<String> {
    use hunt_api::routes::GetDemoInfo;
    let Ok(demo) = client.call(&GetDemoInfo).await else {
        return Vec::new();
    };
    demo.recruiter_lock_company.into_iter().collect()
}

/// Stages one reply. The draft is saved and nothing is sent.
async fn post_draft(thread_id: &str, request: DraftReplyRequest) -> Result<(), ThreadWriteBlock> {
    loopback_client()
        .call(&DraftThreadReply {
            id: thread_id.to_owned(),
            body: request,
        })
        .await
        .map(|_| ())
        .map_err(write_block)
}

/// Approves one draft. The approval is recorded and nothing is sent.
async fn post_approval(
    thread_id: &str,
    request: ApproveReplyRequest,
) -> Result<(), ThreadWriteBlock> {
    loopback_client()
        .call(&ApproveThreadReply {
            id: thread_id.to_owned(),
            body: request,
        })
        .await
        .map(|_| ())
        .map_err(write_block)
}

/// A snapshot or a missing host is the read-only gate; every other failure
/// keeps the host's own reason.
fn write_block(err: HuntApiError) -> ThreadWriteBlock {
    match err {
        HuntApiError::ReadOnlySnapshot { .. } | HuntApiError::Transport(_) => {
            ThreadWriteBlock::ReadOnlySnapshot
        }
        other => ThreadWriteBlock::Host(other.to_string()),
    }
}

#[component]
pub fn ThreadsView(#[prop(into)] active: Signal<bool>) -> impl IntoView {
    let page = RwSignal::new(None::<ThreadPage>);
    let read_only = RwSignal::new(false);
    let load_error = RwSignal::new(None::<String>);
    let notice = RwSignal::new(None::<String>);
    let selected = RwSignal::new(None::<String>);
    let draft = RwSignal::new(ReplyDraft::default());
    let busy = RwSignal::new(false);
    let tick = RwSignal::new(0_u64);
    let in_flight = StoredValue::new(false);

    Effect::new(move || {
        tick.track();
        if !active.get() || in_flight.get_value() {
            return;
        }
        in_flight.set_value(true);
        spawn_local(async move {
            let result = load_threads().await;
            in_flight.set_value(false);
            match result {
                Ok(next) => {
                    page.set(Some(next.page));
                    read_only.set(next.read_only);
                    load_error.set(None);
                }
                // Keep the last good page on screen and say it is stale.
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
    let loaded = move || page.with(Option::is_some);
    let can_compose = move || !read_only.get();

    let select_thread = Callback::new(move |thread_id: String| {
        selected.set(Some(thread_id));
        draft.set(ReplyDraft::default());
        notice.set(None);
    });

    let on_stage = move |event: SubmitEvent| {
        event.prevent_default();
        let Some(thread_id) = selected.get_untracked() else {
            return;
        };
        let Some(card) = page.with_untracked(|page| {
            page.as_ref().and_then(|page| {
                page.cards
                    .iter()
                    .find(|card| card.thread_id == thread_id)
                    .cloned()
            })
        }) else {
            return;
        };
        if busy.get_untracked() {
            return;
        }
        let pending = draft.get_untracked();
        match stage_reply(&pending, &card, read_only.get_untracked()) {
            Err(block) => notice.set(Some(block.message().to_owned())),
            Ok(request) => {
                busy.set(true);
                spawn_local(async move {
                    let result = post_draft(&card.thread_id, request).await;
                    busy.set(false);
                    match result {
                        Ok(()) => {
                            draft.set(ReplyDraft::default());
                            notice.set(Some(
                                "Draft saved. Nothing was sent; a person still has to approve it."
                                    .to_owned(),
                            ));
                            refresh();
                        }
                        Err(block) => notice.set(Some(block.message().to_owned())),
                    }
                });
            }
        }
    };

    let on_approve = Callback::new(move |message_id: String| {
        let Some(card) = page.with_untracked(|page| {
            page.as_ref()
                .and_then(|page| {
                    page.cards
                        .iter()
                        .find(|card| card.offers_approval())
                        .cloned()
                })
                .filter(|card| {
                    card.messages
                        .iter()
                        .any(|message| message.id == message_id && message.can_approve())
                })
        }) else {
            return;
        };
        if busy.get_untracked() {
            return;
        }
        match approve_reply(&card, &message_id, read_only.get_untracked()) {
            Err(block) => notice.set(Some(block.message().to_owned())),
            Ok(request) => {
                busy.set(true);
                spawn_local(async move {
                    let result = post_approval(&card.thread_id, request).await;
                    busy.set(false);
                    match result {
                        Ok(()) => {
                            notice.set(Some("Reply approved. It has not been sent.".to_owned()));
                            refresh();
                        }
                        Err(block) => notice.set(Some(block.message().to_owned())),
                    }
                });
            }
        }
    });

    view! {
        <div class="ledger-card" data-testid="threads-view">
            <div class="card-head">
                <p class="card-desc">
                    "Recruiter threads. Staging a reply saves a draft, and approving one sends nothing."
                </p>
            </div>
            <Show when=move || read_only.get()>
                <p class="readonly-note">{READONLY_NOTE}</p>
            </Show>
            <Show when=move || load_error.get().is_some()>
                <p class="form-error" role="alert">
                    {move || load_error.get().unwrap_or_default()}
                </p>
            </Show>
            <Show when=move || notice.get().is_some()>
                <p class="form-note" role="status">
                    {move || notice.get().unwrap_or_default()}
                </p>
            </Show>
            <Show
                when=loaded
                fallback=|| view! { <p class="card-desc">"Loading threads…"</p> }
            >
                <div class="vault-list">
                    <For
                        each=move || page.get().map(|page| page.cards).unwrap_or_default()
                        key=|card| card.thread_id.clone()
                        let:card
                    >
                        <ThreadCardView
                            card=card
                            selected=selected
                            read_only=read_only
                            on_select=select_thread
                            on_approve=on_approve
                        />
                    </For>
                </div>
            </Show>
            <Show when=move || {
                selected.get().is_some() && can_compose() && !card_locked(page, selected)
            }>
                <form class="draft-composer" on:submit=on_stage>
                    <div class="draft-composer-head">
                        <span class="draft-composer-title">"Stage a reply"</span>
                        <span class="safety-pill-amber">"Draft only — nothing is sent"</span>
                    </div>
                    <div class="draft-form">
                        <label>
                            "Subject"
                            <input
                                class="draft-input"
                                type="text"
                                prop:value=move || draft.with(|draft| draft.subject.clone())
                                on:input=move |event| {
                                    draft.update(|draft| draft.set_subject(event_target_value(&event)))
                                }
                            />
                        </label>
                        <label>
                            "Reply"
                            <textarea
                                class="draft-textarea"
                                prop:value=move || draft.with(|draft| draft.body.clone())
                                on:input=move |event| {
                                    draft.update(|draft| draft.set_body(event_target_value(&event)))
                                }
                            />
                        </label>
                        <div class="draft-actions">
                            <button class="btn btn-primary btn-sm" type="submit" disabled=move || busy.get()>
                                "Save draft"
                            </button>
                        </div>
                    </div>
                </form>
            </Show>
        </div>
    }
}

fn card_locked(page: RwSignal<Option<ThreadPage>>, selected: RwSignal<Option<String>>) -> bool {
    let Some(thread_id) = selected.get() else {
        return false;
    };
    page.with(|page| {
        page.as_ref().is_some_and(|page| {
            page.cards
                .iter()
                .any(|card| card.thread_id == thread_id && card.recruiter_locked)
        })
    })
}

#[component]
fn ThreadCardView(
    card: ThreadCard,
    selected: RwSignal<Option<String>>,
    read_only: RwSignal<bool>,
    on_select: Callback<String>,
    on_approve: Callback<String>,
) -> impl IntoView {
    let thread_id = card.thread_id.clone();
    let thread_id_for_class = thread_id.clone();
    let locked = card.recruiter_locked;
    let offers_approval = card.offers_approval();
    view! {
        <article
            class=move || {
                let chosen = selected.get().as_deref() == Some(thread_id_for_class.as_str());
                if chosen {
                    "vault-item thread-card is-selectable is-selected"
                } else {
                    "vault-item thread-card is-selectable"
                }
            }
            on:click=move |_| on_select.run(thread_id.clone())
        >
            <div class="vault-item-head">
                <div>
                    <p class="vault-item-title">{card.subject.clone()}</p>
                    <p class="vault-item-meta">
                        {card.company.clone()}
                        " · "
                        {card.counterpart.clone()}
                        " · "
                        {card.last_activity.clone()}
                    </p>
                </div>
                <div class="thread-head-actions">
                    <span class="chip">{card.channel.as_str().to_owned()}</span>
                    <Show when=move || locked>
                        <span class=RECRUITER_LOCK_CLASS>{RECRUITER_LOCK_BADGE}</span>
                    </Show>
                </div>
            </div>
            <div class="vault-thread">
                {card
                    .messages
                    .iter()
                    .cloned()
                    .map(|message| {
                        view! {
                            <MessageRow
                                message=message
                                offers_approval=offers_approval && !read_only.get_untracked()
                                on_approve=on_approve
                            />
                        }
                    })
                    .collect_view()}
            </div>
        </article>
    }
}

#[component]
fn MessageRow(
    message: MessageView,
    offers_approval: bool,
    on_approve: Callback<String>,
) -> impl IntoView {
    let can_approve = message.can_approve() && offers_approval;
    let badge = message.badge_class();
    let state_label = message.state_label();
    let outbound = message.direction == MessageDirection::Outbound;
    let sender = message.sender;
    let timestamp = message.timestamp;
    let body = message.body;
    let message_id = StoredValue::new(message.id);
    let subject = StoredValue::new(message.subject);
    view! {
        <div class="vault-msg vault-msg-row">
            <div class="vault-msg-head">
                <span class="vault-msg-sender">{sender}</span>
                <span class=badge>{state_label}</span>
                <span class="vault-msg-time">{timestamp}</span>
            </div>
            <Show when=move || subject.with_value(Option::is_some)>
                <p class="vault-msg-subject">
                    {move || subject.with_value(|subject| subject.clone().unwrap_or_default())}
                </p>
            </Show>
            <p class=move || if outbound { "vault-msg-body outbound" } else { "vault-msg-body" }>
                {body}
            </p>
            <Show when=move || can_approve>
                <button
                    class="btn btn-primary btn-sm approve-draft-btn"
                    type="button"
                    on:click=move |event| {
                        event.stop_propagation();
                        on_approve.run(message_id.get_value());
                    }
                >
                    "Approve draft"
                </button>
            </Show>
        </div>
    }
}
