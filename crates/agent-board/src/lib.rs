#![forbid(unsafe_code)]
#![cfg_attr(feature = "sqlite", doc = include_str!("../README.md"))]
#![cfg_attr(
    not(feature = "sqlite"),
    doc = "Serializable commands and replies for cooperating agents. Enable `sqlite` to use the persistent store."
)]

mod monitor;
mod overview;
mod protocol;
mod tasks;
pub use monitor::{report, StallInput, UnackedMention};
pub use overview::{
    assemble as assemble_overview, format_iso8601_utc, project_narrator_view, render_narrator_html,
};
pub use protocol::*;
pub use tasks::{newly_unblocked, reject_cycle, resolve_status};

#[cfg(feature = "sqlite")]
mod store;
#[cfg(feature = "sqlite")]
pub use store::{board_db_path, BoardStore, StoreError, ViewerSnapshot};

#[cfg(feature = "sqlite")]
pub mod mcp;
