//! The screen socket of a held virtual device, on the machine that has it: live pictures from the
//! machine's own stream and touches through its live input path, both behind [`DeviceScreens`].
//!
//! A finger must never stay down for whoever gets the device next. What is down is written down
//! before the device is told, and the device sessions are asked to lift it when the hold ends
//! ([`crate::HoldRestore`]) before the first finger goes down. They keep the device from
//! everyone until that worked, however the hold ends: released, taken over, revoked or expired.
//!
//! A lab phone has no screen socket. A finger that stays down there could not be lifted once
//! the phone is out of reach, and what its live picture shows of its owner is not cleaned.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tether_core::device::DeviceSession;
use tether_core::device_holds::DeviceHolds;
use tether_core::model::{Capabilities, DevicePlatform, Point, TouchPhase, TouchPoint};
use tether_core::tools::ToolHost;
use tether_hub_link::agent::DEVICE_STOPPED;
use tether_hub_link::lease::screen::{
    Code, Feed, Inputs, MAX_FINGERS, Options, Phase, Pictures, ScreenDevice, Touch, Touched,
};
use tokio::sync::Mutex;
use tokio::time::timeout;

use crate::host::AgentHost;
use crate::restore::HoldRestore;

/// How long a touch waits for a step of something else on the device, such as an install.
const TURN_LIMIT: Duration = Duration::from_secs(1);
/// How long the device may take over one change of the fingers.
const SEND_LIMIT: Duration = Duration::from_secs(5);

/// The machine's live pictures of its devices.
#[async_trait]
pub trait DeviceScreens: Send + Sync {
    /// Start sending the pictures of `device`, which a hold has now, to `pictures`: a format
    /// first. They end by themselves, with [`Pictures::end`], when the device's screen goes away.
    async fn open(
        &self,
        device: String,
        options: Options,
        pictures: Arc<Pictures>,
    ) -> Result<Box<dyn Feed>, Code>;

    /// Change the fingers on `device` now, without the pacing a tool's gesture has. Returns when
    /// the device has them.
    async fn send_touches(&self, device: &str, touches: &[TouchPoint]) -> Result<(), Code>;
}

pub(crate) struct HeldScreen {
    fingers: Arc<Fingers>,
    /// Whether this machine lets anyone watch its devices live.
    watching: bool,
}

/// The fingers of one hold.
pub(crate) struct Fingers {
    screens: Arc<dyn DeviceScreens>,
    host: Arc<dyn AgentHost>,
    tools: Arc<ToolHost>,
    lease: Arc<dyn DeviceHolds>,
    device: String,
    owner: String,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Where each finger that is or may be down was last, in points.
    down: BTreeMap<u8, Point>,
    /// The device sessions know that the fingers have to be lifted when the hold ends.
    registered: bool,
    /// The hold is over.
    closed: bool,
}

impl HeldScreen {
    pub(crate) fn open(
        screens: Arc<dyn DeviceScreens>,
        host: Arc<dyn AgentHost>,
        tools: Arc<ToolHost>,
        lease: Arc<dyn DeviceHolds>,
        device: String,
        owner: String,
        watching: bool,
    ) -> Arc<dyn ScreenDevice> {
        Arc::new(Self {
            fingers: Arc::new(Fingers {
                screens,
                host,
                tools,
                lease,
                device,
                owner,
                state: Mutex::default(),
            }),
            watching,
        })
    }
}

#[async_trait]
impl ScreenDevice for HeldScreen {
    async fn inputs(&self) -> Inputs {
        let fingers = &self.fingers;
        let Ok(session) = fingers.tools.registry.session(&fingers.device).await else {
            return Inputs {
                features: Vec::new(),
                fingers: 0,
            };
        };
        let has = |capability| session.capabilities().contains(capability);
        let features = [
            (Capabilities::TOUCH, "touch"),
            (Capabilities::TOUCH, "scroll"),
            (Capabilities::KEYBOARD, "key"),
            (Capabilities::KEYBOARD, "text"),
            (Capabilities::HARDWARE_BUTTONS, "button"),
            (Capabilities::ROTATION, "orientation"),
        ];
        Inputs {
            features: features
                .into_iter()
                .filter_map(|(capability, name)| has(capability).then_some(name))
                .collect(),
            fingers: fingers.at_once(session.as_ref()).await,
        }
    }

    async fn open(&self, options: Options, pictures: Arc<Pictures>) -> Result<Box<dyn Feed>, Code> {
        if !self.watching {
            return Err(Code::WatchingOff);
        }
        self.fingers.admitted().await?;
        if !self.fingers.is_booted().await {
            return Err(Code::NotBooted);
        }
        self.fingers
            .screens
            .open(self.fingers.device.clone(), options, pictures)
            .await
    }

