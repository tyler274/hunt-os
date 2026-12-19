//! **Fundraising**: researched firms, sourced contact routes, and unsent drafts.
//!
//! Firms load through [`ListFundraising`]. Staging a draft posts
//! [`SaveFundraisingDraft`] and never sends it. Approval is a separate operator
//! step recorded in this session; HuntOS still sends nothing. A firm whose name
//! matches a recruiter lock or a rolling cap shows `RECRUITER_LOCK` or
//! `POLICY_CAP_EXCEEDED` and cannot stage or approve a draft. A static snapshot
//! or a missing host shows exported firms read-only and drops private drafts.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use hunt_api::routes::{
    GetDemoInfo, ImportFundraising, ListFundraising, SaveFundraisingDraft, UpdateFundraisingFirm,
};
use hunt_api::{HuntApiError, HuntClient, TransportKind};
use hunt_domain::{slugify_company, CompanySlug, FundraisingStage, OutreachChannel};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;

use crate::browser::loopback_client;
use crate::fundraising::{
    can_approve_draft, channel_label, draft_clipboard, empty_page, filter_firms,
    firm_patch_payload, page_from_json, save_draft_payload, stage_label, DraftApproval,
    FirmPatchInput, FundraisingFilter, FundraisingFirmCard, FundraisingPage, IntroDraftCard,
    APPROVED_NOTE, LOCAL_ONLY_NOTE, UNSENT_NOTE,
};
use crate::ledger::PolicyBlock;

/// Seconds between polls while the Fundraising tab is visible.
pub const POLL_SECS: u64 = 30;

#[derive(Clone, Default)]
struct DraftEdit {
    subject: String,
    body: String,
}

#[derive(Clone, Default)]
struct FirmEdit {
    stage: String,
    preferred_channel: String,
    follow_up_on: String,
    next_action: String,
    do_not_contact: String,
    notes: String,
}

fn missing_host(error: &HuntApiError) -> bool {
    matches!(
        error,
        HuntApiError::ReadOnlySnapshot { .. }
            | HuntApiError::Transport(_)
            | HuntApiError::Http {
                status: 0 | 404 | 502 | 503,
                ..
            }
    )
}

fn slugs(names: &[String]) -> Vec<CompanySlug> {
    names
        .iter()
        .filter_map(|name| slugify_company(name).ok())
        .collect()
}

fn draft_key(firm_id: &str, channel: OutreachChannel) -> String {
    format!("{firm_id}:{}", channel.as_str())
}

fn firm_edit_from(card: &FundraisingFirmCard) -> FirmEdit {
    FirmEdit {
        stage: card.stage.as_str().to_owned(),
        preferred_channel: card
            .preferred_channel
            .map(|channel| channel.as_str().to_owned())
            .unwrap_or_default(),
        follow_up_on: card.follow_up_on.clone().unwrap_or_default(),
        next_action: card.next_action.clone(),
        do_not_contact: if card.suppressed {
            card.suppression_reason.clone()
        } else {
            String::new()
        },
        notes: card.notes.clone(),
    }
}

fn draft_channels(card: &FundraisingFirmCard) -> Vec<OutreachChannel> {
    let mut channels = Vec::new();
    for draft in &card.drafts {
        if !channels.contains(&draft.channel) {
            channels.push(draft.channel);
        }
    }
    for contact in &card.contacts {
        if !channels.contains(&contact.channel) {
            channels.push(contact.channel);
        }
    }
    channels
}

fn existing_draft(card: &FundraisingFirmCard, channel: OutreachChannel) -> IntroDraftCard {
    card.drafts
        .iter()
        .find(|draft| draft.channel == channel)
        .cloned()
        .unwrap_or(IntroDraftCard {
            channel,
            channel_label: channel_label(channel).to_owned(),
            subject: String::new(),
            body: String::new(),
            updated_at: String::new(),
            approval: DraftApproval::Staged,
        })
}

fn copy_text(text: String, feedback: RwSignal<Option<(String, bool)>>) {
    spawn_local(async move {
        let Some(window) = web_sys::window() else {
            feedback.set(Some((
                "Clipboard write was blocked by browser permissions.".to_owned(),
                true,
            )));
            return;
        };
        let promise = window.navigator().clipboard().write_text(&text);
        match wasm_bindgen_futures::JsFuture::from(promise).await {
            Ok(_) => feedback.set(Some((
                "Copied. Review and send it yourself outside HuntOS.".to_owned(),
                false,
            ))),
            Err(_) => feedback.set(Some((
                "Clipboard write was blocked by browser permissions.".to_owned(),
                true,
            ))),
        }
    });
}

