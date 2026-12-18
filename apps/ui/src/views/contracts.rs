//! Contracts and B2B tab.
//!
//! The Dabney.moe lead list and the ledger's contract engagements. Leads load
//! through [`ListB2bLeads`]; stage changes and edits go through
//! [`UpdateB2bLead`]; a pitch is staged through [`DraftB2bPitch`] and is never
//! sent. What is on screen comes from [`crate::contracts`]. A static snapshot
//! or a missing host shows the local-only notice and the contract rows, with
//! every lead mutation disabled. A lead under a recruiter lock or a rolling cap
//! shows `RECRUITER_LOCK` or `POLICY_CAP_EXCEEDED` and cannot be edited or drafted.

use std::time::Duration;

use hunt_api::routes::{
    CreateB2bLead, DeleteB2bLead, DraftB2bPitch, GetDemoInfo, ListApplications, ListB2bLeads,
    UpdateB2bLead,
};
use hunt_api::{
    B2bLead, B2bLeadFilter, B2bLeadListResponse, B2bLeadUpdate, B2bStage, B2bVertical,
    DraftPitchRequest, HuntApiError, HuntClient, TransportKind,
};
use hunt_ledger::TrackerLedgerFile;
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;

use crate::browser::loopback_client;
use crate::contracts::{
    can_draft, contract_cards, contract_stats, create_lead, draft_clipboard, filter_leads,
    http_url, lead_card, lead_edits, lead_stats, save_draft, stage_change, stage_label,
    staged_pitch, stages, vertical_label, verticals, ContractCard, ContractStats,
    ContractWriteBlock, LeadCard, LeadEdits, LeadStats, LedgerRow, NewLead, LOCAL_ONLY_NOTE,
};
use crate::ledger::PolicyBlock;

const POLL_INTERVAL: Duration = Duration::from_secs(30);