    async fn touch(&self, touches: &[Touch]) -> Touched {
        let mut state = self.fingers.state.lock().await;
        let result = self.fingers.send(&mut state, touches).await;
        Touched {
            result,
            down: !state.down.is_empty(),
        }
    }

    async fn lift(&self) -> bool {
        let mut state = self.fingers.state.lock().await;
        self.fingers.lift(&mut state).await
    }
}

impl Fingers {
    /// The hold ended: take no more touches, lift every finger and say whether none is down.
    pub(crate) async fn end(&self) -> bool {
        let mut state = self.state.lock().await;
        state.closed = true;
        self.lift(&mut state).await
    }

    /// Whether the hold still has the device, as before every tool.
    async fn admitted(&self) -> Result<(), Code> {
        self.lease.agent_call(&self.device).await.map_err(|why| {
            if why == DEVICE_STOPPED {
                Code::NotBooted
            } else {
                Code::HoldEnded
            }
        })
    }

    async fn is_booted(&self) -> bool {
        let device = self.tools.registry.exact_device(&self.device).await;
        device.is_some_and(|device| device.is_booted())
    }

    /// The most fingers the device takes. The digitizer of a simulator has two.
    async fn at_once(&self, session: &dyn DeviceSession) -> usize {
        let capabilities = session.capabilities();
        if !capabilities.contains(Capabilities::TOUCH) {
            return 0;
        }
        if !capabilities.contains(Capabilities::MULTI_TOUCH) {
            return 1;
        }
        let device = self.tools.registry.exact_device(&self.device).await;
        match device.map(|device| device.platform) {
            Some(DevicePlatform::Android) => MAX_FINGERS,
            _ => 2,
        }
    }

    async fn send(self: &Arc<Self>, state: &mut State, touches: &[Touch]) -> Result<(), Code> {
        if state.closed {
            return Err(Code::HoldEnded);
        }
        if touches
            .iter()
            .any(|touch| (touch.phase == Phase::Begin) == state.down.contains_key(&touch.finger))
        {
            return Err(Code::WrongFinger);
        }
        if !state.registered {
            let restore = HoldRestore::touches(self.clone());
            state.registered = self
                .host
                .restore_after_hold(self.device.clone(), self.owner.clone(), restore)
                .await;
            if !state.registered {
                return Err(Code::HoldEnded);
            }
        }
        let registry = &self.tools.registry;
        let session = registry
            .session(&self.device)
            .await
            .map_err(|_| Code::NotBooted)?;
        let at_once = self.at_once(session.as_ref()).await;
        if touches
            .iter()
            .any(|touch| usize::from(touch.finger) >= at_once)
        {
            return Err(Code::Unsupported);
        }
        let size = session.display_info().ok_or(Code::NotBooted)?.point_size();
        // The channel of the hold may work on the device meanwhile. Its steps are not waited for.
        let _turn = timeout(TURN_LIMIT, self.tools.locks.lock(&self.device))
            .await
            .map_err(|_| Code::Busy)?;
        // Last, so that nothing of this waits between the yes and the touch.
        self.admitted().await?;
        let points: Vec<_> = touches
            .iter()
            .map(|touch| {
                let phase = match touch.phase {
                    Phase::Begin => TouchPhase::Began,
                    Phase::Move => TouchPhase::Moved,
                    Phase::End => TouchPhase::Ended,
                };
                let at = Point::new(touch.x * size.width, touch.y * size.height);
                TouchPoint::new(touch.finger, phase, at)
            })
            .collect();
        for point in &points {
            state.down.insert(point.finger, point.location);
        }
        let sent = timeout(SEND_LIMIT, self.screens.send_touches(&self.device, &points)).await;
        if !matches!(sent, Ok(Ok(()))) {
            // Nobody knows which fingers the device took.
            self.lift(state).await;
            return Err(Code::DeviceFailed);
        }
        for point in points {
            if point.phase == TouchPhase::Ended {
                state.down.remove(&point.finger);
            }
        }
        Ok(())
    }

    /// Lift what is down, without asking who holds the device: whoever does must not find a
    /// finger on it. A device that does not run has none.
    async fn lift(&self, state: &mut State) -> bool {
        if state.down.is_empty() {
            return true;
        }
        let points: Vec<_> = state
            .down
            .iter()
            .map(|(&finger, &at)| TouchPoint::new(finger, TouchPhase::Cancelled, at))
            .collect();
        let lifted = timeout(SEND_LIMIT, self.screens.send_touches(&self.device, &points)).await;
        let lifted = matches!(lifted, Ok(Ok(())));
        if lifted || !self.is_booted().await {
            state.down.clear();
        }
        state.down.is_empty()
    }
}

#[cfg(test)]
mod tests;
