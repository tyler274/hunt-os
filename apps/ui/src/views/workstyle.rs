//! Work Style Assessment tab.
//!
//! A forced-choice practice runner. The session plan and coaching come from
//! [`crate::workstyle`]. Saved history loads through [`ListWorkStyleSessions`]. Finishing posts
//! the answers through [`SaveWorkStyleSession`] and renders only the report the host returns;
//! this view does not score the session. A static snapshot or a missing host keeps the prompts
//! readable and refuses the submission: practice history is local SQLite and is never part of
//! a public export.

use hunt_api::routes::{ListWorkStyleSessions, SaveWorkStyleSession};
use hunt_api::{HuntApiError, HuntClient, TransportKind};
use hunt_domain::assessment::{ChoiceStrength, RolePreset, SessionMode};
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;

use crate::browser::loopback_client;
use crate::workstyle::{
    builtin_corpus_summary, can_persist, choice_caption, choice_key, choices, guide,
    history_from_json, preset_options, report_from_host, role_options, saved_session_id,
    weak_focus_note, CoachCard, GuideContent, HistoryLoad, HistoryRow, PromptCard, ReportView,
    Runner, Setup, HISTORY_EMPTY_NOTE, LOCAL_ONLY_NOTE, SAVE_UNAVAILABLE,
};

const SAVING: &str = "Saving to local SQLite…";
const HOST_SCORE_FAILED: &str = "The host did not return a scored report.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Setup,
    Runner,
    Results,
}