fn read_json_file(file: web_sys::File, on_text: impl Fn(String) + 'static) {
    let Ok(reader) = web_sys::FileReader::new() else {
        return;
    };
    let reader_for_load = reader.clone();
    let on_load = Closure::once(move |_: web_sys::Event| {
        if let Ok(text) = reader_for_load.result() {
            if let Some(source) = text.as_string() {
                on_text(source);
            }
        }
    });
    reader.set_onload(Some(on_load.as_ref().unchecked_ref()));
    on_load.forget();
    let _ = reader.read_as_text(&file);
}

async fn load_demo_slugs() -> (Vec<CompanySlug>, Vec<CompanySlug>) {
    let Ok(info) = loopback_client().call(&GetDemoInfo).await else {
        return (Vec::new(), Vec::new());
    };
    let locked = info.recruiter_lock_company.into_iter().collect::<Vec<_>>();
    let capped = info.cap_company.into_iter().collect::<Vec<_>>();
    (slugs(&locked), slugs(&capped))
}

async fn load_fundraising() -> Result<(FundraisingPage, bool), HuntApiError> {
    let client = loopback_client();
    let snapshot = client.transport() == TransportKind::StaticSnapshot;
    if snapshot {
        return Ok((static_page_from_client(&client).await, true));
    }
    match client.call(&ListFundraising).await {
        Ok(value) => {
            let (locked, capped) = load_demo_slugs().await;
            let page = page_from_json(&value, &locked, &capped, true).map_err(|message| {
                HuntApiError::Decode {
                    what: "list_fundraising",
                    message,
                }
            })?;
            Ok((page, false))
        }
        Err(error) if missing_host(&error) => Ok((static_page_from_client(&client).await, true)),
        Err(error) => Err(error),
    }
}

/// A snapshot or missing host may still expose a public firm list. Private
/// drafts stay off that page.
async fn static_page_from_client(client: &crate::browser::BrowserClient) -> FundraisingPage {
    match client.call(&ListFundraising).await {
        Ok(value) => page_from_json(&value, &[], &[], false).unwrap_or_else(|_| empty_page()),
        Err(_) => empty_page(),
    }
}

fn import_report(value: &Value) -> String {
    let report = value.get("report").unwrap_or(value);
    let n = |key: &str| report.get(key).and_then(Value::as_u64).unwrap_or(0);
    format!(
        "Imported {} firms: {} new, {} updated, {} unchanged, {} contacts added, {} drafts added, {} edited drafts kept.",
        n("firms_in_file"),
        n("inserted"),
        n("updated"),
        n("unchanged"),
        n("contacts_added"),
        n("drafts_added"),
        n("drafts_kept"),
    )
}

