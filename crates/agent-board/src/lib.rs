#![forbid(unsafe_code)]
//! Local message passing and advisory leases for cooperating agents.
//! Disable default features to use the serializable protocol without SQLite.

mod protocol;
pub use protocol::*;

#[cfg(feature = "sqlite")]
mod store;
#[cfg(feature = "sqlite")]
pub use store::{board_db_path, BoardStore, StoreError};
