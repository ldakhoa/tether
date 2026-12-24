//! `tether-fleet device`: hold one Fleet device in a small background process and act on it with
//! one shell command per action.
//!
//! `device connect NAME` starts a holder ([`holder`]) that books the device, attaches it and then
//! answers later commands ([`client`], and [`inside`] for those that act inside the device) over a
//! private Unix socket ([`wire`]). `borrow` is the short way to the same: it takes a device's name
//! as a person says it, has the device made when there is none, and waits in line for it
//! ([`line`]). Each session keeps a record and a lock in a private folder ([`store`]); the lock,
//! not the age of a file, tells a live holder from one that is gone.

mod borrow;
mod client;
mod holder;
mod inside;
mod line;
mod store;
mod wire;

pub(crate) use borrow::sentence;
pub use borrow::{borrow, give_back};
pub use client::{HELP, NAME_VARIABLE, OPTIONS, run};
pub(crate) use holder::{booking_ended, ended_code, not_made};
pub(crate) use line::{Waiter, stand};

use crate::session::exit;

/// Commands refuse a holder started by another version, whose answers they might misread.
const VERSION: &str = env!("CARGO_PKG_VERSION");
