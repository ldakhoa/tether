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
//!
//! What an agent's call starts and leaves running on a device (a recording, a network capture, a
//! rolling frame buffer) is reported to the Mac as well ([`DeviceHolds::left_running`]), so that
//! it stops when the agents' session there ends, before anyone else gets the device.

use std::sync::Arc;

use async_trait::async_trait;

pub const RELEASE_ON_CLOSE: &str = "dev.tether/release-device-on-close";

/// Something an agent's call left running on a device after it returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeftRunning {
    /// A screen recording (`start_recording`), writing the movie at `path`.
    Recording { path: String },
    /// A network capture that the call's `network_start` left on, whoever had started it.
    NetworkCapture,
    /// A rolling frame buffer (`buffer_start`).
    RollingBuffer,
}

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

    /// The agents' call left `work` running on the device after it: it started it, or for a
    /// network capture, found it on. The Mac stops it when the agents' session on the device ends
    /// (they let the device go, stop calling, or a person takes it over), before anyone else gets
    /// the device, and at once when that session already ended while the call ran. Reported once
    /// the start is over, even when the call that asked for it was cancelled meanwhile.
    ///
    /// Returns whether the work runs on: `false` when the Mac stopped it at once.
    async fn left_running(&self, _device_id: &str, _work: LeftRunning) -> bool {
        true
    }

    /// The agents stopped what they had left running of `work`'s kind on the device themselves,
    /// so the end of their session stops nothing of that kind: not even something of the kind
    /// that someone else started since. Reported once the stop is over, even when the call that
    /// asked for it was cancelled meanwhile.
    async fn stopped_running(&self, _device_id: &str, _work: LeftRunning) {}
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
    use std::sync::atomic::{AtomicBool, Ordering};

    use async_trait::async_trait;

    use super::{DeviceHolds, LeftRunning};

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
        /// What the agents' calls reported left running and stopped, in order:
        /// `("left" | "stopped", device, work)`.
        pub running: Mutex<Vec<(&'static str, String, LeftRunning)>>,
        /// Whether what the agents leave running is stopped at once, as when their session on
        /// the device ended while the call ran.
        pub stops_at_once: AtomicBool,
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

        async fn left_running(&self, device_id: &str, work: LeftRunning) -> bool {
            self.running
                .lock()
                .unwrap()
                .push(("left", device_id.to_owned(), work));
            !self.stops_at_once.load(Ordering::Relaxed)
        }

        async fn stopped_running(&self, device_id: &str, work: LeftRunning) {
            self.running
                .lock()
                .unwrap()
                .push(("stopped", device_id.to_owned(), work));
        }
    }
}
