//! **Resumes**: the one-page gate catalog and the local Resume Studio.
//!
//! The catalog loads through [`ListResumes`] and usage counts through
//! [`ListApplications`]. A published snapshot has no resume route, so the tab
//! lists the unique filenames already recorded on the ledger and never the
//! drafts the operator keeps in the browser. Tailoring, compilation, and
//! re-verification call the existing host routes; a PDF that fails the
//! one-page gate stays blocked and is not treated as ready to submit. This
//! view writes no resume file of its own.

use std::collections::BTreeMap;
use std::time::Duration;

use hunt_api::routes::{ListApplications, ListResumes};
use hunt_api::{decode_http, HttpRequest, HuntApiError, HuntClient, Method, TransportKind};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{json, Value};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;

use crate::browser::loopback_client;
use crate::client::Wire;
use crate::resumes::{
    api_error_message, apply_verification, catalog_from_json, compile_from_json, pdf_preview_path,
    short_hash, static_active_label, static_count_label, static_variants, tailor_from_json,
    usage_counts, usage_label, GateStatus, ResumeCard, ResumesMode, ResumesSummary,
    StaticResumeSummary, StaticResumeVariant,
};

/// Seconds between catalog polls while the Resumes view is visible.
pub const POLL_SECS: u64 = 30;

const SNAPSHOT_NOTE: &str = "Showing unique tailored resume variants referenced across the \
    published ledger. The local Resume Studio — LaTeX editing, keyword tailoring, and Tectonic \
    compilation — runs only beside hunt serve and is not part of this public export.";

const DEMO_NOTE: &str = "Demo mode shows the public catalog and its one-page gate. The Resume \
    Studio stays on your machine and does not compile demo files.";

const HOST_NOTE: &str = "Resume verification needs a local hunt serve or hunt demo. This view \
    stays read-only until that host answers.";

const COMPILE_PROMPT: &str = "Compile to check the one-page Letter and text requirements.";

/// One load: where the catalog came from, the rows, and the ledger usage behind them.
struct ResumeLoad {
    mode: ResumesMode,
    cards: Vec<ResumeCard>,
    usage: BTreeMap<String, usize>,
    summary: StaticResumeSummary,
}

fn missing_host(error: &HuntApiError) -> bool {
    matches!(
        error,
        HuntApiError::Transport(_) | HuntApiError::Http { status: 0, .. }
    )
}

fn static_load(ledger: Option<&hunt_ledger::TrackerLedgerFile>) -> ResumeLoad {
    let (usage, summary) = match ledger {
        Some(ledger) => (usage_counts(ledger), static_variants(ledger)),
        None => (
            BTreeMap::new(),
            StaticResumeSummary {
                variants: Vec::new(),
                tracked_with_resume: 0,
            },
        ),
    };
    ResumeLoad {
        mode: ResumesMode::Static,
        cards: Vec::new(),
        usage,
        summary,
    }
}

async fn load_resumes() -> Result<ResumeLoad, HuntApiError> {
    let client = loopback_client();
    let read_only = client.transport() == TransportKind::StaticSnapshot;
    let ledger = match client.call(&ListApplications).await {
        Ok(ledger) => Some(ledger),
        Err(error) if read_only || missing_host(&error) => None,
        Err(error) => return Err(error),
    };
    if read_only {
        return Ok(static_load(ledger.as_ref()));
    }
    match client.call(&ListResumes).await {
        Ok(value) => {
            let (mode, cards) =
                catalog_from_json(&value).map_err(|message| HuntApiError::Decode {
                    what: "list_resumes",
                    message,
                })?;
            let usage = ledger.as_ref().map(usage_counts).unwrap_or_default();
            let summary = ledger
                .as_ref()
                .map(static_variants)
                .unwrap_or(StaticResumeSummary {
                    variants: Vec::new(),
                    tracked_with_resume: 0,
                });
            Ok(ResumeLoad {
                mode,
                cards,
                usage,
                summary,
            })
        }
        // A published snapshot or a host that never answered stays read-only.
        Err(HuntApiError::ReadOnlySnapshot { .. }) => Ok(static_load(ledger.as_ref())),
        Err(error) if missing_host(&error) => Ok(static_load(ledger.as_ref())),
        Err(error) => Err(error),
    }
}