/// The Work Style tab. `active` is true while its panel is the selected one.
#[component]
pub fn WorkStyleView(active: Signal<bool>) -> impl IntoView {
    let stage = RwSignal::new(Stage::Setup);
    let setup = RwSignal::new(Setup::exam_quick(RolePreset::AmazonSde, String::new()));
    let history = RwSignal::new(None::<HistoryLoad>);
    let read_only = RwSignal::new(false);
    let history_note = RwSignal::new(String::new());
    let runner = RwSignal::new(None::<Runner>);
    let report = RwSignal::new(None::<ReportView>);
    let debrief = RwSignal::new(None::<usize>);
    let guide_open = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let save_status = RwSignal::new(String::new());
    let guide_content = guide();

    let load_history = move || {
        spawn_local(async move {
            let client = loopback_client();
            // A published snapshot has no work-style export. The runner still
            // works; finished sessions stay on this screen.
            if client.transport() == TransportKind::StaticSnapshot {
                read_only.set(true);
                history.set(None);
                history_note.set(LOCAL_ONLY_NOTE.to_owned());
                return;
            }
            match client
                .call(&ListWorkStyleSessions { limit: Some(10) })
                .await
            {
                Ok(body) => match history_from_json(&body) {
                    Ok(loaded) => {
                        read_only.set(false);
                        history_note.set(loaded.note.clone());
                        history.set(Some(loaded));
                    }
                    Err(message) => history_note.set(message),
                },
                Err(HuntApiError::ReadOnlySnapshot { .. })
                | Err(HuntApiError::Transport(_))
                | Err(HuntApiError::Http { status: 0, .. }) => {
                    read_only.set(true);
                    history.set(None);
                    history_note.set(LOCAL_ONLY_NOTE.to_owned());
                }
                Err(other) => history_note.set(format!("Could not load saved sessions: {other}")),
            }
        });
    };

    Effect::new(move |_| {
        if active.get() && history_note.get_untracked().is_empty() {
            history_note.set(HISTORY_EMPTY_NOTE.to_owned());
            load_history();
        }
    });

    // 1–4 choose, Enter advances, Backspace goes back. Escape closes the guide.
    // Typing in a field, and any other tab, leaves the keys alone.
    let key_listener = window_event_listener(ev::keydown, move |event| {
        if !active.get_untracked() {
            return;
        }
        if event.key() == "Escape" && guide_open.get_untracked() {
            event.prevent_default();
            guide_open.set(false);
            return;
        }
        if stage.get_untracked() != Stage::Runner || guide_open.get_untracked() {
            return;
        }
        if event.ctrl_key() || event.meta_key() || event.alt_key() {
            return;
        }
        let typing = event_target_is_field(&event);
        // Number keys still answer while a choice pill is focused. Text fields, and
        // Enter or Backspace on a control, are left to the browser.
        if typing && !matches!(event.key().as_str(), "1" | "2" | "3" | "4") {
            return;
        }
        let Some(mut current) = runner.get_untracked() else {
            return;
        };
        match event.key().as_str() {
            "1" | "2" | "3" | "4" => {
                event.prevent_default();
                let index = event.key().as_bytes()[0] - b'1';
                current.choose(choices()[usize::from(index)]);
                runner.set(Some(current));
            }
            "Enter" if !typing => {
                event.prevent_default();
                advance(
                    current,
                    runner,
                    report,
                    stage,
                    debrief,
                    save_status,
                    read_only,
                );
            }
            "Backspace" if !typing => {
                event.prevent_default();
                current.back();
                runner.set(Some(current));
            }
            _ => {}
        }
    });
    on_cleanup(move || key_listener.remove());

    let card = Signal::derive(move || runner.get().and_then(|current| current.card().ok()));
    let coach = Signal::derive(move || {
        runner
            .get()
            .and_then(|current| current.coach().ok().flatten())
    });
    let debrief_card = Signal::derive(move || {
        let view = report.get()?;
        let current = runner.get()?;
        let position = debrief.get()?;
        let responses = current.responses().ok()?;
        view.debrief_card(&responses, position)
    });
    let weak_ready = Signal::derive(move || {
        history
            .get()
            .is_some_and(|loaded| !loaded.latest_scores.is_empty())
    });

    let start = move |event: SubmitEvent| {
        event.prevent_default();
        let form = setup.get_untracked();
        let prior = history.get_untracked().map(|loaded| loaded.latest_scores);
        match Runner::start(&form, prior.as_deref()) {
            Ok(started) => {
                error.set(None);
                report.set(None);
                debrief.set(None);
                save_status.set(String::new());
                runner.set(Some(started));
                stage.set(Stage::Runner);
            }
            Err(message) => error.set(Some(message)),
        }
    };

    let choose = move |choice: ChoiceStrength| {
        if let Some(mut current) = runner.get_untracked() {
            current.choose(choice);
            runner.set(Some(current));
        }
    };

    let go_back = move |_| {
        if let Some(mut current) = runner.get_untracked() {
            current.back();
            runner.set(Some(current));
        }
    };

    let go_next = move |_| {
        if let Some(current) = runner.get_untracked() {
            advance(
                current,
                runner,
                report,
                stage,
                debrief,
                save_status,
                read_only,
            );
        }
    };

    let abandon = move |_| {
        runner.set(None);
        report.set(None);
        stage.set(Stage::Setup);
    };

    let restart = move |_| {
        runner.set(None);
        report.set(None);
        debrief.set(None);
        save_status.set(String::new());
        stage.set(Stage::Setup);
        setup.update(|form| form.seed.clear());
        load_history();
    };

    view! {
        <div class="card wsa-shell">
            <div class="card-head">
                <div>
                    <h2 id="wsa-title">"Work Style Assessment"</h2>
                    <p class="card-desc">
                        "Original forced-choice practice items in the format of Amazon's Work Style Assessment. The local host scores the finished session; this tab shows that report and does not score it again."
                    </p>
                </div>
                <div class="wsa-head-controls">
                    <span class="pill tabular">"Rust engine"</span>
                    <button
                        class="btn btn-sm"
                        type="button"
                        aria-controls="wsa-guide-drawer"
                        aria-expanded=move || guide_open.get().to_string()
                        on:click=move |_| guide_open.set(true)
                    >
                        "Candidate Guide & Methodology"
                    </button>
                </div>
            </div>

            <p class="wsa-error" class:hidden=move || error.get().is_none() role="alert">
                {move || error.get().unwrap_or_default()}
            </p>

            <Show when=move || stage.get() == Stage::Setup>
                <SetupStage
                    setup=setup
                    history=history
                    history_note=history_note
                    weak_ready=weak_ready
                    on_start=start
                />
            </Show>
            <Show when=move || stage.get() == Stage::Runner>
                <RunnerStage
                    card=card
                    coach=coach
                    save_status=save_status
                    on_choose=choose
                    on_back=go_back
                    on_next=go_next
                    on_abandon=abandon
                />
            </Show>
            <Show when=move || stage.get() == Stage::Results>
                <ResultsStage
                    report=report
                    debrief=debrief
                    debrief_card=debrief_card
                    save_status=save_status
                    on_restart=restart
                />
            </Show>
        </div>
        <GuideDrawer open=guide_open content=guide_content/>
    }
}

fn advance(
    mut current: Runner,
    runner: RwSignal<Option<Runner>>,
    report: RwSignal<Option<ReportView>>,
    stage: RwSignal<Stage>,
    debrief: RwSignal<Option<usize>>,
    save_status: RwSignal<String>,
    read_only: RwSignal<bool>,
) {
    match current.advance() {
        Ok(false) => runner.set(Some(current)),
        Ok(true) => {
            finish_on_host(
                current,
                runner,
                report,
                stage,
                debrief,
                save_status,
                read_only,
            );
        }
        Err(_) => runner.set(Some(current)),
    }
}

