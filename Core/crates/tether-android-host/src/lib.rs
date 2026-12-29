//! Android emulators served from a Linux or macOS machine without the Tether app.
//!
//! Everything the host starts lives in one private folder ([`world::World`]): its own adb server
//! on a socket in that folder with its own key, its own `ANDROID_AVD_HOME`, and a marker for each
//! process written before the process starts, so that a worker restarted after a crash stops
//! exactly what it started before and nothing else. Each lease gets one emulator, created from
//! an installed system image ([`avd`]), started without a window ([`emulator`]) and driven
//! through the [`tether_core::device::DeviceSession`] trait ([`session`]), so every tool the Mac
//! app has for an Android emulator works the same way here.
//!
//! On a Linux machine a device can be a container instead ([`container`]), driven over adb alone.

pub mod adb;
pub mod avd;
pub mod capacity;
pub mod check;
pub mod console;
pub mod container;
pub mod emulator;
mod engine;
#[cfg(test)]
mod fake_adb;
#[cfg(test)]
mod fake_program;
pub mod gate;
pub mod grpc;
pub mod guest;
pub mod host;
pub mod isolation;
pub mod parse;
pub mod pictures;
pub mod ports;
pub mod process;
pub mod reader;
pub mod sdk;
pub mod services;
pub mod session;
pub mod tree;
pub mod world;

use tether_core::model::DeviceError;

pub use container::ContainerHost;
pub use host::{AndroidHost, HostOptions, Lease, LeaseRequest};
pub use isolation::Isolation;
pub use world::{Recovery, World};

/// What can go wrong below the device session. A session turns these into [`DeviceError`]s.
#[derive(Debug, thiserror::Error)]
pub enum HostError {
    /// The worker folder, the SDK or a program the host needs is not usable.
    #[error("{0}")]
    Setup(String),
    /// A folder of the worker belongs to somebody else, is open to others or is no folder.
    #[error("{0}")]
    NotPrivate(String),
    #[error(
        "Another worker already uses this folder. Stop it first, or give this one its own folder."
    )]
    Busy,
    #[error("adb: {0}")]
    Adb(String),
    #[error("Timed out waiting for {0}.")]
    TimedOut(String),
    #[error("The device sent more than {0} bytes; the host stopped reading.")]
    OutputTooLarge(usize),
    #[error("The emulator console refused: {0}")]
    Console(String),
    #[error("The emulator's gRPC endpoint failed: {0}")]
    Grpc(String),
    #[error("The lease of this device has ended.")]
    Ended,
    #[error("The emulator of this lease has stopped. Release the lease and take another.")]
    Gone,
    #[error("{0}")]
    Device(#[from] DeviceError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

impl From<HostError> for DeviceError {
    fn from(error: HostError) -> Self {
        match error {
            HostError::Device(error) => error,
            HostError::TimedOut(what) => DeviceError::TimedOut(what),
            HostError::Setup(message) | HostError::NotPrivate(message) => {
                DeviceError::BackendUnavailable(message)
            }
            other => DeviceError::OperationFailed(other.to_string()),
        }
    }
}
