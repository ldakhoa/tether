//! `tether update`: exchanges an installed Tether for another version while its services run,
//! and goes back when the new version does not answer.
//!
//! A person at the Mac and an administrator of a fleet hub (through the Mac's hub link) both end
//! up here. The only value either gives is a [`Version`]: which package manager runs, with which
//! package and options, follows from where this copy of Tether is installed ([`package`]).
//!
//! The work is done by a process of its own, which outlives the services it restarts:
//!
//! - [`launch`] starts a guardian in its own session. It holds the lock on the update folder
//!   and starts the worker, again if it dies.
//! - [`worker`] goes through the [`Stage`]s and writes each one to `state.json` before it
//!   begins, so whoever comes next knows where to go on.
//! - Before anything is installed, the present package is copied to the update folder
//!   ([`copy`]) and the units point there. Whatever happens from then on, a unit names a
//!   program that starts.
//! - The Mac's hub link reads `state.json` ([`state::Folder::running`]) and has the hub give out
//!   no device while an update runs.
//!
//! A worker of a supervisor is not updated on its own: it leaves the hub's request with its
//! supervisor ([`supervised`]), which updates the machine once for all of them.
//!
//! What a package manager prints stays in the update folder. What leaves the Mac is a
//! [`Report`]: versions, stages and a [`Reason`] from a closed list.

pub mod command;
pub mod copy;
pub mod launch;
pub mod package;
mod reason;
pub mod schedule;
pub mod state;
pub mod supervised;
mod version;
pub mod wire;
pub mod worker;

pub use reason::Reason;
pub use version::Version;
pub use wire::{Noted, Outcome, Progress, Refused, Report, Request, Stage, valid_id};