/// Posts one resume route through the loopback wire and returns the JSON body.
/// A non-2xx reply (a compile the one-page gate blocked) stays a message.
async fn post_resume(path: &'static str, body: &Value) -> Result<Value, String> {
    let request = HttpRequest::with_json(Method::Post, path, body, path)
        .map_err(|error| error.to_string())?;
    let reply = loopback_client()
        .wire()
        .http(request)
        .await
        .map_err(|error| error.to_string())?;
    let value = serde_json::from_str::<Value>(&reply.body).unwrap_or(Value::Null);
    if (200..300).contains(&reply.status) {
        Ok(value)
    } else {
        Err(api_error_message(reply.status, &value))
    }
}

/// Reads a local `.tex` the operator picked. The text stays in this session
/// until they ask the host to tailor or compile it.
fn read_tex_file(file: web_sys::File, on_text: impl Fn(String) + 'static) {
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

fn event_value(event: &leptos::ev::Event) -> String {
    event
        .target()
        .and_then(|target| target.dyn_into::<web_sys::HtmlTextAreaElement>().ok())
        .map(|area| area.value())
        .unwrap_or_default()
}

fn card_class(status: GateStatus) -> &'static str {
    match status {
        GateStatus::Pass => "resume-card is-pass",
        GateStatus::Fail => "resume-card is-fail",
    }
}

fn badge_class(status: GateStatus) -> &'static str {
    match status {
        GateStatus::Pass => "gate-badge gate-pass",
        GateStatus::Fail => "gate-badge gate-fail",
    }
}

