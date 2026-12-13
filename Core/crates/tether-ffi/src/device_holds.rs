//! One person per device, for agents: the foreign trait the program serving remote control
//! implements over its device sessions, and the adapter that makes it a `tether-core`
//! `DeviceHolds`.

use std::sync::Arc;

use async_trait::async_trait;
use tether_core::device_holds::DeviceHolds;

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
}