/// The Fundraising tab. `active` is true while its panel is the selected one.
#[component]
pub fn FundraisingView(#[prop(into)] active: Signal<bool>) -> impl IntoView {
    let page = RwSignal::new(empty_page());
    let read_only = RwSignal::new(false);
    let loaded = RwSignal::new(false);
    let load_error = RwSignal::new(None::<String>);
    let feedback = RwSignal::new(None::<(String, bool)>);
    let busy = RwSignal::new(false);
    let query = RwSignal::new(String::new());
    let filter = RwSignal::new(FundraisingFilter::All);
    let dirty = RwSignal::new(HashSet::<String>::new());
    let draft_edits = RwSignal::new(HashMap::<String, DraftEdit>::new());
    let firm_edits = RwSignal::new(HashMap::<String, FirmEdit>::new());
    let approvals = RwSignal::new(HashSet::<String>::new());
    let tick = RwSignal::new(0_u64);
    let in_flight = StoredValue::new(false);

    let visible = Memo::new(move |_| {
        page.with(|loaded| {
            filter_firms(&loaded.firms, &query.get(), filter.get())
                .into_iter()
                .cloned()
                .collect::<Vec<_>>()
        })
    });

    let apply_page = move |next: FundraisingPage, snapshot: bool| {
        let keep_dirty = !dirty.get_untracked().is_empty();
        if !keep_dirty {
            draft_edits.set(HashMap::new());
            firm_edits.set(HashMap::new());
        }
        page.set(next);
        read_only.set(snapshot);
        loaded.set(true);
        load_error.set(None);
    };

    Effect::new(move |_| {
        tick.track();
        if !active.get() || in_flight.get_value() {
            return;
        }
        in_flight.set_value(true);
        spawn_local(async move {
            let result = load_fundraising().await;
            in_flight.set_value(false);
            match result {
                Ok((next, snapshot)) => apply_page(next, snapshot),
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

    let mark_dirty = move |firm_id: String| {
        dirty.update(|ids| {
            ids.insert(firm_id);
        });
    };

    let import_file = move |event: leptos::ev::Event| {
        if read_only.get_untracked() || busy.get_untracked() {
            return;
        }
        let Some(input) = event
            .target()
            .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
        else {
            return;
        };
        let Some(files) = input.files() else {
            return;
        };
        let Some(file) = files.get(0) else {
            return;
        };
        busy.set(true);
        read_json_file(file, move |text| {
            spawn_local(async move {
                let parsed = match serde_json::from_str::<Value>(&text) {
                    Ok(value) => value,
                    Err(error) => {
                        feedback.set(Some((
                            format!("Import rejected, nothing was saved: {error}"),
                            true,
                        )));
                        busy.set(false);
                        return;
                    }
                };
                match loopback_client().call(&ImportFundraising(parsed)).await {
                    Ok(body) => {
                        dirty.set(HashSet::new());
                        feedback.set(Some((import_report(&body), false)));
                        tick.update(|n| *n = n.wrapping_add(1));
                    }
                    Err(error) => feedback.set(Some((
                        format!("Import rejected, nothing was saved: {error}"),
                        true,
                    ))),
                }
                busy.set(false);
            });
        });
        input.set_value("");
    };

    let save_firm = Callback::new(move |firm_id: String| {
        if busy.get_untracked() {
            return;
        }
        let Some(card) = page
            .get_untracked()
            .firms
            .into_iter()
            .find(|firm| firm.id == firm_id)
        else {
            return;
        };
        let edit = firm_edits
            .get_untracked()
            .get(&firm_id)
            .cloned()
            .unwrap_or_else(|| firm_edit_from(&card));
        let stage = FundraisingStage::parse(&edit.stage).unwrap_or(card.stage);
        let preferred_channel = if edit.preferred_channel.trim().is_empty() {
            None
        } else {
            OutreachChannel::parse(&edit.preferred_channel).ok()
        };
        let follow_up_on = {
            let day = edit.follow_up_on.trim();
            if day.is_empty() {
                None
            } else {
                Some(day.to_owned())
            }
        };
        let do_not_contact = {
            let reason = edit.do_not_contact.trim();
            if reason.is_empty() {
                None
            } else {
                Some(reason.to_owned())
            }
        };
        let patch = FirmPatchInput {
            stage,
            preferred_channel,
            follow_up_on,
            next_action: edit.next_action,
            do_not_contact,
            notes: edit.notes,
        };
        let body = match firm_patch_payload(&patch, &card, read_only.get_untracked()) {
            Ok(body) => body,
            Err(block) => {
                feedback.set(Some((block.message(), true)));
                return;
            }
        };
        busy.set(true);
        spawn_local(async move {
            match loopback_client()
                .call(&UpdateFundraisingFirm {
                    id: firm_id.clone(),
                    body,
                })
                .await
            {
                Ok(_) => {
                    dirty.update(|ids| {
                        ids.remove(&firm_id);
                    });
                    feedback.set(Some(("Saved. Nothing was sent.".to_owned(), false)));
                    tick.update(|n| *n = n.wrapping_add(1));
                }
                Err(error) => feedback.set(Some((format!("Not saved: {error}"), true))),
            }
            busy.set(false);
        });
    });

    let save_draft = Callback::new(move |(firm_id, channel): (String, OutreachChannel)| {
        if busy.get_untracked() {
            return;
        }
        let Some(card) = page
            .get_untracked()
            .firms
            .into_iter()
            .find(|firm| firm.id == firm_id)
        else {
            return;
        };
        let key = draft_key(&firm_id, channel);
        let edit = draft_edits
            .get_untracked()
            .get(&key)
            .cloned()
            .unwrap_or_else(|| {
                let draft = existing_draft(&card, channel);
                DraftEdit {
                    subject: draft.subject,
                    body: draft.body,
                }
            });
        let body = match save_draft_payload(
            channel,
            &edit.subject,
            &edit.body,
            &card,
            read_only.get_untracked(),
        ) {
            Ok(body) => body,
            Err(block) => {
                feedback.set(Some((block.message(), true)));
                return;
            }
        };
        busy.set(true);
        spawn_local(async move {
            match loopback_client()
                .call(&SaveFundraisingDraft {
                    id: firm_id.clone(),
                    body,
                })
                .await
            {
                Ok(_) => {
                    dirty.update(|ids| {
                        ids.remove(&firm_id);
                    });
                    approvals.update(|keys| {
                        keys.remove(&key);
                    });
                    feedback.set(Some((UNSENT_NOTE.to_owned(), false)));
                    tick.update(|n| *n = n.wrapping_add(1));
                }
                Err(error) => feedback.set(Some((format!("Draft not saved: {error}"), true))),
            }
            busy.set(false);
        });
    });

    let approve_draft = Callback::new(move |(firm_id, channel): (String, OutreachChannel)| {
        let Some(card) = page
            .get_untracked()
            .firms
            .into_iter()
            .find(|firm| firm.id == firm_id)
        else {
            return;
        };
        let key = draft_key(&firm_id, channel);
        let edit = draft_edits
            .get_untracked()
            .get(&key)
            .cloned()
            .unwrap_or_else(|| {
                let draft = existing_draft(&card, channel);
                DraftEdit {
                    subject: draft.subject,
                    body: draft.body,
                }
            });
        let mut draft = existing_draft(&card, channel);
        draft.subject = edit.subject;
        draft.body = edit.body;
        match can_approve_draft(&card, &draft, read_only.get_untracked()) {
            Ok(()) => {
                approvals.update(|keys| {
                    keys.insert(key);
                });
                feedback.set(Some((APPROVED_NOTE.to_owned(), false)));
            }
            Err(block) => feedback.set(Some((block.message(), true))),
        }
    });

    view! {
        <div class="fundraising-stack" data-testid="fundraising-view">
            <div class="card-head">
                <p class="card-desc">
                    "Researched firms, sourced contact routes and unsent introductions. Review, copy and send outside HuntOS yourself."
                </p>
                <span class="safety-pill-amber">"Private local SQLite — nothing is sent from HuntOS"</span>
            </div>

            <div class="answers-stats-strip" aria-label="Fundraising summary">
                <span id="fund-stat-total" class="pill tabular">
                    {move || format!("Firms: {}", page.get().summary.total)}
                </span>
                <span id="fund-stat-shortlisted" class="pill tabular">
                    {move || format!("Shortlisted: {}", page.get().summary.shortlisted)}
                </span>
                <span id="fund-stat-ready" class="pill swarm-pill-connected tabular">
                    {move || format!("Draft ready: {}", page.get().summary.draft_ready)}
                </span>
                <span id="fund-stat-contacted" class="pill tabular">
                    {move || format!("Contacted: {}", page.get().summary.contacted)}
                </span>
                <span id="fund-stat-due" class="pill tabular">
                    {move || format!("Follow-ups due: {}", page.get().summary.follow_ups_due)}
                </span>
                <span id="fund-stat-missing" class="pill tabular">
                    {move || format!("Missing channel: {}", page.get().summary.missing_channel)}
                </span>
                <span id="fund-stat-dnc" class="pill tabular">
                    {move || format!("Do not contact: {}", page.get().summary.do_not_contact)}
                </span>
            </div>

            <div
                id="fund-static-notice"
                class="info-callout"
                class:hidden=move || !read_only.get()
                role="note"
            >
                <div class="info-callout-title">"Fundraising Is Local-Only"</div>
                <p class="card-desc">{LOCAL_ONLY_NOTE}</p>
            </div>

            <Show when=move || load_error.get().is_some()>
                <div class="banner" role="alert">
                    {move || {
                        format!(
                            "Could not load fundraising workspace: {}.",
                            load_error.get().unwrap_or_default()
                        )
                    }}
                </div>
            </Show>

            <div
                id="fund-feedback"
                class="vault-feedback"
                class:hidden=move || feedback.get().is_none()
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

            <div id="fund-live-wrap" class="answers-live-wrap" class:hidden=move || read_only.get()>
                <div class="answers-toolbar">
                    <input
                        id="fund-search"
                        class="search-input"
                        type="search"
                        placeholder="Filter by firm, thesis, partner or location…"
                        autocomplete="off"
                        spellcheck="false"
                        prop:value=move || query.get()
                        on:input=move |event| query.set(event_target_value(&event))
                    />
                    <div class="select-row">
                        <select
                            id="fund-stage-filter"
                            aria-label="Filter firms by stage"
                            on:change=move |event| {
                                filter.set(FundraisingFilter::parse(&event_target_value(&event)));
                            }
                        >
                            <option value="all">"All Stages"</option>
                            {FundraisingStage::ALL
                                .into_iter()
                                .map(|stage| {
                                    view! { <option value=stage.as_str()>{stage_label(stage)}</option> }
                                })
                                .collect_view()}
                            <option value="follow_up_due">"Follow-up due"</option>
                            <option value="do_not_contact">"Do not contact"</option>
                        </select>
                    </div>
                    <label class="btn btn-sm fund-import-label" for="fund-import-file">
                        "Import research JSON"
                    </label>
                    <input
                        id="fund-import-file"
                        class="visually-hidden"
                        type="file"
                        accept="application/json,.json"
                        disabled=move || busy.get()
                        on:change=import_file
                    />
                </div>
            </div>

            <div id="fund-firm-list" class="fund-firm-list">
                <FirmList
                    firms=visible
                    total=Signal::derive(move || page.get().firms.len())
                    loaded=loaded
                    read_only=read_only
                    busy=busy
                    draft_edits=draft_edits
                    firm_edits=firm_edits
                    approvals=approvals
                    on_dirty=Callback::new(mark_dirty)
                    on_save_firm=save_firm
                    on_save_draft=save_draft
                    on_approve=approve_draft
                    on_copy=Callback::new(move |text: String| copy_text(text, feedback))
                />
            </div>
        </div>
    }
}

#[component]
fn FirmList(
    firms: Memo<Vec<FundraisingFirmCard>>,
    total: Signal<usize>,
    loaded: RwSignal<bool>,
    read_only: RwSignal<bool>,
    busy: RwSignal<bool>,
    draft_edits: RwSignal<HashMap<String, DraftEdit>>,
    firm_edits: RwSignal<HashMap<String, FirmEdit>>,
    approvals: RwSignal<HashSet<String>>,
    on_dirty: Callback<String>,
    on_save_firm: Callback<String>,
    on_save_draft: Callback<(String, OutreachChannel)>,
    on_approve: Callback<(String, OutreachChannel)>,
    on_copy: Callback<String>,
) -> impl IntoView {
    view! {
        <Show
            when=move || loaded.get()
            fallback=|| view! { <div class="vault-item">"Loading fundraising workspace…"</div> }
        >
            <Show
                when=move || !firms.get().is_empty()
                fallback=move || {
                    let empty = if read_only.get() {
                        "No exported firms in this snapshot."
                    } else if total.get() == 0 {
                        "No firms yet. Import a research JSON file to begin."
                    } else {
                        "No firms match this filter."
                    };
                    view! { <div class="vault-item">{empty}</div> }
                }
            >
                <For
                    each=move || firms.get()
                    key=|card| card.id.clone()
                    children=move |card| {
                        view! {
                            <FirmCard
                                card=card
                                read_only=read_only
                                busy=busy
                                draft_edits=draft_edits
                                firm_edits=firm_edits
                                approvals=approvals
                                on_dirty=on_dirty
                                on_save_firm=on_save_firm
                                on_save_draft=on_save_draft
                                on_approve=on_approve
                                on_copy=on_copy
                            />
                        }
                    }
                />
            </Show>
        </Show>
    }
}

#[component]
fn FirmCard(
    card: FundraisingFirmCard,
    read_only: RwSignal<bool>,
    busy: RwSignal<bool>,
    draft_edits: RwSignal<HashMap<String, DraftEdit>>,
    firm_edits: RwSignal<HashMap<String, FirmEdit>>,
    approvals: RwSignal<HashSet<String>>,
    on_dirty: Callback<String>,
    on_save_firm: Callback<String>,
    on_save_draft: Callback<(String, OutreachChannel)>,
    on_approve: Callback<(String, OutreachChannel)>,
    on_copy: Callback<String>,
) -> impl IntoView {
    let firm_id = card.id.clone();
    let blocked = card.blocked();
    let writes_disabled = blocked || card.suppressed;
    let block_class = card.block.map(|block| match block {
        PolicyBlock::RecruiterLock => "policy-blocked_recruiter_lock",
        PolicyBlock::CapExceeded => "policy-blocked_rolling_cap",
    });
    let block_code = card.block.map(PolicyBlock::code);
    let card_class = {
        let mut class = String::from("fund-card");
        if card.suppressed {
            class.push_str(" is-suppressed");
        }
        if card.follow_up_due {
            class.push_str(" is-due");
        }
        class
    };
    let channels = draft_channels(&card);
    let contact_channels: Vec<OutreachChannel> = {
        let mut seen = Vec::new();
        for contact in &card.contacts {
            if !seen.contains(&contact.channel) {
                seen.push(contact.channel);
            }
        }
        seen
    };
    let website_url = card.website_url.clone();
    let website = card.website.clone();
    let last_contact = card.last_contact.clone();
    let preferred = card.preferred_channel;
    let firm_name = card.name.clone();

    view! {
        <article class=card_class>
            <div class="fund-card-head">
                <span class="fund-card-title">{card.name.clone()}</span>
                <div class="fund-badges">
                    <span class="fund-stage">{card.stage_label.clone()}</span>
                    <span class="chip">{format!("Channel: {}", card.channel_label)}</span>
                    <span class="chip">{format!("Last contact: {last_contact}")}</span>
                    {card.preferred_channel.map(|channel| {
                        view! {
                            <span class="chip">{format!("Preferred: {}", channel_label(channel))}</span>
                        }
                    })}
                    {card.follow_up_due.then(|| {
                        let day = card.follow_up_on.clone().unwrap_or_default();
                        view! { <span class="fund-due">{format!("Follow up {day}")}</span> }
                    })}
                    {card.suppressed.then(|| view! { <span class="fund-dnc">"Do not contact"</span> })}
                    {card.missing_channel.then(|| view! { <span class="fund-due">"Missing channel"</span> })}
                    {block_code.map(|code| {
                        view! { <span class=block_class.unwrap_or_default()>{code}</span> }
                    })}
                </div>
            </div>

            {card.suppressed.then(|| {
                view! {
                    <p class="fund-field">
                        <strong>"Do-not-contact reason: "</strong>
                        {card.suppression_reason.clone()}
                    </p>
                }
            })}
            {(!website.is_empty()).then(|| {
                let href = website_url.clone();
                let label = website.clone();
                view! {
                    <p class="fund-field">
                        <strong>"Website: "</strong>
                        {match href {
                            Some(url) => view! {
                                <a class="link-a" href=url target="_blank" rel="noopener noreferrer">{label}</a>
                            }.into_any(),
                            None => view! { <span>{label}</span> }.into_any(),
                        }}
                    </p>
                }
            })}
            {(!card.location.is_empty()).then(|| field("Location", card.location.clone()))}
            {(!card.stage_focus.is_empty()).then(|| field("Stage focus", card.stage_focus.clone()))}
            {(!card.thesis.is_empty()).then(|| field("Thesis", card.thesis.clone()))}
            {(!card.fit.is_empty()).then(|| field("Fit", card.fit.clone()))}
            {(!card.caveat.is_empty()).then(|| field("Caveat", card.caveat.clone()))}
            {card.verified_on.clone().map(|day| field("Verified", day))}
            {(!card.next_action.is_empty()).then(|| field("Next action", card.next_action.clone()))}

            <details class="fund-section" open=true>
                <summary>{format!("Contacts ({})", card.contacts.len())}</summary>
                <ul class="fund-list">
                    {if card.contacts.is_empty() {
                        view! { <li>"No published contact route recorded."</li> }.into_any()
                    } else {
                        card.contacts
                            .iter()
                            .map(|contact| {
                                let title = if contact.title.is_empty() {
                                    String::new()
                                } else {
                                    format!(", {}", contact.title)
                                };
                                let route = contact.route.clone();
                                let route_url = contact.route_url.clone();
                                let source = contact.source_url.clone();
                                let source_href = contact.source_href.clone();
                                let email = contact.channel == OutreachChannel::Email;
                                view! {
                                    <li>
                                        {format!(
                                            "{}{} · {}: ",
                                            contact.name, title, contact.channel_label
                                        )}
                                        {if email {
                                            view! { <span class="chip">{route.clone()}</span> }.into_any()
                                        } else {
                                            match route_url {
                                                Some(url) => view! {
                                                    <a class="link-a" href=url target="_blank" rel="noopener noreferrer">{route.clone()}</a>
                                                }.into_any(),
                                                None => view! { <span>{route.clone()}</span> }.into_any(),
                                            }
                                        }}
                                        {format!(" · verified {} · ", contact.verified_on)}
                                        {match source_href {
                                            Some(url) => view! {
                                                <a class="link-a" href=url target="_blank" rel="noopener noreferrer">"source"</a>
                                            }.into_any(),
                                            None => view! { <span>{source}</span> }.into_any(),
                                        }}
                                    </li>
                                }
                            })
                            .collect_view()
                            .into_any()
                    }}
                </ul>
            </details>

            {(!card.sources.is_empty()).then(|| {
                let sources = card.sources.clone();
                view! {
                    <details class="fund-section" open=true>
                        <summary>{format!("Sources ({})", sources.len())}</summary>
                        <ul class="fund-list">
                            {sources
                                .into_iter()
                                .map(|source| {
                                    let label = source.label.clone();
                                    match source.href {
                                        Some(url) => view! {
                                            <li>
                                                <a class="link-a" href=url target="_blank" rel="noopener noreferrer">{label}</a>
                                            </li>
                                        }.into_any(),
                                        None => view! { <li>{label}</li> }.into_any(),
                                    }
                                })
                                .collect_view()}
                        </ul>
                    </details>
                }
            })}

            <details class="fund-section" open=true>
                <summary>{format!("Unsent drafts ({})", card.drafts.len())}</summary>
                {if channels.is_empty() {
                    view! { <p class="fund-field">"Add a sourced contact route before drafting."</p> }.into_any()
                } else {
                    channels
                        .into_iter()
                        .map(|channel| {
                            let draft = existing_draft(&card, channel);
                            let key = draft_key(&firm_id, channel);
                            let preferred_box = preferred == Some(channel);
                            let box_class = if preferred_box {
                                "fund-draft is-preferred"
                            } else {
                                "fund-draft"
                            };
                            let label = if preferred_box {
                                format!("{} draft (preferred)", channel_label(channel))
                            } else {
                                format!("{} draft", channel_label(channel))
                            };
                            let subject_label = format!("{firm_name} {} subject", channel.as_str());
                            let body_label = format!("{firm_name} {} draft body", channel.as_str());
                            let key_for_subject = key.clone();
                            let key_for_subject_input = key.clone();
                            let key_for_body = key.clone();
                            let key_for_body_input = key.clone();
                            let key_for_copy = key.clone();
                            let key_for_approve = key.clone();
                            let firm_for_dirty = firm_id.clone();
                            let firm_for_body = firm_id.clone();
                            let firm_for_save = firm_id.clone();
                            let firm_for_approve = firm_id.clone();
                            let initial_subject = draft.subject.clone();
                            let initial_subject_for_body = draft.subject.clone();
                            let initial_body = draft.body.clone();
                            let initial_body_for_subject = draft.body.clone();
                            view! {
                                <div class=box_class>
                                    <span class="field-label">{label}</span>
                                    <input
                                        class="search-input discover-input"
                                        type="text"
                                        placeholder="Subject"
                                        aria-label=subject_label
                                        prop:value=move || {
                                            draft_edits
                                                .get()
                                                .get(&key_for_subject)
                                                .map(|edit| edit.subject.clone())
                                                .unwrap_or_else(|| initial_subject.clone())
                                        }
                                        disabled=move || read_only.get()
                                        on:input=move |event| {
                                            let value = event_target_value(&event);
                                            draft_edits.update(|map| {
                                                map.entry(key_for_subject_input.clone())
                                                    .or_insert_with(|| DraftEdit {
                                                        subject: String::new(),
                                                        body: initial_body_for_subject.clone(),
                                                    })
                                                    .subject = value;
                                            });
                                            on_dirty.run(firm_for_dirty.clone());
                                        }
                                    />
                                    <textarea
                                        class="draft-textarea"
                                        rows="6"
                                        aria-label=body_label
                                        prop:value=move || {
                                            draft_edits
                                                .get()
                                                .get(&key_for_body)
                                                .map(|edit| edit.body.clone())
                                                .unwrap_or_else(|| initial_body.clone())
                                        }
                                        disabled=move || read_only.get()
                                        on:input=move |event| {
                                            let value = event_target_value(&event);
                                            draft_edits.update(|map| {
                                                map.entry(key_for_body_input.clone())
                                                    .or_insert_with(|| DraftEdit {
                                                        subject: initial_subject_for_body.clone(),
                                                        body: String::new(),
                                                    })
                                                    .body = value;
                                            });
                                            on_dirty.run(firm_for_body.clone());
                                        }
                                    ></textarea>
                                    <div class="inline-actions">
                                        <button
                                            class="btn btn-sm"
                                            type="button"
                                            on:click=move |_| {
                                                let edit = draft_edits
                                                    .get_untracked()
                                                    .get(&key_for_copy)
                                                    .cloned()
                                                    .unwrap_or(DraftEdit {
                                                        subject: draft.subject.clone(),
                                                        body: draft.body.clone(),
                                                    });
                                                on_copy.run(draft_clipboard(&edit.subject, &edit.body));
                                            }
                                        >
                                            "Copy"
                                        </button>
                                        <button
                                            class="btn btn-primary btn-sm"
                                            type="button"
                                            disabled=move || {
                                                read_only.get() || writes_disabled || busy.get()
                                            }
                                            on:click=move |_| on_save_draft.run((firm_for_save.clone(), channel))
                                        >
                                            "Save draft"
                                        </button>
                                        <button
                                            class="btn btn-sm"
                                            type="button"
                                            disabled=move || {
                                                read_only.get() || writes_disabled || busy.get()
                                            }
                                            on:click=move |_| on_approve.run((firm_for_approve.clone(), channel))
                                        >
                                            "Approve draft"
                                        </button>
                                    </div>
                                    <Show when=move || approvals.get().contains(&key_for_approve)>
                                        <p class="fund-field">{APPROVED_NOTE}</p>
                                    </Show>
                                </div>
                            }
                        })
                        .collect_view()
                        .into_any()
                }}
            </details>

            <div class="fund-controls">
                <label class="discover-field">
                    <span class="field-label">"Stage"</span>
                    <select
                        class="discover-select"
                        disabled=move || read_only.get() || blocked
                        prop:value={
                            let id = firm_id.clone();
                            let stage = card.stage;
                            move || {
                                firm_edits
                                    .get()
                                    .get(&id)
                                    .map(|edit| edit.stage.clone())
                                    .unwrap_or_else(|| stage.as_str().to_owned())
                            }
                        }
                        on:change={
                            let card_for_stage = card.clone();
                            move |event| {
                                let value = event_target_value(&event);
                                firm_edits.update(|map| {
                                    map.entry(card_for_stage.id.clone())
                                        .or_insert_with(|| firm_edit_from(&card_for_stage))
                                        .stage = value;
                                });
                                on_dirty.run(card_for_stage.id.clone());
                            }
                        }
                    >
                        {FundraisingStage::ALL
                            .into_iter()
                            .map(|stage| {
                                view! { <option value=stage.as_str()>{stage_label(stage)}</option> }
                            })
                            .collect_view()}
                    </select>
                </label>
                <label class="discover-field">
                    <span class="field-label">"Preferred channel"</span>
                    <select
                        class="discover-select"
                        disabled=move || read_only.get() || blocked
                        prop:value={
                            let id = firm_id.clone();
                            let preferred_channel = card.preferred_channel;
                            move || {
                                firm_edits
                                    .get()
                                    .get(&id)
                                    .map(|edit| edit.preferred_channel.clone())
                                    .unwrap_or_else(|| {
                                        preferred_channel
                                            .map(|channel| channel.as_str().to_owned())
                                            .unwrap_or_default()
                                    })
                            }
                        }
                        on:change={
                            let card_for_channel = card.clone();
                            move |event| {
                                let value = event_target_value(&event);
                                firm_edits.update(|map| {
                                    map.entry(card_for_channel.id.clone())
                                        .or_insert_with(|| firm_edit_from(&card_for_channel))
                                        .preferred_channel = value;
                                });
                                on_dirty.run(card_for_channel.id.clone());
                            }
                        }
                    >
                        <option value="">"None"</option>
                        {contact_channels
                            .into_iter()
                            .map(|channel| {
                                view! { <option value=channel.as_str()>{channel_label(channel)}</option> }
                            })
                            .collect_view()}
                    </select>
                </label>
                {firm_text_input(
                    "Follow-up date",
                    "date",
                    card.clone(),
                    FirmFieldCtx {
                        firm_edits,
                        read_only,
                        blocked,
                        on_dirty,
                    },
                    |edit| &mut edit.follow_up_on,
                    |card| card.follow_up_on.clone().unwrap_or_default(),
                )}
                {firm_text_input(
                    "Next action",
                    "text",
                    card.clone(),
                    FirmFieldCtx {
                        firm_edits,
                        read_only,
                        blocked,
                        on_dirty,
                    },
                    |edit| &mut edit.next_action,
                    |card| card.next_action.clone(),
                )}
                {firm_text_input(
                    "Do-not-contact reason",
                    "text",
                    card.clone(),
                    FirmFieldCtx {
                        firm_edits,
                        read_only,
                        blocked,
                        on_dirty,
                    },
                    |edit| &mut edit.do_not_contact,
                    |card| {
                        if card.suppressed {
                            card.suppression_reason.clone()
                        } else {
                            String::new()
                        }
                    },
                )}
            </div>

            <label class="discover-field">
                <span class="field-label">"Notes"</span>
                <textarea
                    class="draft-textarea app-edit-textarea"
                    rows="2"
                    disabled=move || read_only.get() || blocked
                    prop:value={
                        let id = firm_id.clone();
                        let notes = card.notes.clone();
                        move || {
                            firm_edits
                                .get()
                                .get(&id)
                                .map(|edit| edit.notes.clone())
                                .unwrap_or_else(|| notes.clone())
                        }
                    }
                    on:input={
                        let card_for_notes = card.clone();
                        move |event| {
                            let value = event_target_value(&event);
                            firm_edits.update(|map| {
                                map.entry(card_for_notes.id.clone())
                                    .or_insert_with(|| firm_edit_from(&card_for_notes))
                                    .notes = value;
                            });
                            on_dirty.run(card_for_notes.id.clone());
                        }
                    }
                ></textarea>
            </label>

            <div class="inline-actions">
                <button
                    class="btn btn-primary btn-sm"
                    type="button"
                    disabled=move || read_only.get() || blocked || busy.get()
                    on:click={
                        let id = firm_id.clone();
                        move |_| on_save_firm.run(id.clone())
                    }
                >
                    "Save firm"
                </button>
            </div>
        </article>
    }
}

fn field(label: &'static str, value: String) -> impl IntoView {
    view! {
        <p class="fund-field">
            <strong>{format!("{label}: ")}</strong>
            {value}
        </p>
    }
}

#[derive(Clone, Copy, Debug)]
struct FirmFieldCtx {
    firm_edits: RwSignal<HashMap<String, FirmEdit>>,
    read_only: RwSignal<bool>,
    blocked: bool,
    on_dirty: Callback<String>,
}

fn firm_text_input(
    label: &'static str,
    input_type: &'static str,
    card: FundraisingFirmCard,
    ctx: FirmFieldCtx,
    field: fn(&mut FirmEdit) -> &mut String,
    current: fn(&FundraisingFirmCard) -> String,
) -> impl IntoView {
    let id_for_value = card.id.clone();
    let id_for_input = card.id.clone();
    let card_for_value = card.clone();
    let card_for_input = card.clone();
    view! {
        <label class="discover-field">
            <span class="field-label">{label}</span>
            <input
                class="search-input discover-input"
                type=input_type
                disabled=move || ctx.read_only.get() || ctx.blocked
                prop:value=move || {
                    ctx.firm_edits
                        .get()
                        .get(&id_for_value)
                        .map(|edit| field(&mut edit.clone()).clone())
                        .unwrap_or_else(|| current(&card_for_value))
                }
                on:input=move |event| {
                    let value = event_target_value(&event);
                    ctx.firm_edits.update(|map| {
                        let edit = map
                            .entry(id_for_input.clone())
                            .or_insert_with(|| firm_edit_from(&card_for_input));
                        *field(edit) = value;
                    });
                    ctx.on_dirty.run(id_for_input.clone());
                }
            />
        </label>
    }
}
