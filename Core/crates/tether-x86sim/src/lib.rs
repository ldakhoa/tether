//! iOS simulators on Linux, through a separately installed x86sim launcher. Tether supplies
//! neither the launcher nor the runtimes.
//!
//! [`session`] drives one running phone with the launcher's commands. [`local`] offers the phones
//! a person keeps on their own machine; a Fleet worker makes a phone for each lease instead and
//! keeps track of it itself (`tether-fleet`).

mod containers;
pub mod control;
mod input;
pub mod launcher;
pub mod live;
pub mod local;
mod manage;
mod permissions;
pub mod recording;
mod reports;
pub mod ring;
pub mod session;

use tether_core::model::{Capabilities, DeviceError};

pub use launcher::Launcher;
pub use local::LocalSimulators;
pub use recording::Recordings;
pub use session::{Phone, Session};

/// How the names of a Fleet worker's phones start. Such a phone belongs to one lease.
const WORKER_PREFIX: &str = "TetherTest-";
const WORKER_DIGITS: usize = 13;

/// A name for a Fleet worker's phone from `digits`, random hexadecimal ones. The launcher
/// lowercases it and cuts it to 24 characters for the folder.
pub fn worker_name(digits: &str) -> String {
    format!("{WORKER_PREFIX}{}", &digits[..WORKER_DIGITS])
}

fn is_worker_name(name: &str) -> bool {
    name.strip_prefix(WORKER_PREFIX).is_some_and(|rest| {
        rest.len() == WORKER_DIGITS && rest.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

/// What a session can do with any phone.
pub fn capabilities() -> Capabilities {
    use Capabilities as C;
    C::DISPLAY | C::TOUCH | C::KEYBOARD | C::HARDWARE_BUTTONS | C::UI_TREE | C::APPS
}

fn failure(message: &str) -> DeviceError {
    DeviceError::OperationFailed(message.into())
}
