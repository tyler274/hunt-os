//! Leptos CSR application shell: top bar, grouped sidebar, one panel per view,
//! display-mode and theme toggles, and `#tab=<slug>` routing.
//!
//! The shell holds view-local UI state only. Server data arrives through
//! [`crate::UiClient`] and is never persisted here.

use leptos::ev;
use leptos::prelude::*;

use crate::nav::{storage_keys, DashboardView, DisplayMode, NavGroup, Theme};
use crate::views::answers::AnswersView;
use crate::views::apply::ApplyView;
use crate::views::contracts::ContractsView;
use crate::views::discover::DiscoverView;
use crate::views::fundraising::FundraisingView;
use crate::views::ledger::LedgerView;
use crate::views::practice::PracticeView;
use crate::views::prep::PrepView;
use crate::views::resumes::ResumesView;
use crate::views::swarm::SwarmView;
use crate::views::threads::ThreadsView;
use crate::views::today::TodayView;
use crate::views::vault::VaultView;
use crate::views::watchlist::WatchlistView;
use crate::views::workstyle::WorkStyleView;

/// Mounts the dashboard into `<body>`. Called once by the wasm start function.
pub fn mount() {
    mount_to_body(App);
}

fn local_storage() -> Option<web_sys::Storage> {
    window().local_storage().ok().flatten()
}

fn read_pref(key: &str) -> Option<String> {
    local_storage()?.get_item(key).ok().flatten()
}

fn write_pref(key: &str, value: &str) {
    if let Some(storage) = local_storage() {
        // Preferences are best-effort: private browsing may refuse storage writes,
        // and the in-memory signal still carries the choice for this session.
        if storage.set_item(key, value).is_err() {
            leptos::logging::warn!("could not persist preference {key}");
        }
    }
}

fn current_hash() -> String {
    window().location().hash().unwrap_or_default()
}

/// Writes `#tab=<slug>` for `view`. Clicks push a history entry so Back returns
/// to the previous view; the initial normalisation replaces the entry.
fn sync_hash(view: DashboardView, push: bool) {
    let target = view.hash();
    if current_hash() == target {
        return;
    }
    let Ok(history) = window().history() else {
        return;
    };
    let result = if push {
        history.push_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&target))
    } else {
        history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&target))
    };
    if result.is_err() {
        leptos::logging::warn!("could not update the URL for {}", view.slug());
    }
}

fn apply_theme(theme: Theme) {
    let doc = document();
    if let Some(root) = doc.document_element() {
        if root.set_attribute("data-theme", theme.slug()).is_err() {
            leptos::logging::warn!("could not set data-theme");
        }
    }
    if let Ok(Some(meta)) = doc.query_selector("meta[name=\"theme-color\"]") {
        if meta.set_attribute("content", theme.chrome_color()).is_err() {
            leptos::logging::warn!("could not set theme-color");
        }
    }
}

fn apply_display_mode(mode: DisplayMode) {
    let doc = document();
    if let Some(root) = doc.document_element() {
        if root
            .set_attribute("data-display-mode", mode.slug())
            .is_err()
        {
            leptos::logging::warn!("could not set data-display-mode");
        }
    }
    if let Some(body) = doc.body() {
        let classes = body.class_list();
        for other in DisplayMode::ALL {
            if let Some(class) = other.body_class() {
                if classes.toggle_with_force(class, other == mode).is_err() {
                    leptos::logging::warn!("could not toggle {class}");
                }
            }
        }
    }
}

fn set_body_class(class: &str, on: bool) {
    if let Some(body) = document().body() {
        if body.class_list().toggle_with_force(class, on).is_err() {
            leptos::logging::warn!("could not toggle {class}");
        }
    }
}

/// Shared shell state handed to child components through context.
#[derive(Debug, Clone, Copy)]
struct Shell {
    view: RwSignal<DashboardView>,
    display_mode: RwSignal<DisplayMode>,
    theme: RwSignal<Theme>,
    sidebar_collapsed: RwSignal<bool>,
    drawer_open: RwSignal<bool>,
}

