//! One person per device, for agents: the foreign trait the program serving remote control
//! implements over its device sessions, and the adapter that makes it a `tether-core`
//! `DeviceHolds`.

use std::sync::Arc;

use async_trait::async_trait;
use tether_core::device_holds::{AgentWork, DeviceHolds, LeftRunning, WorkChange, WorkPermit};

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

    /// Remember the original grant before the agent waits for approval or its turn.
    async fn claim_work(&self, device_id: String) -> FfiWorkAdmission;
}

#[derive(uniffi::Enum)]
pub enum FfiWorkAdmission {
    Allowed { permit: Arc<dyn FfiWorkPermit> },
    Refused { sentence: String },
}

#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiWorkPermit: Send + Sync {
    /// Returns a refusal if the original hold ended. Never claims a free device.
    async fn renew(&self) -> Option<String>;
    async fn begin(&self) -> FfiWorkReservation;
}

#[derive(uniffi::Record)]
pub struct FfiWorkReservation {
    pub ticket: Option<Arc<dyn FfiAgentWork>>,
}

struct PermitAdapter(Arc<dyn FfiWorkPermit>);

#[async_trait]
impl WorkPermit for PermitAdapter {
    async fn renew(&self) -> Result<(), String> {
        match self.0.renew().await {
            None => Ok(()),
            Some(sentence) => Err(sentence),
        }
    }

    async fn begin(&self) -> Option<Box<dyn AgentWork>> {
        Some(Box::new(WorkAdapter(self.0.begin().await.ticket?)))
    }
}

/// The Mac retains the original session, including when its fleet connection is replaced.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiAgentWork: Send + Sync {
    async fn finish(&self, change: FfiWorkChange) -> bool;
}

#[derive(uniffi::Enum)]
pub enum FfiWorkChange {
    Started { work: FfiLeftRunning },
    Stopped { work: FfiLeftRunning },
    Unchanged,
}

struct WorkAdapter(Arc<dyn FfiAgentWork>);

#[async_trait]
impl AgentWork for WorkAdapter {
    async fn finish(self: Box<Self>, change: WorkChange) -> bool {
        self.0
            .finish(match change {
                WorkChange::Started(work) => FfiWorkChange::Started { work: work.into() },
                WorkChange::Stopped(work) => FfiWorkChange::Stopped { work: work.into() },
                WorkChange::Unchanged => FfiWorkChange::Unchanged,
            })
            .await
    }
}

/// Something an agent's call left running on a device after it returned.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLeftRunning {
    /// A screen recording, writing the movie at `path`.
    Recording { path: String },
    /// A network capture the call's `network_start` left on, whoever had started it. `capture`
    /// names it, so its cleanup leaves alone a capture started after it ended.
    NetworkCapture { capture: Option<u64> },
    /// The proxy stopped but the guest still needs its original network settings.
    NetworkRouteReset,
    /// A rolling frame buffer.
    RollingBuffer,
}

impl From<LeftRunning> for FfiLeftRunning {
    fn from(work: LeftRunning) -> Self {
        match work {
            LeftRunning::Recording { path } => Self::Recording { path },
            LeftRunning::NetworkCapture { capture } => Self::NetworkCapture { capture },
            LeftRunning::NetworkRouteReset => Self::NetworkRouteReset,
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

    async fn claim_work(self: Arc<Self>, device_id: &str) -> Result<Arc<dyn WorkPermit>, String> {
        match self.0.claim_work(device_id.to_owned()).await {
            FfiWorkAdmission::Allowed { permit } => Ok(Arc::new(PermitAdapter(permit))),
            FfiWorkAdmission::Refused { sentence } => Err(sentence),
        }
    }
}
