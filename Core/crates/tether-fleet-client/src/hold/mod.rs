//! `tether-fleet device`: hold one Fleet device in a small background process and act on it with
//! one shell command per action.
//!
//! `device connect NAME` starts a holder ([`holder`]) that books the device, attaches it and then
//! answers later commands ([`client`], and [`inside`] for those that act inside the device) over a
//! private Unix socket ([`wire`]). Each session keeps a
//! record and a lock in a private folder ([`store`]); the lock, not the age of a file, tells a live
//! holder from one that is gone.

mod client;
mod holder;
mod inside;
mod store;
mod wire;

pub use client::{HELP, NAME_VARIABLE, OPTIONS, run};
pub(crate) use holder::{booking_ended, ended_code, not_made};

use crate::session::exit;

/// Commands refuse a holder started by another version, whose answers they might misread.
const VERSION: &str = env!("CARGO_PKG_VERSION");
