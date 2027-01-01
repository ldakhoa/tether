//! What this process can do with a running phone without a launcher command: see its screen and
//! send it input. Both go through files in the phone's folder that its owner can open.
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tether_core::model::{DeviceError, DeviceResult, HardwareButton, KeyPhase, Keystroke};
use tether_core::orientation::DeviceOrientation;
use tokio::time::{Instant, sleep};

use crate::input::Input;
use crate::ring::Ring;

/// Between two keys of one combination; a phone drops keys that change faster.
const KEY: Duration = Duration::from_millis(25);
/// The side button opens Siri when it is held this long.
const SIRI: Duration = Duration::from_millis(2500);
const TURNS_WITHIN: Duration = Duration::from_secs(3);

pub struct Live {
    folder: PathBuf,
    ring: OnceLock<Arc<Ring>>,
    input: Input,
}

impl Live {
    /// Of the phone whose folder this is.
    pub fn new(folder: &Path) -> Self {
        Self {
            folder: folder.into(),
            ring: OnceLock::new(),
            input: Input::of(folder),
        }
    }

    /// The phone's pictures, if it says where they are.
    pub fn ring(&self) -> Option<&Arc<Ring>> {
        if self.ring.get().is_none() {
            let ring = Arc::new(Ring::of(&self.folder)?);
            return Some(self.ring.get_or_init(|| ring));
        }
        self.ring.get()
    }

    pub(crate) fn input(&self) -> &Input {
        &self.input
    }

    /// How the phone was turned last. It says so once it has been.
    pub fn orientation(&self) -> DeviceOrientation {
        let said =
            std::fs::read_to_string(self.folder.join("data/orientation")).unwrap_or_default();
        DeviceOrientation::ALL
            .into_iter()
            .find(|orientation| orientation.as_str() == said.trim())
            .unwrap_or_default()
    }

    pub async fn rotate_to(&self, orientation: DeviceOrientation) -> DeviceResult<()> {
        self.input
            .send(&format!("orientation {}", orientation.as_str()))
            .await?;
        let started = Instant::now();
        while self.orientation() != orientation {
            if started.elapsed() > TURNS_WITHIN {
                return Err(DeviceError::TimedOut("turning the simulator".into()));
            }
            sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    }

    /// Presses a key with its modifiers held, and lets go of all of them whatever happens.
    pub async fn press(&self, stroke: Keystroke) -> DeviceResult<()> {
        let mut keys = stroke.modifiers.keys();
        keys.push(stroke.key);
        let mut result = Ok(());
        let mut held = Vec::new();
        for key in keys {
            held.push(key);
            result = self.input.key(key, KeyPhase::Down).await;
            if result.is_err() {
                break;
            }
            sleep(KEY).await;
        }
        for key in held.into_iter().rev() {
            result = result.and(self.input.key(key, KeyPhase::Up).await);
        }
        result
    }

    pub async fn hold(&self, button: HardwareButton, duration: Duration) -> DeviceResult<()> {
        let (name, duration) = match button {
            HardwareButton::AppSwitcher => return self.input.send("appswitcher").await,
            HardwareButton::Home => ("home", duration),
            HardwareButton::Lock => ("lock", duration),
            HardwareButton::VolumeUp => ("volup", duration),
            HardwareButton::VolumeDown => ("voldown", duration),
            HardwareButton::Side => ("side", duration),
            HardwareButton::Action => ("action", duration),
            HardwareButton::Siri => ("side", duration.max(SIRI)),
        };
        self.input.send(&format!("button {name} down")).await?;
        sleep(duration).await;
        self.input.send(&format!("button {name} up")).await
    }
}