#[component]
pub fn ResumesView(#[prop(into)] active: Signal<bool>) -> impl IntoView {
    let mode = RwSignal::new(ResumesMode::Static);
    let cards = RwSignal::new(Vec::<ResumeCard>::new());
    let usage = RwSignal::new(BTreeMap::<String, usize>::new());
    let summary = RwSignal::new(StaticResumeSummary {
        variants: Vec::new(),
        tracked_with_resume: 0,
    });
    let loaded = RwSignal::new(false);
    let load_error = RwSignal::new(None::<String>);
    let feedback = RwSignal::new(None::<(String, bool)>);
    let tick = RwSignal::new(0_u64);
    let in_flight = StoredValue::new(false);

    let latex = RwSignal::new(String::new());
    let jd = RwSignal::new(String::new());
    let studio_status = RwSignal::new(COMPILE_PROMPT.to_owned());
    let preview = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    Effect::new(move |_| {
        tick.track();
        if !active.get() || in_flight.get_value() {
            return;
        }
        in_flight.set_value(true);
        spawn_local(async move {
            match load_resumes().await {
                Ok(next) => {
                    mode.set(next.mode);
                    cards.set(next.cards);
                    usage.set(next.usage);
                    summary.set(next.summary);
                    loaded.set(true);
                    load_error.set(None);
                }
                Err(HuntApiError::ReadOnlySnapshot { .. }) => {
                    let next = static_load(None);
                    mode.set(next.mode);
                    cards.set(next.cards);
                    usage.set(next.usage);
                    summary.set(next.summary);
                    loaded.set(true);
                    load_error.set(None);
                }
                // A missing host is the same shape as a snapshot: ledger variants
                // when we have them, and no Studio. Never an error banner.
                Err(error) if missing_host(&error) => {
                    let next = static_load(None);
                    mode.set(next.mode);
                    cards.set(next.cards);
                    usage.set(next.usage);
                    summary.set(next.summary);
                    loaded.set(true);
                    load_error.set(Some(HOST_NOTE.to_owned()));
                }
                Err(error) => load_error.set(Some(error.to_string())),
            }
            in_flight.set_value(false);
        });
    });

    match set_interval_with_handle(
        move || tick.update(|n| *n = n.wrapping_add(1)),
        Duration::from_secs(POLL_SECS),
    ) {
        Ok(handle) => on_cleanup(move || handle.clear()),
        Err(_) => load_error.set(Some(
            "Live refresh is unavailable; reload the page to update.".to_owned(),
        )),
    }

    let refresh = move || tick.update(|n| *n = n.wrapping_add(1));
    let studio_on = Memo::new(move |_| loaded.get() && mode.get().studio_enabled());
    let snapshot = Memo::new(move |_| mode.get() == ResumesMode::Static);
    let demo = Memo::new(move |_| mode.get() == ResumesMode::Demo);

    let invalidate = move || {
        preview.set(None);
        studio_status.set(COMPILE_PROMPT.to_owned());
    };

    let on_file = move |event: leptos::ev::Event| {
        let Some(input) = event
            .target()
            .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
        else {
            return;
        };
        let Some(file) = input.files().and_then(|files| files.item(0)) else {
            return;
        };
        read_tex_file(file, move |source| {
            latex.set(source);
            invalidate();
        });
    };

    let tailor = move |_| {
        if busy.get() || !mode.get_untracked().studio_enabled() {
            return;
        }
        let source = latex.get();
        let posting = jd.get();
        if posting.trim().is_empty() {
            studio_status.set("Enter a job description first.".to_owned());
            return;
        }
        if source.trim().is_empty() {
            studio_status.set("Open a .tex file or paste a complete document.".to_owned());
            return;
        }
        busy.set(true);
        studio_status.set("Matching existing bullets…".to_owned());
        let sent = source.clone();
        let sent_jd = posting.clone();
        spawn_local(async move {
            match post_resume(
                "/api/resumes/tailor",
                &json!({ "latex": sent, "jd": sent_jd }),
            )
            .await
            {
                Ok(body) => match tailor_from_json(&body) {
                    Ok(result) => {
                        // Drop the reply if the operator kept typing.
                        if latex.get_untracked() == source && jd.get_untracked() == posting {
                            let count = result.matches.len();
                            latex.set(result.latex);
                            preview.set(None);
                            studio_status.set(if count == 0 {
                                "No matches. Use one line per item in an itemize list.".to_owned()
                            } else {
                                format!(
                                    "Matched {}. Review the order and compile.",
                                    result.matches.join(", ")
                                )
                            });
                        }
                    }
                    Err(message) => studio_status.set(message),
                },
                Err(message) => studio_status.set(message),
            }
            busy.set(false);
        });
    };

    let compile = move |_| {
        if busy.get() || !mode.get_untracked().studio_enabled() {
            return;
        }
        let source = latex.get();
        if source.trim().is_empty() {
            studio_status.set("Open a .tex file or paste a complete document.".to_owned());
            return;
        }
        busy.set(true);
        preview.set(None);
        studio_status.set("Compiling and checking the PDF…".to_owned());
        spawn_local(async move {
            match post_resume("/api/resumes/compile", &json!({ "latex": source })).await {
                Ok(body) => match compile_from_json(&body) {
                    Ok(result) => {
                        if latex.get_untracked() != source {
                            studio_status.set(COMPILE_PROMPT.to_owned());
                        } else {
                            preview.set(pdf_preview_path(&result.filename));
                            studio_status.set(format!(
                                "Passed the one-page gate. SHA-256 {}",
                                result.sha256
                            ));
                            refresh();
                        }
                    }
                    Err(message) => studio_status.set(message),
                },
                // A 422 from the host is the hard gate refusing the draft.
                Err(message) => studio_status.set(format!("Blocked: {message}")),
            }
            busy.set(false);
        });
    };

    let verify = move |filename: String| {
        if !loaded.get_untracked() || mode.get_untracked() == ResumesMode::Static {
            return;
        }
        feedback.set(None);
        spawn_local(async move {
            match post_resume("/api/resumes/verify", &json!({ "filename": filename })).await {
                Ok(report) => {
                    let mut held = cards.get_untracked();
                    match apply_verification(&mut held, &report) {
                        Ok(()) => {
                            let card = held.iter().find(|card| card.filename == filename);
                            let message = card
                                .map(verify_message)
                                .unwrap_or_else(|| format!("Verified {filename}."));
                            let blocked = card.is_some_and(|card| !card.status.is_pass());
                            cards.set(held);
                            feedback.set(Some((message, blocked)));
                        }
                        Err(message) => feedback.set(Some((message, true))),
                    }
                }
                Err(message) => feedback.set(Some((
                    format!("Resume verification failed: {message}"),
                    true,
                ))),
            }
        });
    };

    view! {
        <div class="contracts-stack" data-testid="resumes-view">
            <div class="card-head">
                <p class="card-desc">
                    "Every tailored PDF must pass strict 1-page Letter geometry, SHA-256 provenance, and grounded-claims verification before submission."
                </p>
                <div class="inline-actions">
                    <span
                        id="resumes-mode-pill"
                        class="pill tabular"
                        class:pill-vault-unlocked=move || mode.get() != ResumesMode::Static
                    >
                        {move || mode.get().pill()}
                    </span>
                    <button
                        id="resumes-refresh-btn"
                        class="btn btn-sm"
                        type="button"
                        class:hidden=move || snapshot.get()
                        on:click=move |_| refresh()
                    >
                        "Refresh Gate"
                    </button>
                </div>
            </div>

            <Show when=move || load_error.get().is_some()>
                <p class="card-desc" role="status">
                    {move || load_error.get().unwrap_or_default()}
                </p>
            </Show>

            <section
                id="resume-studio"
                class:hidden=move || !studio_on.get()
                aria-labelledby="studio-title"
            >
                <div class="card-head">
                    <h3 id="studio-title">"LaTeX Resume Studio"</h3>
                    <div class="inline-actions">
                        <label class="btn">
                            "Open .tex"
                            <input
                                id="studio-file"
                                type="file"
                                accept=".tex,text/plain"
                                on:change=on_file
                            />
                        </label>
                        <button
                            id="studio-compile"
                            class="btn btn-primary"
                            type="button"
                            disabled=move || busy.get()
                            on:click=compile
                        >
                            "Compile & preview"
                        </button>
                    </div>
                </div>
                <p class="card-desc">
                    "Compile locally with Tectonic. Each passing draft is checked against the one-page gate before it can be used. Check all claims before applying."
                </p>
                <div class="studio-panes">
                    <div class="studio-inputs">
                        <label for="studio-jd">"Job description"</label>
                        <textarea
                            id="studio-jd"
                            rows="4"
                            placeholder="Paste a job description to prioritize relevant bullets."
                            prop:value=move || jd.get()
                            on:input=move |event| jd.set(event_value(&event))
                        ></textarea>
                        <button
                            id="studio-tailor"
                            class="btn"
                            type="button"
                            disabled=move || busy.get()
                            on:click=tailor
                        >
                            "Reorder existing bullets by match"
                        </button>
                        <label for="studio-latex">"LaTeX source"</label>
                        <textarea
                            id="studio-latex"
                            rows="16"
                            spellcheck="false"
                            placeholder="Open a .tex file or paste a complete document."
                            prop:value=move || latex.get()
                            on:input=move |event| {
                                latex.set(event_value(&event));
                                invalidate();
                            }
                        ></textarea>
                    </div>
                    <div class="studio-preview">
                        <div class="inline-actions">
                            <strong>"PDF preview"</strong>
                            {move || preview.get().map(|src| view! {
                                <a
                                    id="studio-open"
                                    class="btn"
                                    href=src
                                    target="_blank"
                                    rel="noopener"
                                >
                                    "Open PDF"
                                </a>
                            })}
                        </div>
                        <p id="studio-status" role="status">{move || studio_status.get()}</p>
                        {move || preview.get().map(|src| view! {
                            <iframe id="studio-pdf" title="Compiled resume PDF" src=src></iframe>
                        })}
                    </div>
                </div>
            </section>

            <div id="resumes-summary" class="contracts-strip" aria-label="Resume catalog summary">
                {move || summary_pills(mode.get(), &cards.get(), &summary.get(), loaded.get())}
            </div>

            <Show when=move || feedback.get().is_some()>
                <div
                    id="resumes-feedback"
                    class="vault-feedback"
                    class:is-error=move || feedback.get().is_some_and(|(_, error)| error)
                    role="status"
                >
                    {move || feedback.get().map(|(text, _)| text)}
                </div>
            </Show>

            <div
                id="resumes-static-note"
                class="info-callout"
                class:hidden=move || !snapshot.get() || !loaded.get()
                role="note"
            >
                <div class="info-callout-title">"Static Resume Variant Summary"</div>
                <p class="card-desc">{SNAPSHOT_NOTE}</p>
            </div>

            <div
                id="resumes-demo-note"
                class="info-callout"
                class:hidden=move || !demo.get()
                role="note"
            >
                <div class="info-callout-title">"Demo 1-Page Gate"</div>
                <p class="card-desc">{DEMO_NOTE}</p>
            </div>

            <div id="resumes-list" class="resumes-grid">
                {move || {
                    if !loaded.get() {
                        return view! {
                            <div class="vault-item">"Loading resumes…"</div>
                        }
                        .into_any();
                    }
                    match mode.get() {
                        ResumesMode::Live | ResumesMode::Demo => {
                            let rows = cards.get();
                            if rows.is_empty() {
                                return view! {
                                    <div class="vault-item">
                                        "No tailored PDF resumes discovered yet. Click Refresh Gate after configuring resumes."
                                    </div>
                                }
                                .into_any();
                            }
                            let is_demo = mode.get() == ResumesMode::Demo;
                            rows.into_iter()
                                .map(|card| {
                                    let count = usage.with(|counts| {
                                        counts.get(&card.filename).copied().unwrap_or(0)
                                    });
                                    view! {
                                        <ResumeCardView card=card count=count demo=is_demo on_verify=verify/>
                                    }
                                })
                                .collect_view()
                                .into_any()
                        }
                        ResumesMode::Static => {
                            let variants = summary.get().variants;
                            if variants.is_empty() {
                                return view! {
                                    <div class="vault-item">
                                        "No tailored resume variants recorded in this static snapshot yet."
                                    </div>
                                }
                                .into_any();
                            }
                            variants
                                .into_iter()
                                .map(|variant| view! { <StaticVariantCard variant=variant/> })
                                .collect_view()
                                .into_any()
                        }
                    }
                }}
            </div>
        </div>
    }
}

