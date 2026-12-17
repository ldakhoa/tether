//! One person per device, as agents meet it.
//!
//! A Mac whose remote control keeps sessions gives each device to one holder at a time: a person
//! in a browser or the iPhone app, or "an agent". Every agent that reaches the Mac (any MCP client
//! and the `tether` command) is that one holder; people never learn an agent's name. The Mac's
//! remote control owns the sessions; [`DeviceHolds`] is how an agent's tool call asks it first.
//!
//! An agent's call on a free device starts its session, and each call keeps it going. The session
//! ends when the agent calls `release_device`, or after the Mac's grace period without a call. A
//! call on a device a person holds is refused with a sentence that names no more than a browser
//! would see. A paired browser's own tool calls are checked by the remote control itself, so only
//! agent connections ask here (see [`crate::tools::ToolSession::keep_to_device_holds`]).
//!
//! Starting a device goes through the Mac too ([`DeviceHolds::begin_start`]): one device starts
//! at a time on a Mac, a person's start goes ahead of an agent's, and the agents keep no more
//! devices started than the Mac allows them. The Mac may make an agent's start wait, or refuse it
//! with a sentence; a [`StartTurn`] ends the turn when it is dropped.

use std::sync::Arc;

use async_trait::async_trait;

pub const RELEASE_ON_CLOSE: &str = "dev.tether/release-device-on-close";

#[async_trait]
pub trait DeviceHolds: Send + Sync {
    /// An agent's call on the device with `device_id`. Takes the device for the agents when it
    /// is free, and keeps their session going when they hold it. Fails with a sentence for the
    /// agent when a person holds it or is coming back to it.
    async fn agent_call(&self, device_id: &str) -> Result<(), String>;

    /// The agents are done with the device: ends their session at once. Returns whether they
    /// held it.
    async fn release(&self, device_id: &str) -> bool;

    /// An agent is about to start the device (boot it, or turn it on again after a restart or
    /// an erase). Waits for the Mac's turn to start it and returns a sentence for the agent about
    /// the wait, if it waited; fails with the sentence the start is refused with. The turn lasts
    /// until [`DeviceHolds::end_start`].
    async fn begin_start(&self, _device_id: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    /// The start of the device is over, done or failed: the next one may go.
    async fn end_start(&self, _device_id: &str) {}
}

/// An agent's turn to start a device, ended when dropped.
pub struct StartTurn {
    holds: Arc<dyn DeviceHolds>,
    device_id: String,
    /// What the Mac said about the wait, for the agent's answer.
    pub note: Option<String>,
}

impl StartTurn {
    /// Waits for the turn to start `device_id`, or fails with the sentence it is refused with.
    pub async fn begin(holds: &Arc<dyn DeviceHolds>, device_id: &str) -> Result<Self, String> {
        let note = holds.begin_start(device_id).await?;
        Ok(Self {
            holds: holds.clone(),
            device_id: device_id.to_owned(),
            note,
        })
    }
}

impl Drop for StartTurn {
    fn drop(&mut self) {
        let holds = self.holds.clone();
        let device_id = std::mem::take(&mut self.device_id);
        // Ending the turn is asynchronous; without a runtime (a process ending) the Mac lets the
        // turn lapse on its own.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { holds.end_start(&device_id).await });
        }
    }
}

#[cfg(any(test, feature = "testing"))]
pub mod fake {
    //! A [`DeviceHolds`] that refuses the devices it is told a person holds, and records what
    //! the agents did.

    use std::collections::HashSet;
    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::DeviceHolds;

    #[derive(Default)]
    pub struct FakeDeviceHolds {
        /// Devices a person holds: an agent's call on one is refused.
        pub held_by_person: Mutex<HashSet<String>>,
        /// Devices the agents hold.
        pub held_by_agents: Mutex<HashSet<String>>,
        /// Every device an agent's call asked about, in order.
        pub calls: Mutex<Vec<String>>,
        /// Starts to refuse, with the sentence.
        pub refuse_starts: Mutex<Option<String>>,
        /// What a start says about its wait.
        pub start_note: Mutex<Option<String>>,
        /// Every start asked for and ended, in order: `("begin" | "end", device)`.
        pub starts: Mutex<Vec<(&'static str, String)>>,
    }

    impl FakeDeviceHolds {
        pub fn hold_for_person(&self, device_id: &str) {
            self.held_by_person
                .lock()
                .unwrap()
                .insert(device_id.to_owned());
        }
    }

    #[async_trait]
    impl DeviceHolds for FakeDeviceHolds {
        async fn agent_call(&self, device_id: &str) -> Result<(), String> {
            self.calls.lock().unwrap().push(device_id.to_owned());
            if self.held_by_person.lock().unwrap().contains(device_id) {
                return Err(format!(
                    "{device_id} is in use by Someone. Try again later, or use another device."
                ));
            }
            self.held_by_agents
                .lock()
                .unwrap()
                .insert(device_id.to_owned());
            Ok(())
        }

        async fn release(&self, device_id: &str) -> bool {
            self.held_by_agents.lock().unwrap().remove(device_id)
        }

        async fn begin_start(&self, device_id: &str) -> Result<Option<String>, String> {
            self.starts
                .lock()
                .unwrap()
                .push(("begin", device_id.to_owned()));
            if let Some(sentence) = self.refuse_starts.lock().unwrap().clone() {
                return Err(sentence);
            }
            Ok(self.start_note.lock().unwrap().clone())
        }

        async fn end_start(&self, device_id: &str) {
            self.starts
                .lock()
                .unwrap()
                .push(("end", device_id.to_owned()));
        }
    }
}