/// The results screen opens only after the host scores the session. A snapshot or a
/// missing host cannot store a new submission, so the runner stays put and shows no score.
fn finish_on_host(
    current: Runner,
    runner: RwSignal<Option<Runner>>,
    report: RwSignal<Option<ReportView>>,
    stage: RwSignal<Stage>,
    debrief: RwSignal<Option<usize>>,
    save_status: RwSignal<String>,
    read_only: RwSignal<bool>,
) {
    // Read-only is decided before the request. The view does not score the session itself.
    if !can_persist(read_only.get_untracked()) {
        runner.set(Some(current));
        save_status.set(SAVE_UNAVAILABLE.to_owned());
        return;
    }
    let Ok(body) = current.save_body() else {
        runner.set(Some(current));
        save_status.set("Answer every item before finishing the session.".to_owned());
        return;
    };
    let plan = current.plan().item_ids.clone();
    runner.set(Some(current));
    save_status.set(SAVING.to_owned());
    spawn_local(async move {
        match loopback_client().call(&SaveWorkStyleSession(body)).await {
            Ok(saved) => match report_from_host(&saved, &plan) {
                Ok(view) => {
                    let label = match saved_session_id(&saved) {
                        Some(id) => format!("Saved locally as {id}."),
                        None => "Saved locally.".to_owned(),
                    };
                    save_status.set(label);
                    report.set(Some(view));
                    debrief.set(None);
                    stage.set(Stage::Results);
                }
                Err(_) => save_status.set(HOST_SCORE_FAILED.to_owned()),
            },
            Err(HuntApiError::ReadOnlySnapshot { .. })
            | Err(HuntApiError::Transport(_))
            | Err(HuntApiError::Http { status: 0, .. }) => {
                read_only.set(true);
                save_status.set(SAVE_UNAVAILABLE.to_owned());
            }
            Err(other) => save_status.set(format!("Save failed: {other}")),
        }
    });
}

#[component]
fn SetupStage(
    setup: RwSignal<Setup>,
    history: RwSignal<Option<HistoryLoad>>,
    history_note: RwSignal<String>,
    weak_ready: Signal<bool>,
    on_start: impl Fn(SubmitEvent) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let corpus = builtin_corpus_summary();
    view! {
        <form class="wsa-setup" aria-label="Start a practice session" on:submit=on_start>
            <fieldset class="wsa-fieldset">
                <legend>"Mode"</legend>
                <div class="wsa-mode-row">
                    <ModeOption
                        setup=setup
                        mode=SessionMode::ExamSimulation
                        title="Exam Simulation"
                        detail="No hints. Full dashboard and per-question debrief at the end."
                    />
                    <ModeOption
                        setup=setup
                        mode=SessionMode::Training
                        title="Training / Coach"
                        detail="After each answer: traits, polarity, More vs Most, conflicts and LPs."
                    />
                </div>
            </fieldset>
            <div class="wsa-setup-grid">
                <div class="discover-field">
                    <label class="field-label" for="wsa-preset">"Session"</label>
                    <select
                        id="wsa-preset"
                        class="search-input"
                        on:change=move |event| {
                            let value = event_value(&event);
                            setup.update(|form| form.preset = value);
                        }
                    >
                        {preset_options()
                            .into_iter()
                            .map(|(id, label, items)| {
                                let selected = id == "quick_drill";
                                view! {
                                    <option
                                        value=id
                                        selected=selected
                                        disabled=move || id == "weak_trait_focus" && !weak_ready.get()
                                    >
                                        {format!("{label} ({items} items)")}
                                    </option>
                                }
                            })
                            .collect_view()}
                    </select>
                </div>
                <div class="discover-field">
                    <label class="field-label" for="wsa-role">"Target role profile"</label>
                    <select
                        id="wsa-role"
                        class="search-input"
                        on:change=move |event| {
                            if let Ok(role) = RolePreset::parse(&event_value(&event)) {
                                setup.update(|form| form.role = role);
                            }
                        }
                    >
                        {role_options()
                            .into_iter()
                            .map(|role| view! {
                                <option value=role.as_str() selected=role == RolePreset::AmazonSde>
                                    {role.label()}
                                </option>
                            })
                            .collect_view()}
                    </select>
                </div>
                <div class="discover-field">
                    <label class="field-label" for="wsa-seed">"Seed"</label>
                    <input
                        id="wsa-seed"
                        class="search-input tabular"
                        type="text"
                        inputmode="numeric"
                        autocomplete="off"
                        aria-describedby="wsa-seed-hint"
                        prop:value=move || setup.get().seed
                        on:input=move |event| {
                            let value = event_value(&event);
                            setup.update(|form| form.seed = value);
                        }
                    />
                    <small id="wsa-seed-hint" class="card-desc">
                        "The same seed, session and mode always produce the same items."
                    </small>
                </div>
            </div>
            <p class="card-desc">{move || weak_focus_note(weak_ready.get())}</p>
            <div class="wsa-setup-actions">
                <button class="btn btn-primary" type="submit">"Start session"</button>
                <span class="card-desc tabular">{corpus}</span>
            </div>
            <section class="wsa-history" aria-labelledby="wsa-history-title">
                <h3 id="wsa-history-title">"Saved progress"</h3>
                <p class="card-desc">{move || history_note.get()}</p>
                <ol class="wsa-history-list">
                    {move || history.get().map(|loaded| history_rows(loaded.rows)).unwrap_or_default()}
                </ol>
            </section>
        </form>
    }
}