/// The contracts tab. `active` is true while its panel is the selected one.
#[component]
pub fn ContractsView(active: Signal<bool>) -> impl IntoView {
    let leads = RwSignal::new(Vec::<B2bLead>::new());
    let summary = RwSignal::new(None::<hunt_api::B2bLeadSummary>);
    let rows = RwSignal::new(Vec::<LedgerRow>::new());
    let locked = RwSignal::new(Vec::<String>::new());
    let capped = RwSignal::new(Vec::<String>::new());
    let read_only = RwSignal::new(false);
    let loaded = RwSignal::new(false);
    let load_error = RwSignal::new(None::<String>);
    let feedback = RwSignal::new(None::<(String, bool)>);
    let busy = RwSignal::new(false);
    let query = RwSignal::new(String::new());
    let vertical = RwSignal::new(None::<B2bVertical>);
    let stage = RwSignal::new(None::<B2bStage>);
    let creating = RwSignal::new(false);
    let editing = RwSignal::new(None::<String>);
    let confirming = RwSignal::new(None::<String>);
    // A pitch staged this session, keyed by lead id, until the list reloads.
    let drafts = RwSignal::new(Vec::<(String, String, String)>::new());

    let refresh = move || {
        spawn_local(async move {
            let client = loopback_client();
            // A published snapshot carries no B2B export. Contract rows still
            // come from the ledger, and every lead mutation stays disabled.
            let snapshot = client.transport() == TransportKind::StaticSnapshot;
            let applications = match client.call(&ListApplications).await {
                Ok(file) => ledger_rows(&file),
                Err(HuntApiError::ReadOnlySnapshot { .. })
                | Err(HuntApiError::Transport(_))
                | Err(HuntApiError::Http { status: 0, .. }) => Vec::new(),
                Err(error) => {
                    load_error.set(Some(error.to_string()));
                    return;
                }
            };
            rows.set(applications);
            if snapshot {
                read_only.set(true);
                loaded.set(true);
                load_error.set(None);
                return;
            }
            match client.call(&ListB2bLeads(B2bLeadFilter::default())).await {
                Ok(body) => {
                    apply_leads(body, leads, summary);
                    read_only.set(false);
                    loaded.set(true);
                    load_error.set(None);
                    if let Ok(info) = client.call(&GetDemoInfo).await {
                        locked.set(info.recruiter_lock_company.into_iter().collect());
                        capped.set(info.cap_company.into_iter().collect());
                    }
                }
                Err(HuntApiError::ReadOnlySnapshot { .. })
                | Err(HuntApiError::Transport(_))
                | Err(HuntApiError::Http { status: 0, .. }) => {
                    read_only.set(true);
                    loaded.set(true);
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
        let Some(handle) = set_interval_with_handle(refresh, POLL_INTERVAL).ok() else {
            return;
        };
        on_cleanup(move || handle.clear());
    });

    let cards = Memo::new(move |_| {
        let locked = slugs(&locked.get());
        let capped = slugs(&capped.get());
        leads
            .get()
            .iter()
            .map(|lead| lead_card(lead, &locked, &capped))
            .collect::<Vec<_>>()
    });

    let visible = Memo::new(move |_| {
        filter_leads(&cards.get(), &query.get(), vertical.get(), stage.get())
            .into_iter()
            .cloned()
            .collect::<Vec<_>>()
    });

    let stats = Memo::new(move |_| lead_stats(&cards.get(), summary.get().as_ref()));
    let contracts = Memo::new(move |_| contract_cards(&rows.get()));
    let counts = Memo::new(move |_| contract_stats(&rows.get()));

    let add_lead = move |event: SubmitEvent| {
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
        let new_lead = NewLead {
            organization: value("organization"),
            vertical: B2bVertical::parse(&value("vertical")).unwrap_or(B2bVertical::RustSystems),
            stage: B2bStage::parse(&value("stage")).unwrap_or(B2bStage::Prospect),
            location: value("location"),
            rate_or_retainer: value("rate"),
            contact_name: value("contact"),
            contact_channel: value("channel"),
            pitch_angle: value("pitch"),
        };
        let body = match create_lead(&new_lead, read_only.get_untracked()) {
            Ok(body) => body,
            Err(block) => {
                feedback.set(Some((block.message(), true)));
                return;
            }
        };
        busy.set(true);
        spawn_local(async move {
            match loopback_client().call(&CreateB2bLead(body)).await {
                Ok(_) => {
                    creating.set(false);
                    feedback.set(Some(("Lead saved.".to_owned(), false)));
                    refresh();
                }
                Err(error) => feedback.set(Some((error.to_string(), true))),
            }
            busy.set(false);
        });
    };

    let change_stage = move |(id, next): (String, String)| {
        let Some(next) = B2bStage::parse(&next).ok() else {
            return;
        };
        let Some(card) = cards.get_untracked().into_iter().find(|card| card.id == id) else {
            return;
        };
        if card.stage == next {
            return;
        }
        let body = match stage_change(&card, next, read_only.get_untracked()) {
            Ok(body) => body,
            Err(block) => {
                feedback.set(Some((block.message(), true)));
                return;
            }
        };
        write_lead(id, body, "Stage updated.", feedback, refresh);
    };

    let save_edit = move |edits: LeadEdits| {
        let Some(id) = editing.get_untracked() else {
            return;
        };
        let Some(card) = cards.get_untracked().into_iter().find(|card| card.id == id) else {
            return;
        };
        let body = match lead_edits(&card, &edits, read_only.get_untracked()) {
            Ok(body) => body,
            Err(block) => {
                feedback.set(Some((block.message(), true)));
                return;
            }
        };
        editing.set(None);
        write_lead(id, body, "Lead updated.", feedback, refresh);
    };

    let draft_pitch = move |id: String| {
        let Some(card) = cards.get_untracked().into_iter().find(|card| card.id == id) else {
            return;
        };
        if let Err(block) = can_draft(&card, read_only.get_untracked()) {
            feedback.set(Some((block.message(), true)));
            return;
        }
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        spawn_local(async move {
            let result = loopback_client()
                .call(&DraftB2bPitch {
                    id: id.clone(),
                    body: DraftPitchRequest { focus: None },
                })
                .await;
            match result {
                Ok(response) => match staged_pitch(&response) {
                    Ok(pitch) => {
                        drafts.update(|drafts| {
                            drafts.retain(|(lead_id, _, _)| lead_id != &id);
                            drafts.push((id, pitch.subject, pitch.body));
                        });
                        feedback.set(Some((
                            "Pitch staged. Review it and send it yourself; nothing was sent."
                                .to_owned(),
                            false,
                        )));
                    }
                    Err(block) => feedback.set(Some((block.message(), true))),
                },
                Err(error) => feedback.set(Some((error.to_string(), true))),
            }
            busy.set(false);
        });
    };

    let save_pitch = move |(id, subject, body): (String, String, String)| {
        let Some(card) = cards.get_untracked().into_iter().find(|card| card.id == id) else {
            return;
        };
        let update = match save_draft(&card, &subject, &body, read_only.get_untracked()) {
            Ok(update) => update,
            Err(block) => {
                feedback.set(Some((block.message(), true)));
                return;
            }
        };
        drafts.update(|drafts| drafts.retain(|(lead_id, _, _)| lead_id != &id));
        write_lead(
            id,
            update,
            "Draft saved. Nothing was sent.",
            feedback,
            refresh,
        );
    };

    let copy_pitch = move |(subject, body): (String, String)| {
        copy_text(draft_clipboard(&subject, &body));
        feedback.set(Some((
            "Draft copied. Paste it where you send it.".to_owned(),
            false,
        )));
    };

    let remove_lead = move |id: String| {
        if read_only.get_untracked() || busy.get_untracked() {
            return;
        }
        if let Some(block) = cards
            .get_untracked()
            .into_iter()
            .find(|card| card.id == id)
            .and_then(|card| card.block)
        {
            feedback.set(Some((ContractWriteBlock::Policy(block).message(), true)));
            return;
        }
        confirming.set(None);
        busy.set(true);
        spawn_local(async move {
            match loopback_client().call(&DeleteB2bLead { id }).await {
                Ok(_) => {
                    feedback.set(Some(("Lead removed.".to_owned(), false)));
                    refresh();
                }
                Err(error) => feedback.set(Some((error.to_string(), true))),
            }
            busy.set(false);
        });
    };

    view! {
        <div class="contracts-stack">
            <section id="b2b-crm-section" class="b2b-crm-section" aria-label="Dabney.moe B2B Contracting CRM">
                <div class="answers-stats-strip" aria-label="B2B CRM summary">
                    <span id="b2b-stat-total" class="pill tabular">
                        {move || format!("Total Leads: {}", live_count(read_only.get(), stats.get().total))}
                    </span>
                    <span id="b2b-stat-pipeline" class="pill swarm-pill-connected tabular">
                        {move || format!("Active Pipeline: {}", live_count(read_only.get(), stats.get().active_pipeline))}
                    </span>
                    <span id="b2b-stat-retainers" class="pill pill-vault-unlocked tabular">
                        {move || format!("Retainers / Won: {}", live_count(read_only.get(), stats.get().retainers_or_won))}
                    </span>
                </div>

                <div
                    id="b2b-static-notice"
                    class="info-callout"
                    class:hidden=move || !read_only.get()
                    role="note"
                >
                    <div class="info-callout-title">"B2B Contracting CRM Is Strictly Local-Only"</div>
                    <p class="card-desc">{LOCAL_ONLY_NOTE}</p>
                </div>

                <div id="b2b-live-wrap" class="answers-live-wrap" class:hidden=move || read_only.get()>
                    <div class="answers-toolbar">
                        <input
                            id="b2b-search"
                            class="search-input"
                            type="search"
                            placeholder="Filter by organization, location, contact, or pitch angle…"
                            autocomplete="off"
                            spellcheck="false"
                            prop:value=move || query.get()
                            on:input=move |event| query.set(event_target_value(&event))
                        />
                        <div class="select-row">
                            <select
                                id="b2b-vertical-filter"
                                aria-label="Filter B2B leads by vertical"
                                on:change=move |event| {
                                    vertical.set(B2bVertical::parse(&event_target_value(&event)).ok());
                                }
                            >
                                <option value="all">"All Verticals"</option>
                                {verticals()
                                    .into_iter()
                                    .map(|item| view! {
                                        <option value=item.as_str()>{vertical_label(item)}</option>
                                    })
                                    .collect_view()}
                            </select>
                            <select
                                id="b2b-stage-filter"
                                aria-label="Filter B2B leads by stage"
                                on:change=move |event| {
                                    stage.set(B2bStage::parse(&event_target_value(&event)).ok());
                                }
                            >
                                <option value="all">"All Stages"</option>
                                {stages()
                                    .into_iter()
                                    .map(|item| view! {
                                        <option value=item.as_str()>{stage_label(item)}</option>
                                    })
                                    .collect_view()}
                            </select>
                        </div>
                        <button
                            id="b2b-add-toggle"
                            class="btn btn-primary btn-sm"
                            type="button"
                            on:click=move |_| creating.update(|open| *open = !*open)
                        >
                            "+ Add B2B Lead"
                        </button>
                    </div>

                    <Show when=move || feedback.get().is_some()>
                        <div
                            id="b2b-feedback"
                            class="vault-feedback"
                            class:is-error=move || feedback.get().is_some_and(|(_, error)| error)
                            role="status"
                        >
                            {move || feedback.get().map(|(text, _)| text).unwrap_or_default()}
                        </div>
                    </Show>

                    <Show when=move || creating.get()>
                        <form id="b2b-create-form" class="answers-create-form" novalidate on:submit=add_lead>
                            <div class="app-editor-head">
                                <h3>"Add B2B Consulting Lead"</h3>
                                <span class="chip">"Human-gated outreach only · never auto-sends"</span>
                            </div>
                            <div class="deadlines-form-grid">
                                <Field name="organization" label="Organization" placeholder="Organization"/>
                                <div class="discover-field">
                                    <label class="field-label">"Vertical"</label>
                                    <select name="vertical" class="discover-select" aria-label="B2B lead vertical">
                                        {verticals()
                                            .into_iter()
                                            .map(|item| view! {
                                                <option
                                                    value=item.as_str()
                                                    selected=item == B2bVertical::RustSystems
                                                >
                                                    {vertical_label(item)}
                                                </option>
                                            })
                                            .collect_view()}
                                    </select>
                                </div>
                                <div class="discover-field">
                                    <label class="field-label">"Stage"</label>
                                    <select name="stage" class="discover-select" aria-label="B2B lead stage">
                                        {stages()
                                            .into_iter()
                                            .map(|item| view! {
                                                <option value=item.as_str()>{stage_label(item)}</option>
                                            })
                                            .collect_view()}
                                    </select>
                                </div>
                                <Field name="location" label="Location" placeholder="Phoenix, AZ / Remote"/>
                                <Field name="rate" label="Rate / Retainer" placeholder="Retainer or hourly"/>
                                <Field name="contact" label="Contact Name (Optional)" placeholder="Role, not a person"/>
                            </div>
                            <div class="practice-create-two-col">
                                <Field name="channel" label="Contact Channel / URL (Optional)" placeholder="https://… or a referral note"/>
                                <Field name="pitch" label="Pitch Angle" placeholder="What you would offer"/>
                            </div>
                            <div class="draft-actions">
                                <span class="card-desc">
                                    "Draft B2B Pitch stages a preview. It is never sent."
                                </span>
                                <div class="inline-actions">
                                    <button class="btn btn-sm" type="button" on:click=move |_| creating.set(false)>
                                        "Cancel"
                                    </button>
                                    <button id="b2b-new-submit" class="btn btn-primary btn-sm" type="submit">
                                        "Save B2B Lead"
                                    </button>
                                </div>
                            </div>
                        </form>
                    </Show>

                    <div id="b2b-leads-list" class="answers-grid">
                        <Show
                            when=move || !visible.get().is_empty()
                            fallback=|| view! {
                                <div class="vault-item">
                                    "No B2B leads match this filter. Add a lead to track a consulting prospect."
                                </div>
                            }
                        >
                            <For
                                each=move || visible.get()
                                key=|card| card.id.clone()
                                children=move |card| {
                                    let id = card.id.clone();
                                    let stage_id = id.clone();
                                    let edit_id = id.clone();
                                    let editing_id = id.clone();
                                    let draft_id = id.clone();
                                    let delete_id = id.clone();
                                    let confirming_id = id.clone();
                                    let confirm_id = id.clone();
                                    let (subject, body) = draft_for(&card, &drafts.get_untracked());
                                    view! {
                                        <LeadArticle
                                            card=card
                                            subject=subject
                                            body=body
                                            editing=Signal::derive(move || editing.get().as_deref() == Some(editing_id.as_str()))
                                            confirming=Signal::derive(move || confirming.get().as_deref() == Some(confirming_id.as_str()))
                                            on_stage=Callback::new(move |next| change_stage((stage_id.clone(), next)))
                                            on_edit=Callback::new(move |_| editing.set(Some(edit_id.clone())))
                                            on_cancel_edit=Callback::new(move |_| editing.set(None))
                                            on_save_edit=Callback::new(save_edit)
                                            on_draft=Callback::new(move |_| draft_pitch(draft_id.clone()))
                                            on_copy=Callback::new(copy_pitch)
                                            on_save_draft=Callback::new(save_pitch)
                                            on_confirm_delete=Callback::new(move |_| confirming.set(Some(confirm_id.clone())))
                                            on_cancel_delete=Callback::new(move |_| confirming.set(None))
                                            on_delete=Callback::new(move |_| remove_lead(delete_id.clone()))
                                        />
                                    }
                                }
                            />
                        </Show>
                    </div>
                </div>

                <Show when=move || load_error.get().is_some()>
                    <p class="empty-state">{move || load_error.get().unwrap_or_default()}</p>
                </Show>
                <Show when=move || !loaded.get() && load_error.get().is_none()>
                    <p class="empty-state">"Loading contracts…"</p>
                </Show>
            </section>

            <div class="card">
                <div class="card-head">
                    <div>
                        <h2>"Tracked B2B / Contract Engagements"</h2>
                        <p class="card-desc">
                            "1099, C2C, retainer, and fractional engagements tracked alongside W-2 search."
                        </p>
                    </div>
                </div>
                <ContractStrip stats=counts/>
                <div id="contracts-list" class="contracts-grid">
                    <Show
                        when=move || !contracts.get().is_empty()
                        fallback=|| view! {
                            <div class="contract-item">
                                <h3>"No contract engagements in this snapshot"</h3>
                                <p class="card-desc">
                                    "Contract rows appear here when a ledger opportunity is a B2B engagement."
                                </p>
                            </div>
                        }
                    >
                        <For
                            each=move || contracts.get()
                            key=|card| format!("{}-{}", card.company, card.role)
                            children=move |card| view! { <ContractArticle card=card/> }
                        />
                    </Show>
                </div>
            </div>
        </div>
    }
}

#[component]
fn LeadArticle(
    card: LeadCard,
    subject: String,
    body: String,
    editing: Signal<bool>,
    confirming: Signal<bool>,
    on_stage: Callback<String>,
    on_edit: Callback<()>,
    on_cancel_edit: Callback<()>,
    on_save_edit: Callback<LeadEdits>,
    on_draft: Callback<()>,
    on_copy: Callback<(String, String)>,
    on_save_draft: Callback<(String, String, String)>,
    on_confirm_delete: Callback<()>,
    on_cancel_delete: Callback<()>,
    on_delete: Callback<()>,
) -> impl IntoView {
    let blocked = card.blocked();
    let block_class = card.block.map(|block| match block {
        PolicyBlock::RecruiterLock => "policy-blocked_recruiter_lock",
        PolicyBlock::CapExceeded => "policy-blocked_rolling_cap",
    });
    let block_code = card.block.map(PolicyBlock::code);
    let has_draft = !body.trim().is_empty();
    let stage_value = card.stage.as_str().to_owned();
    let label = format!("Stage for {}", card.organization);
    let copy_subject = StoredValue::new(subject.clone());
    let copy_body = StoredValue::new(body.clone());
    let save_id = StoredValue::new(card.id.clone());
    let save_subject = StoredValue::new(subject.clone());
    let save_body = StoredValue::new(body.clone());
    let contact_url = card.contact_url.clone();
    let channel_text = card.contact_channel.clone();
    let rate = StoredValue::new(card.rate_or_retainer.clone());
    let location = StoredValue::new(card.location.clone());
    let contact = StoredValue::new(card.contact_name.clone());
    let pitch = StoredValue::new(card.pitch_angle.clone());

    view! {
        <article class="answer-card">
            <div class="vault-item-head">
                <span>{card.organization.clone()}</span>
                <div class="role-meta">
                    <span class="b2b-vertical-badge">{card.vertical_label.clone()}</span>
                    <Show when=move || !rate.get_value().is_empty()>
                        <span class="b2b-rate-pill">{rate.get_value()}</span>
                    </Show>
                    <Show when=move || block_code.is_some()>
                        <span class=block_class.unwrap_or_default()>{block_code.unwrap_or_default()}</span>
                    </Show>
                </div>
            </div>

            <Show
                when=move || editing.get()
                fallback=move || {
                    let url = contact_url.clone();
                    let channel = channel_text.clone();
                    view! {
                        <div class="role-meta">
                            <Show when=move || !location.get_value().is_empty()>
                                <span class="chip">{location.get_value()}</span>
                            </Show>
                            <Show when=move || !contact.get_value().is_empty()>
                                <span class="chip">{contact.get_value()}</span>
                            </Show>
                            {channel_view(url, channel)}
                        </div>
                        <Show when=move || !pitch.get_value().trim().is_empty()>
                            <div class="vault-msg">{format!("Pitch angle: {}", pitch.get_value())}</div>
                        </Show>
                    }
                }
            >
                <form class="answer-inline-editor" on:submit=move |event: SubmitEvent| {
                    event.prevent_default();
                    let Some(form) = event
                        .target()
                        .and_then(|target| target.dyn_ref::<web_sys::HtmlFormElement>().cloned())
                    else {
                        return;
                    };
                    let value = |name: &str| form_value(&form, name);
                    on_save_edit.run(LeadEdits {
                        location: value("location"),
                        rate_or_retainer: value("rate"),
                        contact_name: value("contact"),
                        contact_channel: value("channel"),
                        pitch_angle: value("pitch"),
                    });
                }>
                    <div class="answer-inline-grid">
                        <Field name="location" label="Location" placeholder="Remote"/>
                        <Field name="rate" label="Rate / Retainer" placeholder="Retainer or hourly"/>
                        <Field name="contact" label="Contact Name" placeholder="Role, not a person"/>
                        <Field name="channel" label="Contact Channel / URL" placeholder="https://… or a referral note"/>
                    </div>
                    <label class="field-label">"Pitch Angle"</label>
                    <textarea name="pitch" class="draft-textarea app-edit-textarea" rows="2"></textarea>
                    <div class="inline-actions">
                        <button class="btn btn-sm" type="button" on:click=move |_| on_cancel_edit.run(())>
                            "Cancel"
                        </button>
                        <button class="btn btn-primary btn-sm" type="submit">"Save"</button>
                    </div>
                </form>
            </Show>

            <Show when=move || has_draft>
                <div class="b2b-draft-panel">
                    <div class="vault-item-head">
                        <span class="safety-pill-amber">
                            "Human-gated: review and send this yourself. Nothing is sent."
                        </span>
                    </div>
                    <label class="field-label">"Subject"</label>
                    <input
                        class="search-input discover-input"
                        type="text"
                        prop:value=subject.clone()
                        on:input=move |event| save_subject.set_value(event_target_value(&event))
                    />
                    <label class="field-label">"Draft Body"</label>
                    <textarea
                        class="draft-textarea"
                        rows="5"
                        prop:value=body.clone()
                        on:input=move |event| save_body.set_value(event_target_value(&event))
                    ></textarea>
                    <div class="inline-actions">
                        <button
                            class="btn btn-sm"
                            type="button"
                            on:click=move |_| on_copy.run((copy_subject.get_value(), copy_body.get_value()))
                        >
                            "Copy Draft"
                        </button>
                        <button
                            class="btn btn-primary btn-sm"
                            type="button"
                            disabled=blocked
                            on:click=move |_| {
                                let id = save_id.get_value();
                                on_save_draft.run((id, save_subject.get_value(), save_body.get_value()))
                            }
                        >
                            "Save Draft"
                        </button>
                    </div>
                </div>
            </Show>

            <Show when=move || !editing.get()>
                <div class="resume-card-footer">
                    <select
                        class="b2b-stage-select"
                        aria-label=label.clone()
                        disabled=blocked
                        on:change=move |event| on_stage.run(event_target_value(&event))
                    >
                        {stages()
                            .into_iter()
                            .map(|item| {
                                let selected = item.as_str() == stage_value;
                                view! {
                                    <option value=item.as_str() selected=selected>
                                        {stage_label(item)}
                                    </option>
                                }
                            })
                            .collect_view()}
                    </select>
                    <div class="inline-actions">
                        <button class="btn btn-sm" type="button" disabled=blocked on:click=move |_| on_edit.run(())>
                            "Edit"
                        </button>
                        <button
                            class="btn btn-primary btn-sm"
                            type="button"
                            disabled=blocked
                            on:click=move |_| on_draft.run(())
                        >
                            {if has_draft { "Regenerate Pitch" } else { "Draft B2B Pitch" }}
                        </button>
                        <Show
                            when=move || confirming.get()
                            fallback=move || view! {
                                <button
                                    class="btn btn-sm btn-danger-ghost"
                                    type="button"
                                    disabled=blocked
                                    on:click=move |_| on_confirm_delete.run(())
                                >
                                    "Delete"
                                </button>
                            }
                        >
                            <button class="btn btn-sm" type="button" on:click=move |_| on_cancel_delete.run(())>
                                "Cancel"
                            </button>
                            <button
                                class="btn btn-sm btn-danger-ghost"
                                type="button"
                                on:click=move |_| on_delete.run(())
                            >
                                "Confirm Delete"
                            </button>
                        </Show>
                    </div>
                </div>
            </Show>
        </article>
    }
}

#[component]
fn ContractArticle(card: ContractCard) -> impl IntoView {
    let url = card.url.clone();
    let detail = StoredValue::new(card.detail);
    view! {
        <article class="contract-item">
            <h3>{format!("{} — {}", card.company, card.role)}</h3>
            <div class="role-meta">
                <span class="chip">{card.billing_entity}</span>
                <span class="chip">{card.rate}</span>
                <span class="chip">{card.engagement}</span>
                <span class="chip">{card.sow_stage}</span>
            </div>
            <Show when=move || !detail.get_value().is_empty()>
                <p class="card-desc">{detail.get_value()}</p>
            </Show>
            {url.map(|href| view! {
                <a class="link-a" href=href.clone() target="_blank" rel="noopener noreferrer">
                    "Open Opportunity"
                </a>
            })}
        </article>
    }
}

#[component]
fn ContractStrip(stats: Memo<ContractStats>) -> impl IntoView {
    view! {
        <div id="contracts-summary" class="contracts-strip">
            <span class="pill tabular">{move || format!("W-2 Full-Time: {}", stats.get().w2)}</span>
            <span class="pill tabular">{move || format!("B2B Contracts: {}", stats.get().contracts)}</span>
        </div>
    }
}

#[component]
fn Field(name: &'static str, label: &'static str, placeholder: &'static str) -> impl IntoView {
    view! {
        <div class="discover-field">
            <label class="field-label">{label}</label>
            <input class="search-input discover-input" type="text" name=name placeholder=placeholder autocomplete="off"/>
        </div>
    }
}

fn channel_view(url: Option<String>, channel: String) -> impl IntoView {
    match url {
        Some(href) => view! {
            <a class="link-a" href=href target="_blank" rel="noopener noreferrer">"Contact Link"</a>
        }
        .into_any(),
        None if !channel.trim().is_empty() => {
            view! { <span class="chip">{channel}</span> }.into_any()
        }
        None => ().into_any(),
    }
}

fn live_count(read_only: bool, count: usize) -> usize {
    if read_only {
        0
    } else {
        count
    }
}

fn draft_for(card: &LeadCard, drafts: &[(String, String, String)]) -> (String, String) {
    drafts
        .iter()
        .rev()
        .find(|(id, _, _)| id == &card.id)
        .map(|(_, subject, body)| (subject.clone(), body.clone()))
        .unwrap_or_else(|| (card.draft_subject.clone(), card.draft_body.clone()))
}

fn apply_leads(
    body: B2bLeadListResponse,
    leads: RwSignal<Vec<B2bLead>>,
    summary: RwSignal<Option<hunt_api::B2bLeadSummary>>,
) {
    leads.set(body.leads);
    summary.set(Some(body.summary));
}

fn write_lead(
    id: String,
    body: B2bLeadUpdate,
    done: &'static str,
    feedback: RwSignal<Option<(String, bool)>>,
    refresh: impl Fn() + Copy + Send + 'static,
) {
    spawn_local(async move {
        match loopback_client().call(&UpdateB2bLead { id, body }).await {
            Ok(_) => {
                feedback.set(Some((done.to_owned(), false)));
                refresh();
            }
            Err(error) => feedback.set(Some((error.to_string(), true))),
        }
    });
}

fn ledger_rows(file: &TrackerLedgerFile) -> Vec<LedgerRow> {
    file.applications
        .iter()
        .map(|row| LedgerRow {
            company: row.company.clone(),
            role: row.role.clone(),
            location: row.location.clone(),
            compensation: row.compensation.clone(),
            notes: String::new(),
            url: http_url(&row.url).unwrap_or_default(),
            kind: row.kind.clone(),
        })
        .collect()
}

fn slugs(names: &[String]) -> Vec<hunt_domain::CompanySlug> {
    names
        .iter()
        .filter_map(|name| hunt_domain::slugify_company(name).ok())
        .collect()
}

fn form_value(form: &web_sys::HtmlFormElement, name: &str) -> String {
    form.elements()
        .named_item(name)
        .and_then(|element| element.dyn_into::<web_sys::HtmlInputElement>().ok())
        .map(|input| input.value())
        .or_else(|| {
            form.elements()
                .named_item(name)
                .and_then(|element| element.dyn_into::<web_sys::HtmlTextAreaElement>().ok())
                .map(|area| area.value())
        })
        .or_else(|| {
            form.elements()
                .named_item(name)
                .and_then(|element| element.dyn_into::<web_sys::HtmlSelectElement>().ok())
                .map(|select| select.value())
        })
        .unwrap_or_default()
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

// Silence the unused-stats warning until the strip is the only reader. The
// stats type is part of the view model the host tests exercise.
#[allow(dead_code)]
fn _stats(stats: LeadStats) -> usize {
    stats.total
}