fn verify_message(card: &ResumeCard) -> String {
    let hash = short_hash(&card.sha256);
    let hash = if hash.is_empty() {
        "n/a".to_owned()
    } else {
        hash
    };
    if card.status.is_pass() {
        let pages = card.page_count.unwrap_or(1);
        format!(
            "PASS: {} ({pages} / 1 page, sha256 {hash}) cleared the 1-page hard gate.",
            card.filename
        )
    } else {
        let pages = card
            .page_count
            .map(|count| count.to_string())
            .unwrap_or_else(|| "?".to_owned());
        let defects = if card.defects.is_empty() {
            "exceeds 1-page hard gate".to_owned()
        } else {
            card.defects.join("; ")
        };
        format!(
            "BLOCKED: {} ({pages} pages) — {defects}. Not ready to submit.",
            card.filename
        )
    }
}

fn summary_pills(
    mode: ResumesMode,
    cards: &[ResumeCard],
    summary: &StaticResumeSummary,
    loaded: bool,
) -> impl IntoView {
    if !loaded {
        return ().into_any();
    }
    if mode == ResumesMode::Static {
        return view! {
            <span class="pill tabular">
                {format!("Unique Resume Variants: {}", summary.variants.len())}
            </span>
            <span class="pill tabular">
                {format!("Tracked Applications With Resume: {}", summary.tracked_with_resume)}
            </span>
        }
        .into_any();
    }
    let totals = ResumesSummary::from_cards(cards);
    let blocked = (totals.blocked > 0).then(|| {
        view! {
            <span class="gate-badge gate-fail">
                {format!("Blocked / Defects: {}", totals.blocked)}
            </span>
        }
    });
    view! {
        <span class="pill tabular">{format!("Total Resumes: {}", totals.total)}</span>
        <span class="pill pill-vault-unlocked tabular">
            {format!("Passed 1-Page Gate: {}", totals.passed)}
        </span>
        {blocked}
    }
    .into_any()
}