fn history_rows(rows: Vec<HistoryRow>) -> impl IntoView {
    rows.into_iter()
        .map(|row| {
            view! {
                <li class="wsa-history-row">
                    <span class="tabular">{row.when}</span>
                    <span>{format!("{} · {}", row.preset, row.mode)}</span>
                    <span class="tabular">{row.progress}</span>
                    <span class="tabular">{row.consistency}</span>
                    <span class="tabular">{row.fit}</span>
                </li>
            }
        })
        .collect_view()
}

#[component]
fn ModeOption(
    setup: RwSignal<Setup>,
    mode: SessionMode,
    title: &'static str,
    detail: &'static str,
) -> impl IntoView {
    view! {
        <label class="wsa-mode-option">
            <input
                type="radio"
                name="wsa-mode"
                value=mode.as_str()
                prop:checked=move || setup.get().mode == mode
                on:change=move |_| setup.update(|form| form.mode = mode)
            />
            <span>
                <strong>{title}</strong>
                <small>{detail}</small>
            </span>
        </label>
    }
}

#[component]
fn RunnerStage<C, B, N, A>(
    card: Signal<Option<PromptCard>>,
    coach: Signal<Option<CoachCard>>,
    save_status: RwSignal<String>,
    on_choose: C,
    on_back: B,
    on_next: N,
    on_abandon: A,
) -> impl IntoView
where
    C: Fn(ChoiceStrength) + Copy + Send + Sync + 'static,
    B: Fn(leptos::ev::MouseEvent) + Copy + Send + Sync + 'static,
    N: Fn(leptos::ev::MouseEvent) + Copy + Send + Sync + 'static,
    A: Fn(leptos::ev::MouseEvent) + Copy + Send + Sync + 'static,
{
    view! {
        <section class="wsa-runner" aria-label="Assessment question">
            {move || card.get().map(|prompt| prompt_view(prompt, on_choose, on_back, on_next))}
            <p
                class="card-desc wsa-save-status"
                class:hidden=move || save_status.get().is_empty()
                role="status"
            >
                {move || save_status.get()}
            </p>
            <Show when=move || coach.get().is_some()>
                <details class="wsa-coach" open>
                    <summary>"Coach breakdown"</summary>
                    <div class="wsa-coach-body" aria-live="polite">
                        {move || coach.get().map(coach_view)}
                    </div>
                </details>
            </Show>
            <button class="btn btn-sm btn-ghost" type="button" on:click=on_abandon>
                "Abandon session"
            </button>
        </section>
    }
}

fn prompt_view<C, B, N>(prompt: PromptCard, on_choose: C, on_back: B, on_next: N) -> impl IntoView
where
    C: Fn(ChoiceStrength) + Copy + Send + Sync + 'static,
    B: Fn(leptos::ev::MouseEvent) + Copy + Send + Sync + 'static,
    N: Fn(leptos::ev::MouseEvent) + Copy + Send + Sync + 'static,
{
    let answered = prompt.answered;
    let total = prompt.total.max(1);
    let width = prompt.progress_percent;
    let can_advance = prompt.can_advance;
    let can_go_back = prompt.can_go_back;
    let selected = prompt.selected;
    view! {
        <div class="wsa-progress-row">
            <span class="tabular">{prompt.position_label.clone()}</span>
            <span class="chip">{prompt.mode_label}</span>
        </div>
        <div
            class="wsa-progress-track"
            role="progressbar"
            aria-label="Session progress"
            aria-valuemin="0"
            aria-valuemax=total
            aria-valuenow=answered
            aria-valuetext=format!("{answered} of {total} answered")
        >
            <svg class="wsa-progress-svg" viewBox="0 0 100 6" preserveAspectRatio="none" aria-hidden="true">
                <rect class="wsa-progress-fill" x="0" y="0" height="6" width=width></rect>
            </svg>
        </div>
        <article class="wsa-card">
            <div class="wsa-statements">
                <p class="wsa-statement wsa-statement-left">{prompt.left.text.clone()}</p>
                <p class="wsa-statement wsa-statement-right">{prompt.right.text.clone()}</p>
            </div>
            <div class="wsa-choices" role="radiogroup" aria-label="Which statement is more like you?">
                {left_pills(selected, on_choose)}
                <span class="wsa-or" aria-hidden="true">"< or >"</span>
                {right_pills(selected, on_choose)}
            </div>
            <div class="wsa-nav-row">
                <button class="btn" type="button" disabled=move || !can_go_back on:click=on_back>
                    "← Back"
                </button>
                <span class="card-desc wsa-shortcuts">"Keys: 1–4 choose · Enter next · Backspace back"</span>
                <button
                    class="btn btn-primary"
                    type="button"
                    disabled=move || !can_advance
                    on:click=on_next
                >
                    {prompt.advance_label}
                </button>
            </div>
        </article>
    }
}

