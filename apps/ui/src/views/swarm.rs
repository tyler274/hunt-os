//! **Swarm**: the board feed, the roster, and the mention graph.
//!
//! The view renders one export document the operator loads from a file, or
//! the built-in fixture when none is chosen. It never opens the board
//! database and it never fetches the export from a server.

use leptos::prelude::*;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;

use crate::swarm::{BoardExport, ExportAgent, ExportClaim, ExportEdge, ExportMessage};

/// Built-in snapshot used until the operator picks an export file.
/// Same shape as `hunt board export`: no database path.
const FIXTURE: &str = r#"{
  "status": "export",
  "agents": [
    {"agent": "cli-a", "harness": "shell", "role": "worker", "state": "active", "last_seen": 1700000010},
    {"agent": "mcp-b", "harness": "mcp", "role": "worker", "state": "waiting", "last_seen": 1700000020}
  ],
  "claims": [
    {"resource": "apply:example", "agent": "mcp-b", "expires_at": 1700000090, "note": ""}
  ],
  "stale_claims": [
    {"resource": "tracker", "agent": "cli-a", "expires_at": 1700000005, "note": "left behind"}
  ],
  "messages": [
    {"seq": 1, "created_at": 1700000011, "from": "cli-a", "topic": "work", "to": "mcp-b", "kind": "request", "body": "@mcp-b check the queue"},
    {"seq": 2, "created_at": 1700000012, "from": "mcp-b", "topic": "work", "to": null, "kind": "note", "body": "broadcast: standing by"}
  ],
  "edges": [
    {"from": "cli-a", "to": "mcp-b", "count": 2, "last_seq": 1}
  ]
}"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SwarmPane {
    Board,
    Members,
    Graph,
}

impl SwarmPane {
    fn label(self) -> &'static str {
        match self {
            Self::Board => "Board",
            Self::Members => "Members",
            Self::Graph => "Graph",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Board => "board",
            Self::Members => "members",
            Self::Graph => "graph",
        }
    }
}

#[component]
pub fn SwarmView() -> impl IntoView {
    let export = RwSignal::new(BoardExport::parse(FIXTURE.as_bytes()).ok());
    let source = RwSignal::new("Built-in fixture".to_owned());
    let error = RwSignal::new(None::<String>);
    let pane = RwSignal::new(SwarmPane::Board);
    let agent = RwSignal::new(None::<String>);
    let cutoff = RwSignal::new(
        export
            .get_untracked()
            .as_ref()
            .map(BoardExport::max_seq)
            .unwrap_or(0),
    );

    let on_file = move |event: leptos::ev::Event| {
        let input = event
            .target()
            .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok());
        let Some(input) = input else {
            return;
        };
        let Some(file) = input.files().and_then(|files| files.get(0)) else {
            return;
        };
        source.set(file.name());
        let reader = match web_sys::FileReader::new() {
            Ok(reader) => reader,
            Err(_) => {
                error.set(Some("This browser cannot read a local file.".to_owned()));
                return;
            }
        };
        let reader_for_load = reader.clone();
        let on_load = Closure::wrap(Box::new(move |_event: web_sys::Event| {
            let text = reader_for_load
                .result()
                .ok()
                .and_then(|value| value.as_string());
            let loaded = text
                .as_deref()
                .map(|text| BoardExport::parse(text.as_bytes()));
            match loaded {
                Some(Ok(next)) => {
                    cutoff.set(next.max_seq());
                    agent.set(None);
                    export.set(Some(next));
                    error.set(None);
                }
                Some(Err(message)) => error.set(Some(message)),
                None => error.set(Some("The file did not decode as text.".to_owned())),
            }
        }) as Box<dyn FnMut(web_sys::Event)>);
        reader.set_onload(Some(on_load.as_ref().unchecked_ref()));
        on_load.forget();
        if reader.read_as_text(&file).is_err() {
            error.set(Some("Could not read the export file.".to_owned()));
        }
    };

    view! {
        <div class="swarm-view" data-testid="swarm-view">
            <div class="today-toolbar">
                <p class="card-desc">
                    {move || format!(
                        "File snapshot from {}. The board file stays on disk; this view parses an uploaded export or fixture and is not the live Swarm Overview panel.",
                        source.get()
                    )}
                </p>
                <label class="btn btn-sm">
                    "Open export"
                    <input
                        class="visually-hidden"
                        type="file"
                        accept="application/json,.json"
                        data-testid="swarm-file"
                        on:change=on_file
                    />
                </label>
            </div>
            <Show when=move || error.get().is_some()>
                <div class="banner today-error" role="alert">
                    {move || error.get().unwrap_or_default()}
                </div>
            </Show>
            <div class="swarm-panes" role="tablist">
                {move || {
                    [SwarmPane::Board, SwarmPane::Members, SwarmPane::Graph]
                        .into_iter()
                        .map(|item| {
                            let slug = item.slug();
                            view! {
                                <button
                                    class="btn btn-sm"
                                    class:is-active=move || pane.get() == item
                                    type="button"
                                    role="tab"
                                    data-testid=format!("swarm-pane-{slug}")
                                    aria-selected=move || if pane.get() == item { "true" } else { "false" }
                                    on:click=move |_| pane.set(item)
                                >
                                    {item.label()}
                                </button>
                            }
                        })
                        .collect_view()
                }}
            </div>
            <Show when=move || export.get().is_some() fallback=|| view! { <p class="empty-state">"No board export loaded."</p> }>
                {move || match pane.get() {
                    SwarmPane::Board => {
                        view! { <BoardPane export=export agent=agent cutoff=cutoff/> }.into_any()
                    }
                    SwarmPane::Members => view! { <MembersPane export=export/> }.into_any(),
                    SwarmPane::Graph => view! { <GraphPane export=export cutoff=cutoff/> }.into_any(),
                }}
            </Show>
        </div>
    }
}