impl Shell {
    fn select(self, view: DashboardView) {
        self.drawer_open.set(false);
        if self.view.get_untracked() != view {
            self.view.set(view);
            sync_hash(view, true);
        }
    }

    fn cycle_display_mode(self) {
        self.display_mode.update(|mode| *mode = mode.next());
    }
}

#[component]
pub fn App() -> impl IntoView {
    let initial_view = DashboardView::from_hash(&current_hash()).unwrap_or(DashboardView::DEFAULT);
    sync_hash(initial_view, false);

    let shell = Shell {
        view: RwSignal::new(initial_view),
        display_mode: RwSignal::new(
            read_pref(storage_keys::DISPLAY_MODE)
                .as_deref()
                .and_then(DisplayMode::from_slug)
                .unwrap_or_default(),
        ),
        theme: RwSignal::new(
            read_pref(storage_keys::THEME)
                .as_deref()
                .and_then(Theme::from_slug)
                .unwrap_or_default(),
        ),
        sidebar_collapsed: RwSignal::new(
            read_pref(storage_keys::SIDEBAR_COLLAPSED).as_deref() == Some("true"),
        ),
        drawer_open: RwSignal::new(false),
    };
    provide_context(shell);

    Effect::new(move || {
        let theme = shell.theme.get();
        apply_theme(theme);
        write_pref(storage_keys::THEME, theme.slug());
    });
    Effect::new(move || {
        let mode = shell.display_mode.get();
        apply_display_mode(mode);
        write_pref(storage_keys::DISPLAY_MODE, mode.slug());
    });
    Effect::new(move || {
        let collapsed = shell.sidebar_collapsed.get();
        write_pref(
            storage_keys::SIDEBAR_COLLAPSED,
            if collapsed { "true" } else { "false" },
        );
    });
    Effect::new(move || set_body_class("drawer-open", shell.drawer_open.get()));
    Effect::new(move || {
        document().set_title(&format!("HuntOS — {}", shell.view.get().title()));
    });

    // Back/Forward and hand-edited URLs select the matching view.
    let hash_listener = window_event_listener(ev::hashchange, move |_| {
        if let Some(view) = DashboardView::from_hash(&current_hash()) {
            shell.view.set(view);
        }
    });
    // Shift+T cycles the display mode, matching the legacy shortcut.
    let key_listener = window_event_listener(ev::keydown, move |event| {
        let typing = event
            .target()
            .and_then(|target| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(target).ok())
            .is_some_and(|el| matches!(el.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT"));
        if !typing && event.shift_key() && event.key() == "T" {
            shell.cycle_display_mode();
        }
        if event.key() == "Escape" {
            shell.drawer_open.set(false);
        }
    });
    on_cleanup(move || {
        hash_listener.remove();
        key_listener.remove();
    });

    view! {
        <TopBar/>
        <div
            class="nav-drawer-backdrop"
            class:hidden=move || !shell.drawer_open.get()
            aria-hidden="true"
            on:click=move |_| shell.drawer_open.set(false)
        ></div>
        <div class="app-shell" class:is-sidebar-collapsed=move || shell.sidebar_collapsed.get()>
            <Sidebar/>
            <div class="app-content">
                <main class="container main" id="main">
                    {DashboardView::ALL
                        .into_iter()
                        .map(|view| view! { <ViewPanel view=view/> })
                        .collect_view()}
                </main>
            </div>
        </div>
    }
}

#[component]
fn TopBar() -> impl IntoView {
    let shell = expect_context::<Shell>();
    let mode = shell.display_mode;
    view! {
        <header class="topbar">
            <div class="prism-hairline" aria-hidden="true"></div>
            <div class="topbar-hero-scrim" aria-hidden="true"></div>
            <div class="topbar-inner">
                <div class="topbar-left">
                    <button
                        class="btn btn-icon nav-drawer-btn"
                        type="button"
                        aria-label="Open navigation menu"
                        aria-controls="app-sidebar"
                        aria-expanded=move || shell.drawer_open.get().to_string()
                        on:click=move |_| shell.drawer_open.update(|open| *open = !*open)
                    >
                        "☰"
                    </button>
                    <button
                        class="btn btn-icon nav-collapse-btn"
                        type="button"
                        aria-label="Toggle navigation rail"
                        title="Collapse or expand navigation rail"
                        aria-pressed=move || shell.sidebar_collapsed.get().to_string()
                        aria-expanded=move || (!shell.sidebar_collapsed.get()).to_string()
                        on:click=move |_| shell.sidebar_collapsed.update(|c| *c = !*c)
                    >
                        "⇔"
                    </button>
                    <div class="brand-lockup">
                        <img
                            class="brand-mark"
                            src="./assets/brand/logo-mark.svg"
                            alt="HuntOS Reignbow Arbiter mark"
                            width="30"
                            height="30"
                        />
                        <div class="brand-compact">
                            <div class="brand-row">
                                <h1>"Hunt" <span class="brand-accent">"OS"</span></h1>
                                <span class="breadcrumb-pill" data-testid="breadcrumb">
                                    {move || shell.view.get().breadcrumb()}
                                </span>
                            </div>
                        </div>
                    </div>
                </div>
                <div class="topbar-actions">
                    <button
                        class="btn btn-sm display-mode-btn"
                        type="button"
                        class:is-tv-active=move || mode.get() == DisplayMode::Tv
                        class:is-compact-active=move || mode.get() == DisplayMode::Compact
                        title=move || {
                            format!(
                                "Display Mode: {} (Shift+T to cycle Auto / Compact / TV Big Picture)",
                                mode.get().full_label(),
                            )
                        }
                        aria-label=move || {
                            format!(
                                "Display Mode: {}. Press to cycle Auto, Compact, or TV Big Picture",
                                mode.get().full_label(),
                            )
                        }
                        on:click=move |_| shell.cycle_display_mode()
                    >
                        <span aria-hidden="true">{move || mode.get().icon()}</span>
                        <span class="display-mode-label">{move || mode.get().short_label()}</span>
                    </button>
                    <button
                        class="btn btn-icon"
                        type="button"
                        aria-label="Toggle theme"
                        aria-pressed=move || (shell.theme.get() == Theme::Light).to_string()
                        title=move || match shell.theme.get() {
                            Theme::Dark => "Switch to Light theme",
                            Theme::Light => "Switch to Dark theme",
                        }
                        on:click=move |_| shell.theme.update(|t| *t = t.toggled())
                    >
                        <span aria-hidden="true">{move || shell.theme.get().toggle_icon()}</span>
                    </button>
                </div>
            </div>
        </header>
    }
}

#[component]
fn Sidebar() -> impl IntoView {
    let shell = expect_context::<Shell>();
    let mode = shell.display_mode;
    view! {
        <aside
            id="app-sidebar"
            class="app-sidebar"
            class:is-open=move || shell.drawer_open.get()
            aria-label="Primary navigation"
        >
            <div class="sidebar-brand-row">
                <span class="arbiter-badge">"Reignbow Arbiter"</span>
                <button
                    class="btn btn-icon btn-ghost nav-drawer-close"
                    type="button"
                    aria-label="Close navigation menu"
                    on:click=move |_| shell.drawer_open.set(false)
                >
                    "×"
                </button>
            </div>
            <nav class="nav-tabs nav-rail" role="tablist" aria-label="Primary views">
                {NavGroup::ALL
                    .into_iter()
                    .map(|group| {
                        view! {
                            <div class="nav-group">
                                <div class="nav-group-label">{group.label()}</div>
                                {group
                                    .views()
                                    .map(|view| view! { <NavTab view=view/> })
                                    .collect_view()}
                            </div>
                        }
                    })
                    .collect_view()}
            </nav>
            <div class="sidebar-footer">
                <button
                    class="btn btn-sm sidebar-display-btn"
                    type="button"
                    class:is-tv-active=move || mode.get() == DisplayMode::Tv
                    title="Cycle Display Mode (Shift+T): Auto, Compact, or TV Big Picture"
                    on:click=move |_| shell.cycle_display_mode()
                >
                    {move || format!("Display: {}", mode.get().full_label())}
                </button>
                <p class="sidebar-subtitle">"Local-First Job Search Operating System"</p>
            </div>
        </aside>
    }
}

#[component]
fn NavTab(view: DashboardView) -> impl IntoView {
    let shell = expect_context::<Shell>();
    let active = move || shell.view.get() == view;
    view! {
        <button
            type="button"
            role="tab"
            class="nav-tab"
            class:is-active=active
            aria-selected=move || active().to_string()
            aria-controls=format!("panel-{}", view.slug())
            data-tab=view.slug()
            title=view.label()
            on:click=move |_| shell.select(view)
        >
            <span class="nav-tab-left">
                <span class="nav-glyph" aria-hidden="true">{view.glyph()}</span>
                <span class="nav-label">{view.label()}</span>
            </span>
        </button>
    }
}

#[component]
fn ViewPanel(view: DashboardView) -> impl IntoView {
    let shell = expect_context::<Shell>();
    view! {
        <section
            id=format!("panel-{}", view.slug())
            class="tab-panel"
            class:hidden=move || shell.view.get() != view
            role="tabpanel"
        >
            <div class="card">
                <div class="card-head">
                    <div>
                        <h2>{view.title()}</h2>
                        <p class="card-desc">{view.breadcrumb()}</p>
                    </div>
                </div>
                {match view {
                    DashboardView::Overview => {
                        let active = Signal::derive(move || shell.view.get() == view);
                        view! { <TodayView active=active/> }.into_any()
                    }
                    DashboardView::Swarm => view! { <SwarmView/> }.into_any(),
                    DashboardView::Ledger => {
                        let active = Signal::derive(move || shell.view.get() == view);
                        view! { <LedgerView active=active/> }.into_any()
                    }
                    DashboardView::Apply => {
                        let active = Signal::derive(move || shell.view.get() == view);
                        view! { <ApplyView active=active/> }.into_any()
                    }
                    DashboardView::Answers => {
                        let active = Signal::derive(move || shell.view.get() == view);
                        view! { <AnswersView active=active/> }.into_any()
                    }
                    DashboardView::Threads => {
                        let active = Signal::derive(move || shell.view.get() == view);
                        view! { <ThreadsView active=active/> }.into_any()
                    }
                    DashboardView::Discover => {
                        let active = Signal::derive(move || shell.view.get() == view);
                        view! { <DiscoverView active=active/> }.into_any()
                    }
                    DashboardView::Watchlist => {
                        let active = Signal::derive(move || shell.view.get() == view);
                        view! { <WatchlistView active=active/> }.into_any()
                    }
                    DashboardView::Contracts => {
                        let active = Signal::derive(move || shell.view.get() == view);
                        view! { <ContractsView active=active/> }.into_any()
                    }
                    DashboardView::WorkStyle => {
                        let active = Signal::derive(move || shell.view.get() == view);
                        view! { <WorkStyleView active=active/> }.into_any()
                    }
                    DashboardView::Resumes => {
                        let active = Signal::derive(move || shell.view.get() == view);
                        view! { <ResumesView active=active/> }.into_any()
                    }
                    DashboardView::Practice => {
                        let active = Signal::derive(move || shell.view.get() == view);
                        view! { <PracticeView active=active/> }.into_any()
                    }
                    DashboardView::Prep => {
                        let active = Signal::derive(move || shell.view.get() == view);
                        view! { <PrepView active=active/> }.into_any()
                    }
                    DashboardView::Fundraising => {
                        let active = Signal::derive(move || shell.view.get() == view);
                        view! { <FundraisingView active=active/> }.into_any()
                    }
                    DashboardView::Vault => {
                        let active = Signal::derive(move || shell.view.get() == view);
                        view! { <VaultView active=active/> }.into_any()
                    }
                    _ => view! {
                        <p class="empty-state">"This view has not been ported to the Rust dashboard yet."</p>
                    }
                        .into_any(),
                }}
            </div>
        </section>
    }
}