fn left_pills<C>(selected: Option<ChoiceStrength>, on_choose: C) -> impl IntoView
where
    C: Fn(ChoiceStrength) + Copy + 'static,
{
    choice_pills(
        [ChoiceStrength::MostLikeLeft, ChoiceStrength::MoreLikeLeft],
        selected,
        on_choose,
    )
}

fn right_pills<C>(selected: Option<ChoiceStrength>, on_choose: C) -> impl IntoView
where
    C: Fn(ChoiceStrength) + Copy + 'static,
{
    choice_pills(
        [ChoiceStrength::MoreLikeRight, ChoiceStrength::MostLikeRight],
        selected,
        on_choose,
    )
}

fn choice_pills<C>(
    pills: [ChoiceStrength; 2],
    selected: Option<ChoiceStrength>,
    on_choose: C,
) -> impl IntoView
where
    C: Fn(ChoiceStrength) + Copy + 'static,
{
    pills
        .into_iter()
        .map(|choice| {
            let checked = selected == Some(choice);
            view! {
                <label class="wsa-pill">
                    <input
                        type="radio"
                        name="wsa-choice"
                        value=choice.as_str()
                        prop:checked=checked
                        on:change=move |_| on_choose(choice)
                    />
                    <span>{choice_caption(choice)}</span>
                    <kbd>{choice_key(choice)}</kbd>
                </label>
            }
        })
        .collect_view()
}

fn coach_view(card: CoachCard) -> impl IntoView {
    let consistent = card.consistent;
    view! {
        <div class="wsa-feedback">
            <div class="wsa-feedback-head">
                <span class="chip">{card.heading.clone()}</span>
                <span class="wsa-feedback-choice">{card.choice.clone()}</span>
            </div>
            <div class="wsa-sides">
                {side_view(&card.left)}
                {side_view(&card.right)}
            </div>
            <div class="wsa-feedback-section">
                <h4>"More vs Most for this pair"</h4>
                <p>{card.strength_note.clone()}</p>
                <p class="card-desc">{card.pair_explanation.clone()}</p>
            </div>
            <div class="wsa-feedback-section">
                <h4>"Consistency with earlier answers"</h4>
                <Show when=move || consistent fallback=|| ()>
                    <p class="wsa-ok">"No conflict with earlier answers on this trait pair."</p>
                </Show>
                {card
                    .conflicts
                    .iter()
                    .map(|note| view! { <p class="wsa-warn">{note.clone()}</p> })
                    .collect_view()}
                {card.negative_warning.clone().map(|warning| view! { <p class="wsa-warn">{warning}</p> })}
            </div>
            <div class="wsa-feedback-section">
                <h4>"Why this pair"</h4>
                <p>{card.rationale.clone()}</p>
                <p class="wsa-tip">{card.coaching_tip.clone()}</p>
            </div>
            <div class="wsa-feedback-section">
                <h4>"Related Leadership Principles"</h4>
                <ul class="wsa-lp-notes">
                    {card
                        .principles
                        .iter()
                        .map(|(label, summary)| view! {
                            <li><strong>{label.clone()}</strong>" — "{summary.clone()}</li>
                        })
                        .collect_view()}
                </ul>
            </div>
        </div>
    }
}

fn side_view(side: &crate::workstyle::CoachSide) -> impl IntoView {
    let polarity_class = format!("chip wsa-polarity {}", side.polarity_class);
    let delta_class = if side.negative {
        "wsa-delta tabular is-neg"
    } else {
        "wsa-delta tabular"
    };
    view! {
        <div class="wsa-side" class:is-chosen=side.chosen>
            <div class="wsa-side-head">
                <span class="wsa-side-label">{side.which}</span>
                <span class=polarity_class>{side.polarity}</span>
                <span class=delta_class>{side.delta.clone()}</span>
            </div>
            <p class="wsa-side-text">{side.text.clone()}</p>
            <p class="wsa-side-trait">{side.trait_label.clone()}</p>
        </div>
    }
}

#[component]
fn ResultsStage<R>(
    report: RwSignal<Option<ReportView>>,
    debrief: RwSignal<Option<usize>>,
    debrief_card: Signal<Option<CoachCard>>,
    save_status: RwSignal<String>,
    on_restart: R,
) -> impl IntoView
where
    R: Fn(leptos::ev::MouseEvent) + Copy + Send + Sync + 'static,
{
    view! {
        <section class="wsa-results" aria-label="Assessment results">
            {move || report.get().map(|view| results_body(view, debrief, debrief_card, save_status, on_restart))}
        </section>
    }
}

