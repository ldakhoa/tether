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
//! Each start or stop of work that can outlive a call takes a ticket before it reaches the
//! device. The Mac waits for that ticket and the cleanup it leaves before admitting the next
//! holder, even if the MCP connection has already gone away.

use std::sync::Arc;

use async_trait::async_trait;

pub const RELEASE_ON_CLOSE: &str = "dev.tether/release-device-on-close";

/// Something an agent's call left running on a device after it returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeftRunning {
    /// A screen recording (`start_recording`), writing the movie at `path`.
    Recording { path: String },
    /// A network capture that the call's `network_start` left on, whoever had started it.
    /// `capture` names that capture ([`crate::network::NetworkCaptureStatus::capture_id`]), so
    /// its cleanup never stops a capture someone started after it ended; `None` in a stop's
    /// report, or from a host that cannot tell captures apart.
    NetworkCapture { capture: Option<u64> },
    /// The proxy stopped but the guest still needs its original network settings.
    NetworkRouteReset,
    /// A rolling frame buffer (`buffer_start`).
    RollingBuffer,
}

/// How the call changed what the agents leave running. A failed operation that changed nothing
/// still has to return its ticket.
pub enum WorkChange {
    Started(LeftRunning),
    Stopped(LeftRunning),
    Unchanged,
}

/// A reservation on one device in one session. Finishing it registers the result with that
/// session and lets the Mac finish handing the device over. A start returns false if the
/// session has already ended and the Mac must stop the work.
#[async_trait]
pub trait AgentWork: Send {
    async fn finish(self: Box<Self>, change: WorkChange) -> bool;
}

/// The session that admitted a call, before an approval, a device turn or an earlier
/// operation could make it wait. Each operation in a batch needs its own reservation.
#[async_trait]
pub trait WorkPermit: Send + Sync {
    /// Recheck this grant without joining a replacement session. A host that
    /// renews idle deadlines implements this in the same turn as its grant check.
    async fn renew(&self) -> Result<(), String> {
        if let Some(ticket) = self.begin().await
            && ticket.finish(WorkChange::Unchanged).await
        {
            return Ok(());
        }
        Err("Your session on the device ended.".into())
    }

    /// Reserve only that session, without acquiring a free device or joining a new session.
    async fn begin(&self) -> Option<Box<dyn AgentWork>>;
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

    /// The sentence a start of the device (`restart`: of the running device) would be refused
    /// with now, without taking a turn; none when it may go or would only wait. For a check
    /// before a person is asked about an action that starts the device.
    async fn start_refusal(&self, _device_id: &str, _restart: bool) -> Option<String> {
        None
    }

    /// Claim the local device and remember precisely which session admitted the call.
    /// A pinned connection uses its existing lease instead.
    async fn claim_work(self: Arc<Self>, _device_id: &str) -> Result<Arc<dyn WorkPermit>, String> {
        Err("This connection cannot start or stop work on the device.".into())
    }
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

    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;

    use super::{AgentWork, DeviceHolds, LeftRunning, WorkChange, WorkPermit};

    #[derive(Default)]
    pub struct FakeDeviceHolds {
        /// Devices a person holds: an agent's call on one is refused.
        pub held_by_person: Mutex<HashSet<String>>,
        /// Devices the agents hold.
        pub held_by_agents: Mutex<HashSet<String>>,
        pub generations: Mutex<HashMap<String, u64>>,
        /// Every device an agent's call asked about, in order.
        pub calls: Mutex<Vec<String>>,
        /// Starts to refuse, with the sentence.
        pub refuse_starts: Mutex<Option<String>>,
        /// How long a refused start waited before it was refused. After a wait the device is let
        /// go, as a Mac does with one that the agents took only to start it.
        pub refused_after: Mutex<Option<Duration>>,
        /// What a start says about its wait.
        pub start_note: Mutex<Option<String>>,
        /// Starts a check before a question refuses, with the sentence (`start_refusal`).
        pub refused_checks: Mutex<Option<String>>,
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
            let released = self.held_by_agents.lock().unwrap().remove(device_id);
            if released {
                *self
                    .generations
                    .lock()
                    .unwrap()
                    .entry(device_id.into())
                    .or_default() += 1;
            }
            released
        }

        async fn begin_start(&self, device_id: &str) -> Result<Option<String>, String> {
            self.starts
                .lock()
                .unwrap()
                .push(("begin", device_id.to_owned()));
            let refusal = self.refuse_starts.lock().unwrap().clone();
            if let Some(sentence) = refusal {
                let wait = *self.refused_after.lock().unwrap();
                if let Some(wait) = wait {
                    tokio::time::sleep(wait).await;
                    self.release(device_id).await;
                }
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

        async fn start_refusal(&self, device_id: &str, _restart: bool) -> Option<String> {
            self.starts
                .lock()
                .unwrap()
                .push(("check", device_id.to_owned()));
            self.refused_checks.lock().unwrap().clone()
        }

        async fn claim_work(
            self: Arc<Self>,
            device_id: &str,
        ) -> Result<Arc<dyn WorkPermit>, String> {
            self.agent_call(device_id).await?;
            let generation = *self
                .generations
                .lock()
                .unwrap()
                .entry(device_id.into())
                .or_default();
            Ok(Arc::new(FakePermit(self, device_id.into(), generation)))
        }
    }

    struct FakePermit(Arc<FakeDeviceHolds>, String, u64);

    #[async_trait]
    impl WorkPermit for FakePermit {
        async fn renew(&self) -> Result<(), String> {
            let Self(holds, id, generation) = self;
            holds.calls.lock().unwrap().push(id.clone());
            if holds.held_by_person.lock().unwrap().contains(id) {
                return Err(format!(
                    "{id} is in use by Someone. Try again later, or use another device."
                ));
            }
            if holds.generations.lock().unwrap().get(id) != Some(generation)
                || !holds.held_by_agents.lock().unwrap().contains(id)
            {
                return Err("Your session on the device ended.".into());
            }
            Ok(())
        }

        async fn begin(&self) -> Option<Box<dyn AgentWork>> {
            let Self(holds, id, generation) = self;
            if holds.held_by_person.lock().unwrap().contains(id)
                || holds.generations.lock().unwrap().get(id) != Some(generation)
            {
                return None;
            }
            Some(Box::new(FakeWork(holds.clone(), id.clone())))
        }
    }

    struct FakeWork(Arc<FakeDeviceHolds>, String);

    #[async_trait]
    impl AgentWork for FakeWork {
        async fn finish(self: Box<Self>, change: WorkChange) -> bool {
            let Self(holds, device) = *self;
            let (name, work) = match change {
                WorkChange::Started(work) => ("left", work),
                WorkChange::Stopped(work) => ("stopped", work),
                WorkChange::Unchanged => return true,
            };
            holds.running.lock().unwrap().push((name, device, work));
            !holds.stops_at_once.load(Ordering::Relaxed)
        }
    }
}