#[component]
fn BoardPane(
    export: RwSignal<Option<BoardExport>>,
    agent: RwSignal<Option<String>>,
    cutoff: RwSignal<u64>,
) -> impl IntoView {
    let names = Memo::new(move |_| {
        export.with(|doc| {
            doc.as_ref()
                .map(|doc| {
                    doc.agents
                        .iter()
                        .map(|row| row.agent.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });
    let posts = Memo::new(move |_| {
        export.with(|doc| {
            doc.as_ref()
                .map(|doc| {
                    doc.feed(agent.get().as_deref(), cutoff.get())
                        .into_iter()
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });
    view! {
        <section class="card today-panel" data-testid="swarm-board">
            <div class="swarm-filters">
                <label>
                    "Agent"
                    <select
                        data-testid="swarm-agent"
                        on:change=move |event| {
                            let value = event_target_value(&event);
                            agent.set((!value.is_empty()).then_some(value));
                        }
                    >
                        <option value="">"Everyone"</option>
                        {move || {
                            names
                                .get()
                                .into_iter()
                                .map(|name| view! { <option value=name.clone()>{name.clone()}</option> })
                                .collect_view()
                        }}
                    </select>
                </label>
                <label>
                    "Through seq"
                    <input
                        type="number"
                        min="0"
                        data-testid="swarm-cutoff"
                        prop:value=move || cutoff.get().to_string()
                        on:input=move |event| {
                            cutoff.set(event_target_value(&event).parse().unwrap_or(0));
                        }
                    />
                </label>
            </div>
            <ul class="swarm-posts">
                {move || {
                    posts
                        .get()
                        .into_iter()
                        .map(post_row)
                        .collect_view()
                }}
            </ul>
            <Show when=move || posts.with(Vec::is_empty)>
                <p class="empty-state">"No posts match this filter."</p>
            </Show>
        </section>
    }
}

fn post_row(message: ExportMessage) -> impl IntoView {
    let to = message.to.clone().unwrap_or_else(|| "everyone".to_owned());
    let seq = message.seq;
    view! {
        <li class="swarm-post" data-testid="swarm-post" data-seq=seq.to_string()>
            <div class="today-inbox-head">
                <span class="chip">{format!("#{}", message.seq)}</span>
                <span class="chip">{message.kind}</span>
                <span>{message.from}</span>
                <span class="card-desc">{format!("to {to}")}</span>
                <span class="chip">{message.topic}</span>
            </div>
            <p>{message.body}</p>
            <p class="card-desc">{format!("at {}", message.created_at)}</p>
        </li>
    }
}

#[component]
fn MembersPane(export: RwSignal<Option<BoardExport>>) -> impl IntoView {
    let rows = Memo::new(move |_| {
        export.with(|doc| {
            doc.as_ref()
                .map(|doc| doc.agents.clone())
                .unwrap_or_default()
        })
    });
    view! {
        <section class="card today-panel" data-testid="swarm-members">
            <ul class="swarm-members">
                {move || {
                    let doc = export.get();
                    rows.get()
                        .into_iter()
                        .map(|agent| member_row(agent, doc.clone()))
                        .collect_view()
                }}
            </ul>
        </section>
    }
}

fn member_row(agent: ExportAgent, doc: Option<BoardExport>) -> impl IntoView {
    let (live, stale) = doc
        .map(|doc| {
            let live = claims_for(&doc.claims, &agent.agent);
            let stale = claims_for(&doc.stale_claims, &agent.agent);
            (live, stale)
        })
        .unwrap_or_default();
    let name = agent.agent.clone();
    view! {
        <li class="swarm-member" data-testid="swarm-member" data-agent=name>
            <div class="today-inbox-head">
                <strong>{agent.agent.clone()}</strong>
                <span class="chip">{agent.harness}</span>
                <span class="chip">{agent.role}</span>
                <span class="chip">{agent.state}</span>
            </div>
            <p class="card-desc">{format!("last seen {}", agent.last_seen)}</p>
            <div class="today-chips">
                {live.into_iter().map(claim_chip).collect_view()}
                {stale.into_iter().map(stale_chip).collect_view()}
            </div>
        </li>
    }
}

fn claims_for(claims: &[ExportClaim], agent: &str) -> Vec<ExportClaim> {
    claims
        .iter()
        .filter(|claim| claim.agent == agent)
        .cloned()
        .collect()
}

fn claim_chip(claim: ExportClaim) -> impl IntoView {
    view! {
        <span class="chip" data-testid="swarm-claim">
            {format!("{} until {}", claim.resource, claim.expires_at)}
        </span>
    }
}

fn stale_chip(claim: ExportClaim) -> impl IntoView {
    view! {
        <span class="chip swarm-stale" data-testid="swarm-stale-claim">
            {format!("{} expired {}", claim.resource, claim.expires_at)}
        </span>
    }
}

#[component]
fn GraphPane(export: RwSignal<Option<BoardExport>>, cutoff: RwSignal<u64>) -> impl IntoView {
    let edges = Memo::new(move |_| {
        export.with(|doc| {
            doc.as_ref()
                .map(|doc| {
                    doc.edges_through(cutoff.get())
                        .into_iter()
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });
    view! {
        <section class="card today-panel" data-testid="swarm-graph">
            <label>
                "Replay through seq"
                <input
                    type="number"
                    min="0"
                    data-testid="swarm-graph-cutoff"
                    prop:value=move || cutoff.get().to_string()
                    on:input=move |event| {
                        cutoff.set(event_target_value(&event).parse().unwrap_or(0));
                    }
                />
            </label>
            <p class="card-desc">
                "An edge stays when its last mention is at or before the cutoff. The export has no per-post weights, so a later edge is hidden rather than given a made-up count."
            </p>
            <ul class="swarm-edges">
                {move || edges.get().into_iter().map(edge_row).collect_view()}
            </ul>
            <Show when=move || edges.with(Vec::is_empty)>
                <p class="empty-state">"No mention edges at or before this sequence."</p>
            </Show>
        </section>
    }
}

fn edge_row(edge: ExportEdge) -> impl IntoView {
    let label = format!("{} → {} · {}", edge.from, edge.to, edge.count);
    view! {
        <li class="swarm-edge" data-testid="swarm-edge" data-from=edge.from data-to=edge.to>
            <span>{label}</span>
            <span class="card-desc">{format!("last seq {}", edge.last_seq)}</span>
        </li>
    }
}