fn results_body<R>(
    view: ReportView,
    debrief: RwSignal<Option<usize>>,
    debrief_card: Signal<Option<CoachCard>>,
    save_status: RwSignal<String>,
    on_restart: R,
) -> impl IntoView
where
    R: Fn(leptos::ev::MouseEvent) + Copy + Send + Sync + 'static,
{
    let radar = view.radar.clone();
    let clean = view.findings.is_empty();
    let covered = view.recommendations.is_empty();
    view! {
        <div class="wsa-results-head">
            <div class="wsa-kpis">
                <div class="wsa-kpi">
                    <span class="wsa-kpi-label">"Consistency"</span>
                    <span class="wsa-kpi-value tabular">{format!("{}/100", view.consistency)}</span>
                </div>
                <div class="wsa-kpi">
                    <span class="wsa-kpi-label">"Role fit"</span>
                    <span class="wsa-kpi-value tabular">{format!("{}/100", view.fit)}</span>
                </div>
                <div class="wsa-kpi">
                    <span class="wsa-kpi-label">"Answered"</span>
                    <span class="wsa-kpi-value tabular">{view.answered.to_string()}</span>
                </div>
            </div>
            <div class="wsa-results-actions">
                <span class="card-desc" role="status">{move || save_status.get()}</span>
                <button class="btn btn-primary btn-sm" type="button" on:click=on_restart>
                    "New session"
                </button>
            </div>
        </div>
        <div class="wsa-results-grid">
            <section class="wsa-panel" aria-labelledby="wsa-traits-title">
                <h3 id="wsa-traits-title">"Trait profile"</h3>
                <p class="card-desc">
                    "Bars are your normalized 0–100 scores; the shaded band is the selected role's target."
                </p>
                <div class="wsa-trait-bars">
                    {view
                        .traits
                        .into_iter()
                        .map(|bar| {
                            view! {
                                <div class="wsa-bar-row">
                                    <div class="wsa-bar-head">
                                        <span>{bar.label.clone()}</span>
                                        <span class="tabular">{bar.score.clone()}</span>
                                    </div>
                                    <div class="wsa-bar-track">{trait_bar_svg(&bar)}</div>
                                    <span class="wsa-bar-meta card-desc">{bar.meta.clone()}</span>
                                </div>
                            }
                        })
                        .collect_view()}
                </div>
            </section>
            <section class="wsa-panel" aria-labelledby="wsa-radar-title">
                <h3 id="wsa-radar-title">"Radar"</h3>
                <div class="wsa-radar">
                    <svg
                        class="wsa-radar-svg"
                        viewBox=format!("0 0 {} {}", radar.size, radar.size)
                        role="img"
                        aria-label=radar.label.clone()
                    >
                        {radar
                            .rings
                            .iter()
                            .map(|ring| view! {
                                <polygon class=ring.class_name points=ring.points.clone()></polygon>
                            })
                            .collect_view()}
                        <polygon class=radar.band.class_name points=radar.band.points.clone()></polygon>
                        {radar
                            .axes
                            .iter()
                            .map(|(x, y)| view! {
                                <line
                                    class="wsa-radar-axis"
                                    x1=radar.center
                                    y1=radar.center
                                    x2=*x
                                    y2=*y
                                ></line>
                            })
                            .collect_view()}
                        {radar
                            .labels
                            .iter()
                            .map(|label| view! {
                                <text
                                    class="wsa-radar-label"
                                    x=label.x
                                    y=label.y
                                    text-anchor=label.anchor
                                    dominant-baseline="middle"
                                >
                                    {label.text.clone()}
                                </text>
                            })
                            .collect_view()}
                        <polygon class=radar.score.class_name points=radar.score.points.clone()></polygon>
                    </svg>
                    <p class="card-desc">"Filled shape: your scores. Dashed outline: role band minimum."</p>
                </div>
            </section>
            <section class="wsa-panel" aria-labelledby="wsa-lp-title">
                <h3 id="wsa-lp-title">"Leadership Principle alignment"</h3>
                <ol class="wsa-lp-list">
                    {view
                        .principles
                        .iter()
                        .map(|row| view! {
                            <li class="wsa-lp-row">
                                <div class="wsa-lp-head">
                                    <span class="wsa-lp-name">{row.label.clone()}</span>
                                    <span class="tabular">{row.score.to_string()}</span>
                                </div>
                                <div class="wsa-mini-track">
                                    <svg
                                        class="wsa-mini-svg"
                                        viewBox="0 0 100 6"
                                        preserveAspectRatio="none"
                                        aria-hidden="true"
                                    >
                                        <rect class="wsa-mini-fill" x="0" y="0" height="6" width=row.score></rect>
                                    </svg>
                                </div>
                                <p class="card-desc">{row.summary.clone()}</p>
                            </li>
                        })
                        .collect_view()}
                </ol>
            </section>
            <section class="wsa-panel" aria-labelledby="wsa-audit-title">
                <h3 id="wsa-audit-title">"Consistency & transitivity audit"</h3>
                <p class="card-desc">{view.audit_summary.clone()}</p>
                <ul class="wsa-audit-list">
                    <Show when=move || clean fallback=|| ()>
                        <li class="wsa-ok">
                            "No reversals, cycles or negative \"Most like me\" answers."
                        </li>
                    </Show>
                    {view
                        .findings
                        .iter()
                        .map(|finding| {
                            let class_name = format!("wsa-finding {}", finding.severity_class);
                            let severity = finding.severity.clone();
                            view! {
                                <li class=class_name>
                                    <div class="wsa-finding-head">
                                        <strong>{finding.title}</strong>
                                        <Show when=move || !severity.is_empty() fallback=|| ()>
                                            <span class="chip">{severity.clone()}</span>
                                        </Show>
                                    </div>
                                    <p>{finding.explanation.clone()}</p>
                                    <Show when=move || !finding.citations.is_empty() fallback=|| ()>
                                        <div class="wsa-cites">
                                            <span class="card-desc">"Review: "</span>
                                            {finding
                                                .citations
                                                .iter()
                                                .map(|position| {
                                                    let position = *position;
                                                    view! {
                                                        <button
                                                            class="wsa-cite"
                                                            type="button"
                                                            on:click=move |_| debrief.set(Some(position))
                                                        >
                                                            {format!("Q{}", position + 1)}
                                                        </button>
                                                    }
                                                })
                                                .collect_view()}
                                        </div>
                                    </Show>
                                </li>
                            }
                        })
                        .collect_view()}
                </ul>
            </section>
            <section class="wsa-panel wsa-panel-wide" aria-labelledby="wsa-role-title">
                <h3 id="wsa-role-title">"Role fit & coaching"</h3>
                <p class="card-desc">{view.role_summary.clone()}</p>
                <ul class="wsa-role-recs">
                    <Show when=move || covered fallback=|| ()>
                        <li class="wsa-ok">"Every measured trait is inside the target band."</li>
                    </Show>
                    {view
                        .recommendations
                        .iter()
                        .map(|row| {
                            let class_name = format!("wsa-rec {}", row.priority_class);
                            view! {
                                <li class=class_name>
                                    <div class="wsa-rec-head">
                                        <span class="chip">{row.priority}</span>
                                        <strong>{row.title.clone()}</strong>
                                    </div>
                                    <p>{row.detail.clone()}</p>
                                </li>
                            }
                        })
                        .collect_view()}
                </ul>
            </section>
            <section class="wsa-panel wsa-panel-wide" aria-labelledby="wsa-debrief-title">
                <h3 id="wsa-debrief-title">"Per-question debrief"</h3>
                <p class="card-desc">"Select a question to see how it was scored and why."</p>
                <ol class="wsa-debrief-list">
                    {view
                        .debrief
                        .iter()
                        .map(|row| {
                            let position = row.position;
                            view! {
                                <li>
                                    <button
                                        class="wsa-debrief-btn"
                                        class:is-active=move || debrief.get() == Some(position)
                                        type="button"
                                        on:click=move |_| debrief.set(Some(position))
                                    >
                                        <span class="tabular">{row.label.clone()}</span>
                                        <span class="wsa-debrief-choice">{row.detail.clone()}</span>
                                    </button>
                                </li>
                            }
                        })
                        .collect_view()}
                </ol>
                <div class="wsa-coach-body wsa-debrief-detail" class:hidden=move || debrief_card.get().is_none() aria-live="polite">
                    {move || debrief_card.get().map(coach_view)}
                </div>
            </section>
        </div>
        <p class="card-desc wsa-provenance">{view.provenance.clone()}</p>
    }
}

