//! iOS simulator runtimes and Android system images: what is installed, installing one, and
//! removing one Tether installed.
//!
//! A person at the Mac (`tether-fleet component`) and an administrator of a fleet hub (through
//! the Mac's hub link) both end up here, so there is one place that runs the vendors' tools. It
//! runs a closed list of commands (`tools.rs`), and the only values a caller adds to them are
//! those of a [`Component`]: a version of digits and dots, an API level, and a tag from a list.
//! Nothing here takes a path, an address, a package name or an option from a request.
//!
//! - [`Manager`] lists, installs and removes, one operation per platform at a time across all
//!   processes of the account.
//! - [`Service`] does the same for a hub: it applies the Mac's own policy, and its work goes on
//!   when the connection drops.
//! - [`Reason`] names every refusal and failure, with the sentence people read.

mod android;
mod component;
mod ios;
mod manager;
mod places;
mod reason;
pub mod run;
mod service;
mod store;
#[cfg(feature = "testing")]
pub mod testing;
mod tools;
mod wire;

pub use component::{Component, Platform, Tag};
pub use manager::{Cancel, Done, Install, LicenceBy, Manager, Outcome, Phase, Progress};
pub use places::note_place;
pub use reason::{Reason, Refusal};
pub use service::{ADMINISTRATOR, BOOKING, Notice, Policy, Service};
pub use tools::{Tools, state_folder};
pub use wire::{
    Action, Devices, ListAnswer, Report, Request, Row, RowState, Run, RunState, parse_limit,
    valid_id,
};

/// How long an installation may take, waiting for its turn included, unless the request says
/// otherwise.
pub const DEFAULT_LIMIT_SECONDS: u64 = 20 * 60;
/// The shortest and longest time limit a request may set.
pub const LIMIT_SECONDS: std::ops::RangeInclusive<u64> = 5 * 60..=6 * 60 * 60;