#[component]
fn ResumeCardView<F>(card: ResumeCard, count: usize, demo: bool, on_verify: F) -> impl IntoView
where
    F: Fn(String) + Copy + Send + Sync + 'static,
{
    let filename = card.filename.clone();
    let badge = card.status.badge(card.page_count);
    let footer = card.status.footer();
    let status = card.status;
    let hash = card.sha256.clone();
    view! {
        <article class=card_class(status)>
            <div class="resume-card-head">
                <span class="resume-filename">{card.filename.clone()}</span>
                <span class=badge_class(status)>{badge}</span>
            </div>
            <div class="resume-meta-row">
                <span class="chip">{card.track.clone()}</span>
                <span class="chip tabular">{usage_label(count)}</span>
                <span class="chip">{card.page_size.clone()}</span>
                {(!hash.is_empty()).then(|| view! {
                    <span class="chip" title=hash.clone()>{format!("sha256:{}", short_hash(&hash))}</span>
                })}
                {card.grounded_claims_only.then(|| view! {
                    <span class="chip">"Grounded Claims Only"</span>
                })}
                {demo.then(|| view! {
                    <span class="pill pill-vault-unlocked tabular">"Demo 1-Page Gate"</span>
                })}
            </div>
            {(!card.defects.is_empty()).then(|| view! {
                <ul class="resume-defects">
                    {card.defects.iter().map(|defect| view! { <li>{defect.clone()}</li> }).collect_view()}
                </ul>
            })}
            <div class="resume-card-footer">
                <span class="card-desc">{footer}</span>
                <button
                    class="btn btn-sm"
                    type="button"
                    on:click=move |_| on_verify(filename.clone())
                >
                    "Re-Verify Gate"
                </button>
            </div>
        </article>
    }
}

#[component]
fn StaticVariantCard(variant: StaticResumeVariant) -> impl IntoView {
    let tracks = if variant.tracks.is_empty() {
        vec!["General Track".to_owned()]
    } else {
        variant.tracks.clone()
    };
    view! {
        <article class="resume-card">
            <div class="resume-card-head">
                <span class="resume-filename">{variant.filename}</span>
                <span class="gate-badge gate-static">{static_count_label(variant.count)}</span>
            </div>
            <div class="resume-meta-row">
                {tracks.into_iter().map(|track| view! { <span class="chip">{track}</span> }).collect_view()}
            </div>
            <div class="resume-card-footer">
                <span class="card-desc tabular">{static_active_label(variant.active)}</span>
                <span class="chip">"Static Snapshot"</span>
            </div>
        </article>
    }
}

/// Keeps the catalog route referenced so this module fails to build if it moves.
#[allow(dead_code)]
fn _list_resumes_decodes(reply: &hunt_api::HttpReply) -> Result<Value, HuntApiError> {
    decode_http(&ListResumes, reply)
}