#[component]
fn GuideDrawer(open: RwSignal<bool>, content: GuideContent) -> impl IntoView {
    let kinds = content.pair_kinds.clone();
    let traits = content.traits.clone();
    view! {
        <div
            class="guide-drawer-backdrop"
            class:hidden=move || !open.get()
            aria-hidden="true"
            on:click=move |_| open.set(false)
        ></div>
        <aside
            id="wsa-guide-drawer"
            class="guide-drawer wsa-guide-drawer"
            class:hidden=move || !open.get()
            role="dialog"
            aria-modal="true"
            aria-labelledby="wsa-guide-title"
        >
            <div class="guide-drawer-head">
                <div>
                    <h2 id="wsa-guide-title">"Candidate Guide & Methodology"</h2>
                    <p class="card-desc">
                        "How this simulator works and how to answer authentically and consistently"
                    </p>
                </div>
                <button
                    class="btn btn-sm btn-ghost"
                    type="button"
                    aria-label="Close Candidate Guide"
                    on:click=move |_| open.set(false)
                >
                    "×"
                </button>
            </div>
            <div class="wsa-guide-body">
                <section aria-labelledby="wsa-g-prov">
                    <h3 id="wsa-g-prov">"Provenance"</h3>
                    <p>{content.provenance.clone()}</p>
                    <p class="card-desc">
                        "Sources: "
                        <a href=content.principles_url target="_blank" rel="noopener noreferrer">
                            "Amazon Leadership Principles"
                        </a>
                        " · "
                        {content.citation}
                    </p>
                </section>
                <section aria-labelledby="wsa-g-format">
                    <h3 id="wsa-g-format">"The format"</h3>
                    <p>
                        "Each question shows two statements. Pick the side that describes you better, and how strongly: "
                        <strong>"Most like me"</strong>
                        " is a clear preference, "
                        <strong>"More like me"</strong>
                        " is a close call. There is no neutral option, so every answer is a trade-off between the two traits."
                    </p>
                </section>
                <section aria-labelledby="wsa-g-kinds">
                    <h3 id="wsa-g-kinds">"The four pair archetypes"</h3>
                    <dl class="wsa-guide-kinds">
                        {kinds
                            .into_iter()
                            .map(|(label, explanation)| view! {
                                <dt>{label}</dt>
                                <dd>{explanation}</dd>
                            })
                            .collect_view()}
                    </dl>
                </section>
                <section aria-labelledby="wsa-g-ipsative">
                    <h3 id="wsa-g-ipsative">"Ipsative trade-offs"</h3>
                    <p>
                        "Forced-choice scores are relative: raising one trait always lowers another, so the result is your priority order, not an absolute level. A side earns +2 for Most or +1 for More, scaled by its polarity (positive ×2, hedged ×1, negative ×−2); the other side gets the opposite. Each trait's raw total is normalized to 0–100 against the largest swing its items allowed."
                    </p>
                </section>
                <section aria-labelledby="wsa-g-traps">
                    <h3 id="wsa-g-traps">"Consistency and transitivity traps"</h3>
                    <ul>
                        <li>
                            <strong>"Reversals:"</strong>
                            " every trait pair appears more than once with reworded statements and swapped sides. Favoring A over B once and B over A later reads as inconsistency, especially with two \"Most\" answers."
                        </li>
                        <li>
                            <strong>"Cycles:"</strong>
                            " if you rank A above B, B above C and C above A, no stable priority order exists."
                        </li>
                        <li>
                            <strong>"Negative \"Most like me\":"</strong>
                            " the strongest possible admission of a weakness. Fine when true, but make sure it reflects a persistent pattern."
                        </li>
                    </ul>
                </section>
                <section aria-labelledby="wsa-g-prep">
                    <h3 id="wsa-g-prep">"Building an authentic, consistent profile"</h3>
                    <ol>
                        <li>"Anchor each trait in a real story before the test. Answer from what you did, not what you wish you did."</li>
                        <li>"Decide your genuine priority order between strengths that compete (for example speed versus thoroughness)."</li>
                        <li>"Reserve \"Most like me\" for stable preferences; use \"More like me\" for close calls."</li>
                        <li>"Use Training mode to see where your answers contradict each other, then reflect on which answer is actually true."</li>
                        <li>"Do not try to game the test. Coaching here is about self-understanding and consistency; the real assessment uses different items."</li>
                    </ol>
                </section>
                <section aria-labelledby="wsa-g-traits">
                    <h3 id="wsa-g-traits">"Traits and Leadership Principles"</h3>
                    <dl class="wsa-guide-traits">
                        {traits
                            .into_iter()
                            .map(|trait_row| view! {
                                <dt>{trait_row.label}</dt>
                                <dd>
                                    {trait_row.description}
                                    <span class="wsa-guide-lps">
                                        {format!("Leadership Principles: {}", trait_row.principles)}
                                    </span>
                                </dd>
                            })
                            .collect_view()}
                    </dl>
                </section>
            </div>
        </aside>
    }
}

