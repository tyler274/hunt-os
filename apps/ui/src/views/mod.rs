//! Ported dashboard views. Each view owns its polling and renders from typed
//! `hunt-api` responses; pure models live beside the crate root so they are
//! unit-tested on the host.

pub mod answers;
pub mod apply;
pub mod contracts;
pub mod discover;
pub mod fundraising;
pub mod ledger;
pub mod practice;
pub mod prep;
pub mod resumes;
pub mod swarm;
pub mod threads;
pub mod today;
pub mod vault;
pub mod watchlist;
pub mod workstyle;
