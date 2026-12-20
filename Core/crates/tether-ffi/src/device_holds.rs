//! One person per device, for agents: the foreign trait the program serving remote control
//! implements over its device sessions, and the adapter that makes it a `tether-core`
//! `DeviceHolds`.

use std::sync::Arc;

use async_trait::async_trait;
use tether_core::device_holds::{DeviceHolds, LeftRunning};

/// The device sessions of a remote control that keeps one person per device, implemented in
/// Swift over `DeviceSessions`. Every agent connection is one holder, "an agent".
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiDeviceHolds: Send + Sync {
    /// An agent's call on the device: takes it for the agents when it is free and keeps their
    /// session going. Returns the sentence the agent is refused with when a person holds it.
    async fn agent_call(&self, device_id: String) -> Option<String>;

    /// The agents are done with the device. Returns whether they held it.
    async fn release(&self, device_id: String) -> bool;

    /// An agent is about to start the device: waits for this Mac's turn to start one. Refused
    /// with a sentence, or allowed with a sentence about the wait (none when it did not wait).
    async fn begin_start(&self, device_id: String) -> FfiStartAnswer;

    /// The agent's start of the device is over, done or failed.
    async fn end_start(&self, device_id: String);

    /// The agents' call left `work` running on the device after it (it started it, or for a
    /// network capture, found it on): stop it when the agents' session on the device ends, before
    /// anyone else gets the device, or at once when that session already ended. Returns whether
    /// the work runs on: `false` when it is stopped at once.
    async fn left_running(&self, device_id: String, work: FfiLeftRunning) -> bool;

    /// The agents stopped what they had left running of `work`'s kind on the device themselves:
    /// the end of their session stops nothing of that kind.
    async fn stopped_running(&self, device_id: String, work: FfiLeftRunning);
}

/// Something an agent's call left running on a device after it returned.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLeftRunning {
    /// A screen recording, writing the movie at `path`.
    Recording { path: String },
    /// A network capture the call's `network_start` left on, whoever had started it.
    NetworkCapture,
    /// A rolling frame buffer.
    RollingBuffer,
}

impl From<LeftRunning> for FfiLeftRunning {
    fn from(work: LeftRunning) -> Self {
        match work {
            LeftRunning::Recording { path } => Self::Recording { path },
            LeftRunning::NetworkCapture => Self::NetworkCapture,
            LeftRunning::RollingBuffer => Self::RollingBuffer,
        }
    }
}

/// The answer to an agent's start of a device.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStartAnswer {
    /// It may start now; `note` says how long it waited, if it did.
    Go { note: Option<String> },
    /// It may not, for the reason in `sentence`.
    Refused { sentence: String },
}

pub struct DeviceHoldsAdapter(pub Arc<dyn FfiDeviceHolds>);

#[async_trait]
impl DeviceHolds for DeviceHoldsAdapter {
    async fn agent_call(&self, device_id: &str) -> Result<(), String> {
        match self.0.agent_call(device_id.to_owned()).await {
            Some(sentence) => Err(sentence),
            None => Ok(()),
        }
    }

    async fn release(&self, device_id: &str) -> bool {
        self.0.release(device_id.to_owned()).await
    }

    async fn begin_start(&self, device_id: &str) -> Result<Option<String>, String> {
        match self.0.begin_start(device_id.to_owned()).await {
            FfiStartAnswer::Go { note } => Ok(note),
            FfiStartAnswer::Refused { sentence } => Err(sentence),
        }
    }

    async fn end_start(&self, device_id: &str) {
        self.0.end_start(device_id.to_owned()).await;
    }

    async fn left_running(&self, device_id: &str, work: LeftRunning) -> bool {
        self.0.left_running(device_id.to_owned(), work.into()).await
    }

    async fn stopped_running(&self, device_id: &str, work: LeftRunning) {
        self.0
            .stopped_running(device_id.to_owned(), work.into())
            .await;
    }
}