fn trait_bar_svg(bar: &crate::workstyle::TraitBar) -> impl IntoView {
    let fill_class = format!("wsa-bar-fill {}", bar.status_class);
    let band = bar.show_band.then(|| {
        let title = bar.band_title.clone();
        view! {
            <rect class="wsa-bar-band" y="0" height="10" x=bar.band_left width=bar.band_width>
                <title>{title}</title>
            </rect>
        }
    });
    view! {
        <svg class="wsa-bar-svg" viewBox="0 0 100 10" preserveAspectRatio="none" aria-hidden="true">
            {band}
            <rect class=fill_class x="0" y="0" height="10" width=bar.fill_percent></rect>
        </svg>
    }
}

fn event_value(event: &leptos::ev::Event) -> String {
    let Some(target) = event.target() else {
        return String::new();
    };
    if let Some(input) = target.dyn_ref::<web_sys::HtmlInputElement>() {
        return input.value();
    }
    target
        .dyn_ref::<web_sys::HtmlSelectElement>()
        .map(|select| select.value())
        .unwrap_or_default()
}

/// True when the key landed in a text field or on a control that already has its own key.
fn event_target_is_field(event: &web_sys::KeyboardEvent) -> bool {
    let Some(element) = event
        .target()
        .and_then(|target| target.dyn_into::<web_sys::HtmlElement>().ok())
    else {
        return false;
    };
    let tag = element.tag_name();
    if matches!(
        tag.as_str(),
        "TEXTAREA" | "SELECT" | "BUTTON" | "A" | "SUMMARY"
    ) {
        return true;
    }
    tag == "INPUT"
        && element
            .dyn_ref::<web_sys::HtmlInputElement>()
            .is_none_or(|input| input.type_() != "radio")
}
