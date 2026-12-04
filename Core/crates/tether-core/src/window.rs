//! Tether's window, for the tools that change what it shows: which device is selected, whether
//! a device's mirror runs, which devices its list leaves out, which real devices this Mac
//! trusts, and the Web Inspector windows it shows for a device's web views.
//!
//! These act on the app, not the device: an agent reads and drives a device the same whether or
//! not a window shows it. The app implements [`WindowHost`] and answers with a sentence that says
//! what happened, including when no window shows the device.

use async_trait::async_trait;

/// What the window is asked to do with one device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WindowAction {
    /// Select the device in the sidebar, as clicking it does.
    SelectDevice,
    /// Start the device's mirror, as Start Mirroring does.
    StartMirroring,
    /// Stop the device's mirror, as Stop Mirroring does. The device keeps running.
    StopMirroring,
    /// Drop the mirror's connection and open a fresh one, as the toolbar's Reconnect does.
    ReconnectMirroring,
    /// Leave the device out of the list, as Remove from List does. It is not deleted.
    RemoveFromList,
    /// Make this Mac stop trusting a real iPhone or iPad, as Unpair… does. The device is not
    /// touched beyond that, but using it again needs a cable and Trust on the device.
    UnpairDevice,
    /// Open the Web Inspector window for one of the device's web views, or bring it forward, as
    /// Inspect Web Views… and Inspect do. It names the web view (`perform_on_page`).
    OpenWebInspector,
}

impl WindowAction {
    pub const ALL: [Self; 7] = [
        Self::SelectDevice,
        Self::StartMirroring,
        Self::StopMirroring,
        Self::ReconnectMirroring,
        Self::RemoveFromList,
        Self::UnpairDevice,
        Self::OpenWebInspector,
    ];

    /// The name the foreign side uses: `selectDevice`, `startMirroring`, …
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SelectDevice => "selectDevice",
            Self::StartMirroring => "startMirroring",
            Self::StopMirroring => "stopMirroring",
            Self::ReconnectMirroring => "reconnectMirroring",
            Self::RemoveFromList => "removeFromList",
            Self::UnpairDevice => "unpairDevice",
            Self::OpenWebInspector => "openWebInspector",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.as_str() == name)
    }
}

/// Tether's window: does one [`WindowAction`] for a device.
#[async_trait]
pub trait WindowHost: Send + Sync {
    /// Does `action` for the device and returns one or two sentences on what happened, saying
    /// so when no window shows the device. A refusal is a sentence too.
    async fn perform(&self, action: WindowAction, device_id: &str) -> Result<String, String>;

    /// Does `action` for one page of the device: `page` names a web view as the web view tools
    /// take it (`None`: the device's only one). Actions that name no page ignore it.
    async fn perform_on_page(
        &self,
        action: WindowAction,
        device_id: &str,
        page: Option<&str>,
    ) -> Result<String, String> {
        let _ = page;
        self.perform(action, device_id).await
    }
}

#[cfg(any(test, feature = "testing"))]
pub mod fake {
    //! A [`WindowHost`] that records what it was asked and answers as told.

    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    pub struct FakeWindowHost {
        calls: Mutex<Vec<(WindowAction, String)>>,
        pages: Mutex<Vec<Option<String>>>,
        refusal: Mutex<Option<String>>,
    }

    impl FakeWindowHost {
        /// What it was asked, in order.
        pub fn calls(&self) -> Vec<(WindowAction, String)> {
            self.calls.lock().unwrap().clone()
        }

        /// The page each call named, in the order of `calls`.
        pub fn pages(&self) -> Vec<Option<String>> {
            self.pages.lock().unwrap().clone()
        }

        /// Every later call fails with `message`.
        pub fn refuse(&self, message: &str) {
            *self.refusal.lock().unwrap() = Some(message.to_owned());
        }
    }

    #[async_trait]
    impl WindowHost for FakeWindowHost {
        async fn perform(&self, action: WindowAction, device_id: &str) -> Result<String, String> {
            self.perform_on_page(action, device_id, None).await
        }

        async fn perform_on_page(
            &self,
            action: WindowAction,
            device_id: &str,
            page: Option<&str>,
        ) -> Result<String, String> {
            self.calls
                .lock()
                .unwrap()
                .push((action, device_id.to_owned()));
            self.pages.lock().unwrap().push(page.map(str::to_owned));
            match self.refusal.lock().unwrap().clone() {
                Some(message) => Err(message),
                None => Ok(format!("Did {} for {device_id}.", action.as_str())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for action in WindowAction::ALL {
            assert_eq!(WindowAction::from_name(action.as_str()), Some(action));
        }
        assert_eq!(WindowAction::from_name("nope"), None);
    }
}
