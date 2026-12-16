#![forbid(unsafe_code)]
#![cfg_attr(feature = "sqlite", doc = include_str!("../README.md"))]
#![cfg_attr(
    not(feature = "sqlite"),
    doc = "Serializable commands and replies for cooperating agents. Enable `sqlite` to use the persistent store."
)]

mod protocol;
pub use protocol::*;

#[cfg(feature = "sqlite")]
mod store;
#[cfg(feature = "sqlite")]
pub use store::{board_db_path, BoardStore, StoreError};
