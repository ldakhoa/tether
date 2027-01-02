//! What Swift implements: devices and their sessions, the people to ask, the recorder and the
//! observer, as UniFFI foreign traits; and the adapters that make them `tether-core` traits.
//!
//! Every method takes and returns records, so a field can be added without changing a
//! signature. The traits are implemented once, by `TetherAgent`'s adapters over `TetherCore`
//! (the generated protocols are internal to that package), so adding a method later means
//! adding it there too, not breaking the app.
//!
//! Cancellation: dropping a Rust future that awaits a Swift method cancels the Swift task.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use tether_core::app_actions::{PermissionChange, PrivacyService, StatusBarOverride};
use tether_core::app_files::{AppContainer, AppFileEntry};
use tether_core::camera::{CameraFeedReport, CameraSource, MacCamera};
use tether_core::device::{
    DeviceBackend, DeviceSession, ReplacementTarget, RunningDevice, TapDecision, TypingRoute,
};
use tether_core::host::{
    self, ActivityOutcome, AgentActivity, AgentClient, ApprovalDecision, ApprovalProvider,
    ApprovalRequest, HandoffOutcome, HandoffProvider, HandoffReason, HandoffRequest, Passcode,
    RecordingService, RememberPasscode, SavedPasscode, ServerObserver, ServerStatus, UnlockOutcome,
    UnlockProvider, UnlockStatus,
};
use tether_core::locale::{DeviceLocale, LocaleChange};
use tether_core::model::*;
use tether_core::orientation::DeviceOrientation;
use tether_core::settings::{
    DeviceSetting, DeviceSettingsState, DeviceSettingsSupport, GeoLocation,
};
use tether_core::tools::buffer::{BufferCall, BufferResult, RollingBufferHost};
use tether_core::trace;
use tether_core::user_defaults::DomainContents;

use crate::app_actions::FfiStatusBarOverride;
use crate::camera::{FfiCameraFeedReport, FfiCameraSource, FfiMacCamera};
use crate::locale_files::*;
use crate::settings::*;
use crate::types::*;
use crate::user_defaults::FfiDefaultsDomainContents;

// MARK: Devices

/// Lets the core check retirement without a new device lookup.
#[uniffi::export(with_foreign)]
pub trait FfiReviewRegistration: Send + Sync {
    fn current(&self) -> bool;
}

// Use concrete records for the foreign objects returned by async callbacks.
#[derive(uniffi::Record)]
pub struct FfiReviewCheck {
    pub registration: Arc<dyn FfiReviewRegistration>,
}

/// See `tether_core::device::RunningDevice`.
#[derive(uniffi::Record)]
pub struct FfiRunningDevice {
    pub id: String,
    pub name: String,
    pub os: String,
    pub registration: Option<String>,
    pub used_by: Option<String>,
    pub use_id: Option<String>,
}

#[derive(uniffi::Record)]
pub struct FfiOpenedSession {
    pub session: Arc<dyn FfiSessionHost>,
}

/// The app's device registry, as one backend.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiDeviceHost: Send + Sync {
    /// Current devices. With `refresh`, ask the platform now.
    async fn devices(&self, refresh: bool) -> Result<Vec<FfiDevice>, FfiDeviceError>;
    /// How much runs on this Mac, for `tether status`.
    async fn capacity(&self) -> Option<crate::capacity::FfiMacCapacity>;
    /// The simulators and emulators that run now, for `tether shutdown --all`.
    async fn running_devices(&self) -> Vec<FfiRunningDevice>;
    /// Shuts down a device this Tether started, while it is still the one listed. A use of it ends
    /// only when it is the one `use_id` names.
    async fn shutdown_started(
        &self,
        device_id: String,
        registration: String,
        use_id: Option<String>,
    ) -> Result<(), FfiDeviceError>;
    /// Why nothing that fills the disk may begin now; None while there is room.
    async fn disk_shortage(&self) -> Option<String>;
    /// Returns once the device is booted.
    async fn boot(
        &self,
        device_id: String,
        review_registration: Option<String>,
    ) -> Result<(), FfiDeviceError>;
    async fn services_match(
        &self,
        device_id: String,
        profile: String,
        running: bool,
    ) -> Result<bool, FfiDeviceError>;
    async fn boot_with_services(
        &self,
        device_id: String,
        profile: String,
    ) -> Result<(), FfiDeviceError>;
    /// Starts a stopped Android emulator without its saved state and returns once it is booted.
    async fn cold_boot(
        &self,
        device_id: String,
        review_registration: Option<String>,
    ) -> Result<(), FfiDeviceError>;
    async fn shutdown(
        &self,
        device_id: String,
        review_registration: Option<String>,
    ) -> Result<(), FfiDeviceError>;
    async fn device_registration(&self, device_id: String) -> Option<String>;
    async fn review_registration(
        &self,
        device_id: String,
        registration: String,
    ) -> Option<FfiReviewCheck>;
    /// Return the adapter for this exact open, even if another guest takes the ID later.
    async fn open_session(
        &self,
        device_id: String,
        expected_emulator_generation: Option<String>,
        review_registration: Option<String>,
    ) -> Result<FfiOpenedSession, FfiDeviceError>;
    /// Creates a shut-down simulator. `model` is a device type name or identifier; `os_version`
    /// names the runtime (`None` is the newest that fits). An unknown model or version fails
    /// with the choices there are. `temporary` is set when an agent made the simulator for its own
    /// session: the host records its id, so that a Tether that crashed deletes it at the next launch.
    async fn create_simulator(
        &self,
        name: String,
        model: String,
        os_version: Option<String>,
        temporary: bool,
    ) -> Result<FfiDevice, FfiDeviceError>;
    /// Changes the name a simulator or an Android emulator is listed under; its id stays.
    async fn rename_device(&self, device_id: String, name: String) -> Result<(), FfiDeviceError>;
    /// Copies a shut-down Apple simulator into the same device set.
    async fn clone_simulator(
        &self,
        device_id: String,
        name: String,
    ) -> Result<FfiDevice, FfiDeviceError>;
    /// Erases all content and settings on a shut-down Apple simulator.
    async fn erase_simulator(
        &self,
        device_id: String,
        review_registration: Option<String>,
    ) -> Result<(), FfiDeviceError>;
    /// Deletes the device and everything on it, shutting it down first if it is running.
    async fn delete_device(
        &self,
        device_id: String,
        review_registration: Option<String>,
    ) -> Result<(), FfiDeviceError>;
    /// Erases a stopped Android emulator's apps and data, keeping the emulator and its settings.
    async fn wipe_device_data(
        &self,
        device_id: String,
        review_registration: Option<String>,
    ) -> Result<(), FfiDeviceError>;
    /// Starts a stopped simulator after a restart: slim or full as `slim` says, or, `None`, the
    /// way it ran before (the same slim choice or service tier). With `remember`, `slim` becomes
    /// the way Tether starts it from then on: the person chose it, not an agent.
    async fn boot_as(
        &self,
        device_id: String,
        slim: Option<bool>,
        remember: bool,
        review_registration: Option<String>,
    ) -> Result<(), FfiDeviceError>;
    /// Refuses a start `boot_as` would refuse because of the way it asks for, for a caller about
    /// to shut the simulator down first.
    async fn check_boot_as(
        &self,
        device_id: String,
        slim: Option<bool>,
    ) -> Result<(), FfiDeviceError>;
    /// The installed simulator runtime images and their shared caches. Reads only.
    async fn simulator_runtimes(&self) -> Result<Vec<FfiSimulatorRuntimeCache>, FfiDeviceError>;
    /// Builds a runtime's shared cache and returns its state after. One build per runtime runs
    /// at a time; a second call waits for it.
    async fn build_shared_cache(
        &self,
        runtime_id: String,
    ) -> Result<FfiSimulatorRuntimeCache, FfiDeviceError>;
    /// The device types and runtimes `create_simulator` can use, Android's profiles and system
    /// images among them when the Mac has an Android SDK. Reads only.
    async fn simulator_catalog(&self) -> Result<FfiSimulatorCatalog, FfiDeviceError>;
    /// A stopped Android emulator's settings, read from its files.
    async fn emulator_configuration(
        &self,
        device_id: String,
    ) -> Result<FfiEmulatorConfiguration, FfiDeviceError>;
    /// Writes a stopped Android emulator's settings for its next start; refuses a running one
    /// and a storage change.
    async fn configure_emulator(
        &self,
        device_id: String,
        configuration: FfiEmulatorConfiguration,
    ) -> Result<(), FfiDeviceError>;
    /// Copies a stopped Android emulator under `name` and the AVD ID made from it; refuses a
    /// running one and a taken AVD ID.
    async fn duplicate_emulator(
        &self,
        device_id: String,
        name: String,
    ) -> Result<FfiDevice, FfiDeviceError>;
}

/// How an Android emulator starts: `EmulatorBootOption`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiEmulatorBootOption {
    Quick,
    Cold,
}

/// A stopped Android emulator's settings: `EmulatorConfiguration`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiEmulatorConfiguration {
    pub name: String,
    pub memory_mb: u32,
    pub cores: u32,
    /// Read only.
    pub storage_mb: u32,
    pub boot: FfiEmulatorBootOption,
}

impl From<FfiEmulatorConfiguration> for EmulatorConfiguration {
    fn from(c: FfiEmulatorConfiguration) -> Self {
        Self {
            name: c.name,
            memory_mb: c.memory_mb,
            cores: c.cores,
            storage_mb: c.storage_mb,
            boot: match c.boot {
                FfiEmulatorBootOption::Quick => EmulatorBootOption::Quick,
                FfiEmulatorBootOption::Cold => EmulatorBootOption::Cold,
            },
        }
    }
}

impl From<&EmulatorConfiguration> for FfiEmulatorConfiguration {
    fn from(c: &EmulatorConfiguration) -> Self {
        Self {
            name: c.name.clone(),
            memory_mb: c.memory_mb,
            cores: c.cores,
            storage_mb: c.storage_mb,
            boot: match c.boot {
                EmulatorBootOption::Quick => FfiEmulatorBootOption::Quick,
                EmulatorBootOption::Cold => FfiEmulatorBootOption::Cold,
            },
        }
    }
}

/// A simulator device type and the runtimes that run it: `SimulatorModel`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSimulatorModel {
    pub id: String,
    pub name: String,
    pub platform: FfiDevicePlatform,
    /// An Android profile's screen, such as "1080 × 2424, 420 dpi"; `None` for Apple's.
    pub hardware: Option<String>,
    /// Newest first; never empty.
    pub runtime_ids: Vec<String>,
}

/// An installed simulator runtime: `SimulatorRuntime`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSimulatorRuntime {
    pub id: String,
    pub name: String,
    pub platform: FfiDevicePlatform,
    pub version: String,
}

/// What `create_simulator` can make: `SimulatorCatalog`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSimulatorCatalog {
    pub models: Vec<FfiSimulatorModel>,
    /// Newest first.
    pub runtimes: Vec<FfiSimulatorRuntime>,
    /// Platforms that cannot be made now, with the reason: `UnavailablePlatform`.
    pub unavailable: Vec<FfiUnavailablePlatform>,
}

/// A platform `create_simulator` cannot make devices for now: `UnavailablePlatform`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiUnavailablePlatform {
    pub platform: FfiDevicePlatform,
    pub reason: String,
}

impl From<FfiSimulatorCatalog> for SimulatorCatalog {
    fn from(catalog: FfiSimulatorCatalog) -> Self {
        Self {
            models: catalog
                .models
                .into_iter()
                .map(|model| SimulatorModel {
                    id: model.id,
                    name: model.name,
                    platform: model.platform.into(),
                    hardware: model.hardware,
                    runtime_ids: model.runtime_ids,
                })
                .collect(),
            runtimes: catalog
                .runtimes
                .into_iter()
                .map(|runtime| SimulatorRuntime {
                    id: runtime.id,
                    name: runtime.name,
                    platform: runtime.platform.into(),
                    version: runtime.version,
                })
                .collect(),
            unavailable: catalog
                .unavailable
                .into_iter()
                .map(|entry| UnavailablePlatform {
                    platform: entry.platform.into(),
                    reason: entry.reason,
                })
                .collect(),
        }
    }
}

/// The focus value belongs to the app and is passed back only for the checked edit.
#[derive(uniffi::Record)]
pub struct FfiReplacementTarget {
    pub process_id: i32,
    pub focus: String,
}

/// One open device session: `TetherCore.DeviceSession`. Gestures the core composes from
/// touches (double tap, pinch, strokes, drags) go through `send_touch` and `send_touches`;
/// the rest use the session's own implementation.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiSessionHost: Send + Sync {
    fn device(&self) -> FfiDevice;
    fn emulator_generation(&self) -> Option<String>;
    /// `DeviceCapabilities` raw value.
    fn capabilities(&self) -> u32;
    fn display_info(&self) -> Option<FfiDisplayInfo>;
    fn display_change_token(&self) -> Option<u64>;
    /// Milliseconds since the display last drew something new, when it can tell.
    fn display_still_ms(&self) -> Option<u64>;
    /// Milliseconds since the last `ui_tree` asked the app for its elements.
    fn ui_tree_age_ms(&self) -> Option<u64>;
    /// The process of the app whose elements the last `ui_tree` read, when the backend knows it.
    fn ui_tree_process_id(&self) -> Option<i32>;
    /// How many times a person sent input to the device themselves (`PersonInput`).
    fn person_input_count(&self) -> u64;
    fn orientation(&self) -> FfiOrientation;
    /// The orientation read from the device now, which can differ from `orientation` when
    /// nobody is watching it.
    async fn refresh_orientation(&self) -> Result<FfiOrientation, FfiDeviceError>;
    /// Turns the device and returns once it has taken the orientation.
    async fn set_orientation(&self, orientation: FfiOrientation) -> Result<(), FfiDeviceError>;

    async fn screenshot(
        &self,
        request: FfiScreenshotRequest,
    ) -> Result<FfiScreenshot, FfiDeviceError>;

    /// A touch is coming, but its place is still being worked out. Returns at once.
    fn prepare_for_input(&self);
    async fn send_touch(&self, phase: FfiTouchPhase, at: FfiPoint) -> Result<(), FfiDeviceError>;
    async fn send_touches(&self, touches: Vec<FfiTouch>) -> Result<(), FfiDeviceError>;
    async fn tap(&self, at: FfiPoint) -> Result<(), FfiDeviceError>;
    async fn long_press(&self, at: FfiPoint, duration: Duration) -> Result<(), FfiDeviceError>;
    async fn swipe(
        &self,
        from: FfiPoint,
        to: FfiPoint,
        duration: Duration,
    ) -> Result<(), FfiDeviceError>;

    async fn send_key(&self, key: u16, phase: FfiKeyPhase) -> Result<(), FfiDeviceError>;
    async fn press(&self, keystroke: FfiKeystroke) -> Result<(), FfiDeviceError>;
    async fn check_auto_replacement(
        &self,
        text: String,
    ) -> Result<Option<FfiReplacementTarget>, FfiDeviceError>;
    async fn replace_text_in_app(
        &self,
        text: String,
        target: FfiReplacementTarget,
    ) -> Result<(), FfiDeviceError>;
    async fn type_text(&self, text: String) -> Result<(), FfiDeviceError>;
    async fn type_text_routed(
        &self,
        text: String,
        route: FfiTypingRoute,
    ) -> Result<(), FfiDeviceError>;
    async fn replace_text(&self, text: String) -> Result<(), FfiDeviceError>;
    async fn ime_action(&self) -> Result<(), FfiDeviceError>;
    async fn ime_layout(&self) -> Result<FfiKeyboardLayout, FfiDeviceError>;
    async fn press_button(&self, button: FfiHardwareButton) -> Result<(), FfiDeviceError>;
    /// The system Back: Android's Back key. Unsupported elsewhere.
    async fn system_back(&self) -> Result<(), FfiDeviceError>;
    /// Hides the on-screen keyboard without the app's help (Android). True when one was showing
    /// and is gone, false when none was showing; unsupported where the device cannot do it.
    async fn hide_keyboard(&self) -> Result<bool, FfiDeviceError>;
    /// Shows or hides the on-screen keyboard of a simulator; unsupported elsewhere.
    async fn toggle_keyboard(&self) -> Result<(), FfiDeviceError>;
    async fn has_recent_keyboard(&self) -> Result<bool, FfiDeviceError>;
    async fn reset_recent_keyboard(&self) -> Result<(), FfiDeviceError>;
    /// Presses `button`, holds it for `duration`, then releases it.
    async fn hold_button(
        &self,
        button: FfiHardwareButton,
        duration: Duration,
    ) -> Result<(), FfiDeviceError>;
    /// Turns the Digital Crown by `amount` crown units over `duration`.
    async fn rotate_crown(&self, amount: f64, duration: Duration) -> Result<(), FfiDeviceError>;
    /// A foldable's posture and the display it shows; unsupported on other devices.
    async fn posture_state(&self) -> Result<FfiPostureState, FfiDeviceError>;
    /// Folds or unfolds a foldable; returns once the display that goes with it is lit.
    async fn fold(&self, request: FfiFoldRequest) -> Result<(), FfiDeviceError>;
    async fn perform(&self, action: FfiSystemAction) -> Result<(), FfiDeviceError>;

    async fn hit_test(&self, at: FfiPoint) -> Result<Vec<FfiUiNode>, FfiDeviceError>;
    /// The accessibility tree, flattened depth-first with parents first.
    async fn ui_tree(&self, for_target: bool) -> Result<Vec<FfiUiNode>, FfiDeviceError>;
    async fn native_tap_tree(&self) -> Result<Vec<FfiUiNode>, FfiDeviceError>;
    async fn choose_tap(&self, intent: String, controls: Vec<String>) -> FfiTapDecision;

    async fn accessibility_hit(&self, at: FfiPoint) -> Result<Option<FfiUiNode>, FfiDeviceError>;

    async fn installed_apps(&self) -> Result<Vec<FfiApp>, FfiDeviceError>;
    /// Bundle identifiers of the apps running now; unsupported where the device cannot tell.
    async fn running_apps(&self) -> Result<Vec<String>, FfiDeviceError>;
    async fn foreground_app(&self) -> Result<Option<FfiApp>, FfiDeviceError>;
    async fn launch_app(
        &self,
        bundle_id: String,
        options: FfiLaunchOptions,
    ) -> Result<Option<i32>, FfiDeviceError>;
    async fn terminate_app(&self, bundle_id: String) -> Result<(), FfiDeviceError>;
    async fn install_app(&self, path: String) -> Result<(), FfiDeviceError>;
    async fn uninstall_app(&self, bundle_id: String) -> Result<(), FfiDeviceError>;
    async fn clear_app_data(&self, bundle_id: String) -> Result<(), FfiDeviceError>;
    async fn open_url(&self, url: String) -> Result<(), FfiDeviceError>;
    /// Copies the app's data into `directory` and returns the path of the copy.
    async fn download_app_data(
        &self,
        bundle_id: String,
        directory: String,
    ) -> Result<String, FfiDeviceError>;

    async fn diagnostic_reports(&self) -> Result<Vec<FfiReport>, FfiDeviceError>;
    async fn read_diagnostic_report(&self, id: String) -> Result<Vec<u8>, FfiDeviceError>;
    async fn recent_logs(
        &self,
        filter: FfiLogFilter,
        interval: Duration,
        limit: u32,
    ) -> Result<Vec<FfiLogEntry>, FfiDeviceError>;

    /// The device's settings; a field the device cannot report is `None`.
    async fn settings(&self) -> Result<FfiSettingsState, FfiDeviceError>;
    /// Which settings (and the simulated location) the device can change, and why not.
    async fn settings_support(&self) -> FfiSettingsSupport;
    async fn apply_setting(&self, setting: FfiDeviceSetting) -> Result<(), FfiDeviceError>;
    /// `None` gives the device its own location back and stops a route.
    async fn set_simulated_location(
        &self,
        location: Option<FfiGeoLocation>,
    ) -> Result<(), FfiDeviceError>;
    /// Moves the device along `route` at `speed` metres per second.
    async fn play_route(
        &self,
        route: Vec<FfiGeoLocation>,
        speed: f64,
    ) -> Result<(), FfiDeviceError>;

    /// Delivers a push notification (`payload` is JSON, already checked) to `bundle_id`.
    async fn send_push_notification(
        &self,
        payload: Vec<u8>,
        bundle_id: String,
    ) -> Result<(), FfiDeviceError>;
    /// Grants, revokes or resets a permission. `change` is "grant", "revoke" or "reset" and
    /// `service` one of the `PrivacyService` raw values; `bundle_id` is `None` for every app.
    async fn change_permission(
        &self,
        change: String,
        service: String,
        bundle_id: Option<String>,
    ) -> Result<(), FfiDeviceError>;
    /// `None` removes every override.
    async fn set_status_bar_override(
        &self,
        status_bar: Option<FfiStatusBarOverride>,
    ) -> Result<(), FfiDeviceError>;
    async fn reset_keychain(&self) -> Result<(), FfiDeviceError>;
    /// The simulator camera's source; `None` turns it off.
    async fn list_app_permissions(
        &self,
        bundle_id: Option<String>,
    ) -> Result<String, FfiDeviceError>;
    async fn set_ca_debug(&self, option: String, enabled: bool) -> Result<(), FfiDeviceError>;
    async fn simulate_memory_warning(&self) -> Result<(), FfiDeviceError>;
    async fn device_utility(&self, request: FfiDeviceUtility) -> Result<String, FfiDeviceError>;
    async fn send_emulator_event(&self, event: FfiEmulatorEvent) -> Result<(), FfiDeviceError>;
    async fn add_media(&self, paths: Vec<String>) -> Result<(), FfiDeviceError>;
    async fn paste_text(&self, text: String, insert: bool) -> Result<(), FfiDeviceError>;
    /// Why the device's clipboard cannot be reached; `None` where it can.
    fn clipboard_unavailable(&self) -> Option<String>;
    async fn clipboard_text(&self) -> Result<String, FfiDeviceError>;
    async fn set_clipboard_text(&self, text: String) -> Result<(), FfiDeviceError>;
    /// Presses Copy or Cut; the text that put on the clipboard, `None` when nothing was copied.
    async fn copy_selection(&self, cut: bool) -> Result<Option<String>, FfiDeviceError>;
    /// The device pasteboard's text, `None` when it holds none.
    async fn pasteboard_text(&self) -> Result<Option<String>, FfiDeviceError>;
    /// A running emulator's snapshots, newest first, without its Quick Boot state.
    async fn list_emulator_snapshots(
        &self,
    ) -> Result<Vec<crate::snapshots::FfiEmulatorSnapshot>, FfiDeviceError>;
    /// Saves the emulator's state under `name`, which must be free; returns the new snapshot.
    async fn save_emulator_snapshot(
        &self,
        name: String,
    ) -> Result<crate::snapshots::FfiEmulatorSnapshot, FfiDeviceError>;
    /// Loads the snapshot with this name or id.
    async fn load_emulator_snapshot(&self, name: String) -> Result<(), FfiDeviceError>;
    /// Deletes the snapshot with this name or id.
    async fn delete_emulator_snapshot(&self, name: String) -> Result<(), FfiDeviceError>;
    async fn get_camera_feed(&self) -> Result<FfiCameraFeedReport, FfiDeviceError>;
    async fn set_camera_mirror(&self, mirror: String) -> Result<(), FfiDeviceError>;
    async fn list_cameras(&self) -> Result<Vec<FfiMacCamera>, FfiDeviceError>;

    async fn set_camera_feed(
        &self,
        source: Option<FfiCameraSource>,
    ) -> Result<FfiCameraFeedReport, FfiDeviceError>;
    async fn launch_app_with_camera(
        &self,
        bundle_id: String,
        options: FfiLaunchOptions,
    ) -> Result<Option<i32>, FfiDeviceError>;

    /// What `bundle_id` has saved in its preferences, one record per domain (its own first, then
    /// its app groups). `domain` limits it to one.
    async fn user_defaults(
        &self,
        bundle_id: String,
        domain: Option<String>,
    ) -> Result<Vec<FfiDefaultsDomainContents>, FfiDeviceError>;
    /// Saves `value_json` (one JSON value, dates and data tagged) under `key`.
    async fn set_user_default(
        &self,
        bundle_id: String,
        domain: Option<String>,
        key: String,
        value_json: String,
    ) -> Result<(), FfiDeviceError>;
    /// Deletes `key` and says whether it was there.
    async fn remove_user_default(
        &self,
        bundle_id: String,
        domain: Option<String>,
        key: String,
    ) -> Result<bool, FfiDeviceError>;

    /// The language and region the device is set to.
    async fn locale(&self) -> Result<FfiDeviceLocale, FfiDeviceError>;
    /// Sets them and restarts what has to restart to show them; says what it restarted.
    async fn set_locale(&self, locale: FfiDeviceLocale) -> Result<FfiLocaleChange, FfiDeviceError>;

    /// What is directly inside `path` of an app's container: its data container, or the app
    /// group container `group` names.
    async fn list_app_files(
        &self,
        bundle_id: String,
        group: Option<String>,
        path: String,
    ) -> Result<Vec<FfiAppFileEntry>, FfiDeviceError>;
    /// What is at `path`, `None` when nothing is.
    async fn app_file_info(
        &self,
        bundle_id: String,
        group: Option<String>,
        path: String,
    ) -> Result<Option<FfiAppFileEntry>, FfiDeviceError>;
    /// Copies the file to `destination` on this Mac, at most `limit` bytes; returns the bytes
    /// copied.
    async fn pull_app_file(
        &self,
        bundle_id: String,
        group: Option<String>,
        path: String,
        destination: String,
        limit: Option<u64>,
    ) -> Result<u64, FfiDeviceError>;
    /// Copies the file `source` on this Mac to `path`, replacing what is there.
    async fn push_app_file(
        &self,
        bundle_id: String,
        group: Option<String>,
        path: String,
        source: String,
    ) -> Result<(), FfiDeviceError>;
}

pub struct DeviceHostBackend(pub Arc<dyn FfiDeviceHost>);

impl DeviceHostBackend {
    async fn open(
        &self,
        id: &str,
        generation: Option<String>,
        registration: Option<String>,
    ) -> DeviceResult<Arc<dyn DeviceSession>> {
        let session = self
            .0
            .open_session(id.to_owned(), generation, registration)
            .await?;
        Ok(Arc::new(SessionAdapter(session.session)))
    }
}

#[async_trait]
impl DeviceBackend for DeviceHostBackend {
    async fn devices(&self, refresh: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
        Ok(self
            .0
            .devices(refresh)
            .await?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    async fn capacity(&self) -> Option<serde_json::Value> {
        let report = tether_hub_link::capacity::MacCapacity::from(self.0.capacity().await?);
        serde_json::to_value(report).ok()
    }

    async fn running_devices(&self) -> Option<Vec<RunningDevice>> {
        let devices = self.0.running_devices().await.into_iter();
        Some(
            devices
                .map(|device| RunningDevice {
                    id: device.id,
                    name: device.name,
                    os: device.os,
                    registration: device.registration,
                    used_by: device.used_by,
                    use_id: device.use_id,
                })
                .collect(),
        )
    }

    async fn shutdown_started(
        &self,
        id: &str,
        registration: &str,
        use_id: Option<&str>,
    ) -> DeviceResult<()> {
        Ok(self
            .0
            .shutdown_started(id.into(), registration.into(), use_id.map(Into::into))
            .await?)
    }

    async fn disk_shortage(&self) -> Option<String> {
        self.0.disk_shortage().await
    }

    async fn boot(&self, id: &str) -> DeviceResult<()> {
        Ok(self
            .0
            .boot(
                id.to_owned(),
                tether_core::device::expected_registration(id)?,
            )
            .await?)
    }

    async fn services_match(&self, id: &str, profile: &str, running: bool) -> DeviceResult<bool> {
        Ok(self
            .0
            .services_match(id.into(), profile.into(), running)
            .await?)
    }

    async fn boot_with_services(&self, id: &str, profile: &str) -> DeviceResult<()> {
        Ok(self.0.boot_with_services(id.into(), profile.into()).await?)
    }

    async fn cold_boot(&self, id: &str) -> DeviceResult<()> {
        Ok(self
            .0
            .cold_boot(
                id.to_owned(),
                tether_core::device::expected_registration(id)?,
            )
            .await?)
    }

    async fn shutdown(&self, id: &str) -> DeviceResult<()> {
        Ok(self
            .0
            .shutdown(
                id.to_owned(),
                tether_core::device::expected_registration(id)?,
            )
            .await?)
    }

    async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        self.open(id, None, None).await
    }

    async fn open_emulator_session(
        &self,
        id: &str,
        generation: &str,
    ) -> DeviceResult<Arc<dyn DeviceSession>> {
        self.open(id, Some(generation.into()), None).await
    }

    async fn device_registration(&self, id: &str) -> DeviceResult<Option<String>> {
        self.0
            .device_registration(id.into())
            .await
            .map(Some)
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))
    }

    async fn review_check(
        &self,
        id: &str,
        registration: &str,
    ) -> Option<tether_core::device::ReviewCheck> {
        let check = self
            .0
            .review_registration(id.into(), registration.into())
            .await?;
        Some(Arc::new(move || check.registration.current()))
    }

    async fn open_registered_session(
        &self,
        id: &str,
        registration: &str,
    ) -> DeviceResult<Arc<dyn DeviceSession>> {
        self.open(id, None, Some(registration.into())).await
    }

    async fn create_simulator(
        &self,
        name: &str,
        model: &str,
        os_version: Option<&str>,
        temporary: bool,
    ) -> DeviceResult<DeviceDescriptor> {
        Ok(self
            .0
            .create_simulator(
                name.to_owned(),
                model.to_owned(),
                os_version.map(str::to_owned),
                temporary,
            )
            .await?
            .into())
    }

    async fn rename_device(&self, id: &str, name: &str) -> DeviceResult<()> {
        Ok(self.0.rename_device(id.to_owned(), name.to_owned()).await?)
    }

    async fn clone_simulator(&self, id: &str, name: &str) -> DeviceResult<DeviceDescriptor> {
        Ok(self
            .0
            .clone_simulator(id.to_owned(), name.to_owned())
            .await?
            .into())
    }

    async fn erase_simulator(&self, id: &str) -> DeviceResult<()> {
        Ok(self
            .0
            .erase_simulator(
                id.to_owned(),
                tether_core::device::expected_registration(id)?,
            )
            .await?)
    }

    async fn delete_device(&self, id: &str) -> DeviceResult<()> {
        Ok(self
            .0
            .delete_device(
                id.to_owned(),
                tether_core::device::expected_registration(id)?,
            )
            .await?)
    }

    async fn wipe_device_data(&self, id: &str) -> DeviceResult<()> {
        Ok(self
            .0
            .wipe_device_data(
                id.to_owned(),
                tether_core::device::expected_registration(id)?,
            )
            .await?)
    }

    async fn simulator_catalog(&self) -> DeviceResult<SimulatorCatalog> {
        Ok(self.0.simulator_catalog().await?.into())
    }

    async fn boot_as(&self, id: &str, slim: Option<bool>, remember: bool) -> DeviceResult<()> {
        Ok(self
            .0
            .boot_as(
                id.to_owned(),
                slim,
                remember,
                tether_core::device::expected_registration(id)?,
            )
            .await?)
    }

    async fn check_boot_as(&self, id: &str, slim: Option<bool>) -> DeviceResult<()> {
        Ok(self.0.check_boot_as(id.to_owned(), slim).await?)
    }

    async fn simulator_runtimes(&self) -> DeviceResult<Vec<SimulatorRuntimeCache>> {
        Ok(self
            .0
            .simulator_runtimes()
            .await?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    async fn build_shared_cache(&self, runtime_id: &str) -> DeviceResult<SimulatorRuntimeCache> {
        Ok(self
            .0
            .build_shared_cache(runtime_id.to_owned())
            .await?
            .into())
    }

    async fn emulator_configuration(&self, id: &str) -> DeviceResult<EmulatorConfiguration> {
        Ok(self.0.emulator_configuration(id.to_owned()).await?.into())
    }

    async fn configure_emulator(
        &self,
        id: &str,
        configuration: &EmulatorConfiguration,
    ) -> DeviceResult<()> {
        Ok(self
            .0
            .configure_emulator(id.to_owned(), configuration.into())
            .await?)
    }

    async fn duplicate_emulator(&self, id: &str, name: &str) -> DeviceResult<DeviceDescriptor> {
        Ok(self
            .0
            .duplicate_emulator(id.to_owned(), name.to_owned())
            .await?
            .into())
    }
}

/// A Swift session as a `tether-core` session.
pub struct SessionAdapter(pub Arc<dyn FfiSessionHost>);

#[async_trait]
impl DeviceSession for SessionAdapter {
    fn device(&self) -> DeviceDescriptor {
        self.0.device().into()
    }

    fn emulator_generation(&self) -> Option<String> {
        self.0.emulator_generation()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities(self.0.capabilities())
    }

    fn display_info(&self) -> Option<DisplayInfo> {
        self.0.display_info().map(Into::into)
    }

    fn display_change_token(&self) -> Option<u64> {
        self.0.display_change_token()
    }

    fn display_still_for(&self) -> Option<Duration> {
        self.0.display_still_ms().map(Duration::from_millis)
    }

    fn ui_tree_age(&self) -> Option<Duration> {
        self.0.ui_tree_age_ms().map(Duration::from_millis)
    }

    fn person_input_count(&self) -> u64 {
        self.0.person_input_count()
    }

    fn ui_tree_process_id(&self) -> Option<i32> {
        self.0.ui_tree_process_id()
    }

    fn orientation(&self) -> DeviceOrientation {
        self.0.orientation().into()
    }

    async fn current_orientation(&self) -> DeviceResult<DeviceOrientation> {
        Ok(self.0.refresh_orientation().await?.into())
    }

    async fn rotate_to(&self, orientation: DeviceOrientation) -> DeviceResult<()> {
        Ok(self.0.set_orientation(orientation.into()).await?)
    }

    async fn screenshot(&self, request: ScreenshotRequest) -> DeviceResult<EncodedScreenshot> {
        Ok(self
            .0
            .screenshot(request.into())
            .await?
            .into_core(request.format))
    }

    fn prepare_for_input(&self) {
        self.0.prepare_for_input();
    }

    async fn send_touch(&self, phase: TouchPhase, at: Point) -> DeviceResult<()> {
        let _span = trace::span("input_dispatch");
        Ok(self.0.send_touch(phase.into(), at.into()).await?)
    }

    async fn send_touches(&self, touches: &[TouchPoint]) -> DeviceResult<()> {
        let _span = trace::span("input_dispatch");
        Ok(self
            .0
            .send_touches(touches.iter().map(Into::into).collect())
            .await?)
    }

    async fn tap(&self, at: Point) -> DeviceResult<()> {
        let _span = trace::span("input_dispatch");
        Ok(self.0.tap(at.into()).await?)
    }

    async fn long_press(&self, at: Point, duration: Duration) -> DeviceResult<()> {
        let _span = trace::span("input_dispatch");
        Ok(self.0.long_press(at.into(), duration).await?)
    }

    async fn swipe(&self, from: Point, to: Point, duration: Duration) -> DeviceResult<()> {
        let _span = trace::span("input_dispatch");
        Ok(self.0.swipe(from.into(), to.into(), duration).await?)
    }

    async fn send_key(&self, key: HidKey, phase: KeyPhase) -> DeviceResult<()> {
        let _span = trace::span("input_dispatch");
        Ok(self.0.send_key(key.0, phase.into()).await?)
    }

    async fn press(&self, keystroke: Keystroke) -> DeviceResult<()> {
        let _span = trace::span("input_dispatch");
        Ok(self.0.press(keystroke.into()).await?)
    }

    async fn check_auto_replacement(&self, text: &str) -> DeviceResult<()> {
        self.auto_replacement_target(text).await.map(|_| ())
    }

    async fn auto_replacement_target(&self, text: &str) -> DeviceResult<Option<ReplacementTarget>> {
        if self.device().kind != DeviceKind::Simulator {
            return Ok(None);
        }
        Ok(self
            .0
            .check_auto_replacement(text.to_owned())
            .await?
            .map(|target| ReplacementTarget {
                process_id: target.process_id,
                focus: target.focus,
            }))
    }

    async fn replace_text_in_app(&self, text: &str, target: ReplacementTarget) -> DeviceResult<()> {
        let _span = trace::span("input_dispatch");
        let target = FfiReplacementTarget {
            process_id: target.process_id,
            focus: target.focus,
        };
        Ok(self.0.replace_text_in_app(text.to_owned(), target).await?)
    }

    async fn type_text(&self, text: &str) -> DeviceResult<()> {
        let _span = trace::span("input_dispatch");
        Ok(self.0.type_text(text.to_owned()).await?)
    }

    async fn type_text_routed(&self, text: &str, route: TypingRoute) -> DeviceResult<()> {
        let route = match route {
            TypingRoute::Auto => return self.type_text(text).await,
            TypingRoute::Direct => FfiTypingRoute::Direct,
            TypingRoute::DirectReplace => FfiTypingRoute::DirectReplace,
            TypingRoute::Keys => FfiTypingRoute::Keys,
        };
        let _span = trace::span("input_dispatch");
        Ok(self.0.type_text_routed(text.to_owned(), route).await?)
    }

    async fn replace_text(&self, text: &str) -> DeviceResult<()> {
        Ok(self.0.replace_text(text.to_owned()).await?)
    }

    async fn ime_action(&self) -> DeviceResult<()> {
        Ok(self.0.ime_action().await?)
    }

    async fn ime_layout(&self) -> DeviceResult<KeyboardLayout> {
        let layout = self.0.ime_layout().await?;
        let bounds = |rect: FfiRect| Rect::new(rect.x, rect.y, rect.width, rect.height);
        Ok(KeyboardLayout {
            screen: Size::new(layout.width, layout.height),
            keyboard: layout.keyboard.map(bounds),
            action: layout.action.map(bounds),
        })
    }

    async fn press_button(&self, button: HardwareButton) -> DeviceResult<()> {
        let _span = trace::span("input_dispatch");
        Ok(self.0.press_button(button.into()).await?)
    }

    async fn system_back(&self) -> DeviceResult<()> {
        let _span = trace::span("input_dispatch");
        Ok(self.0.system_back().await?)
    }

    async fn hide_keyboard(&self) -> DeviceResult<KeyboardDismissal> {
        Ok(if self.0.hide_keyboard().await? {
            KeyboardDismissal::Hidden
        } else {
            KeyboardDismissal::NotShown
        })
    }

    async fn toggle_keyboard(&self) -> DeviceResult<()> {
        Ok(self.0.toggle_keyboard().await?)
    }

    async fn has_recent_keyboard(&self) -> DeviceResult<bool> {
        Ok(self.0.has_recent_keyboard().await?)
    }

    async fn reset_recent_keyboard(&self) -> DeviceResult<()> {
        Ok(self.0.reset_recent_keyboard().await?)
    }

    async fn hold_button(&self, button: HardwareButton, duration: Duration) -> DeviceResult<()> {
        let _span = trace::span("input_dispatch");
        Ok(self.0.hold_button(button.into(), duration).await?)
    }

    async fn rotate_crown(&self, amount: f64, duration: Duration) -> DeviceResult<()> {
        Ok(self.0.rotate_crown(amount, duration).await?)
    }

    async fn posture_state(&self) -> DeviceResult<PostureState> {
        Ok(self.0.posture_state().await?.into())
    }

    async fn fold(&self, request: FoldRequest) -> DeviceResult<()> {
        Ok(self.0.fold(request.into()).await?)
    }

    async fn perform(&self, action: SystemAction) -> DeviceResult<()> {
        Ok(self.0.perform(action.into()).await?)
    }

    async fn hit_test(&self, point: Point) -> DeviceResult<Option<UiElement>> {
        let _span = trace::span("hit_testing");
        let nodes = self.0.hit_test(point.into()).await?;
        if nodes.is_empty() {
            Ok(None)
        } else {
            ui_tree_from_nodes(nodes).map(Some)
        }
    }

    async fn ui_tree(&self) -> DeviceResult<UiElement> {
        let _span = trace::span("ui_discovery");
        ui_tree_from_nodes(self.0.ui_tree(false).await?)
    }

    async fn native_tap_tree(&self) -> DeviceResult<Option<UiElement>> {
        let _span = trace::span("ui_discovery");
        let nodes = self.0.native_tap_tree().await?;
        if nodes.is_empty() {
            Ok(None)
        } else {
            ui_tree_from_nodes(nodes).map(Some)
        }
    }

    async fn ui_tree_for_target(&self) -> DeviceResult<UiElement> {
        let _span = trace::span("ui_discovery");
        ui_tree_from_nodes(self.0.ui_tree(true).await?)
    }

    async fn choose_tap(&self, intent: &str, controls: &[String]) -> TapDecision {
        match self
            .0
            .choose_tap(intent.to_owned(), controls.to_vec())
            .await
        {
            FfiTapDecision::Choose { index } => TapDecision::Choose(index),
            FfiTapDecision::Ask => TapDecision::Ask,
            FfiTapDecision::Wait => TapDecision::Wait,
            FfiTapDecision::Plan => TapDecision::Plan,
            FfiTapDecision::Disabled => TapDecision::Disabled,
            FfiTapDecision::Unavailable => TapDecision::Unavailable,
            FfiTapDecision::RateLimited => TapDecision::RateLimited,
        }
    }

    async fn accessibility_hit(&self, at: Point) -> DeviceResult<Option<UiElement>> {
        let _span = trace::span("hit_testing");
        self.0
            .accessibility_hit(at.into())
            .await?
            .map(|node| ui_tree_from_nodes(vec![node]))
            .transpose()
    }

    async fn installed_apps(&self) -> DeviceResult<Vec<AppInfo>> {
        Ok(self
            .0
            .installed_apps()
            .await?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    async fn running_apps(&self) -> DeviceResult<Vec<String>> {
        Ok(self.0.running_apps().await?)
    }

    async fn foreground_app(&self) -> DeviceResult<Option<AppInfo>> {
        Ok(self.0.foreground_app().await?.map(Into::into))
    }

    async fn launch_app(
        &self,
        bundle_id: &str,
        options: &AppLaunchOptions,
    ) -> DeviceResult<Option<i32>> {
        Ok(self
            .0
            .launch_app(bundle_id.to_owned(), options.into())
            .await?)
    }

    async fn terminate_app(&self, bundle_id: &str) -> DeviceResult<()> {
        Ok(self.0.terminate_app(bundle_id.to_owned()).await?)
    }

    async fn install_app(&self, path: &Path) -> DeviceResult<()> {
        Ok(self.0.install_app(path_string(path)).await?)
    }

    async fn uninstall_app(&self, bundle_id: &str) -> DeviceResult<()> {
        Ok(self.0.uninstall_app(bundle_id.to_owned()).await?)
    }

    async fn clear_app_data(&self, bundle_id: &str) -> DeviceResult<()> {
        Ok(self.0.clear_app_data(bundle_id.to_owned()).await?)
    }

    async fn open_url(&self, url: &str) -> DeviceResult<()> {
        Ok(self.0.open_url(url.to_owned()).await?)
    }

    async fn download_app_data(&self, bundle_id: &str, directory: &Path) -> DeviceResult<PathBuf> {
        Ok(PathBuf::from(
            self.0
                .download_app_data(bundle_id.to_owned(), path_string(directory))
                .await?,
        ))
    }

    async fn diagnostic_reports(&self) -> DeviceResult<Vec<DiagnosticReport>> {
        Ok(self
            .0
            .diagnostic_reports()
            .await?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    async fn read_diagnostic_report(&self, id: &str) -> DeviceResult<Vec<u8>> {
        Ok(self.0.read_diagnostic_report(id.to_owned()).await?)
    }

    async fn recent_logs(
        &self,
        filter: &LogFilter,
        interval: Duration,
        limit: u32,
    ) -> DeviceResult<Vec<LogEntry>> {
        Ok(self
            .0
            .recent_logs(filter.into(), interval, limit)
            .await?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    async fn settings(&self) -> DeviceResult<DeviceSettingsState> {
        Ok(self.0.settings().await?.into())
    }

    async fn settings_support(&self) -> DeviceSettingsSupport {
        self.0.settings_support().await.into()
    }

    async fn apply_setting(&self, setting: DeviceSetting) -> DeviceResult<()> {
        Ok(self.0.apply_setting(setting.into()).await?)
    }

    async fn set_simulated_location(&self, location: Option<GeoLocation>) -> DeviceResult<()> {
        Ok(self
            .0
            .set_simulated_location(location.map(Into::into))
            .await?)
    }

    async fn play_route(&self, route: &[GeoLocation], speed: f64) -> DeviceResult<()> {
        Ok(self
            .0
            .play_route(route.iter().copied().map(Into::into).collect(), speed)
            .await?)
    }

    async fn send_push_notification(&self, payload: &[u8], bundle_id: &str) -> DeviceResult<()> {
        Ok(self
            .0
            .send_push_notification(payload.to_vec(), bundle_id.to_owned())
            .await?)
    }

    async fn change_permission(
        &self,
        change: PermissionChange,
        service: PrivacyService,
        bundle_id: Option<&str>,
    ) -> DeviceResult<()> {
        Ok(self
            .0
            .change_permission(
                change.as_str().to_owned(),
                service.as_str().to_owned(),
                bundle_id.map(str::to_owned),
            )
            .await?)
    }

    async fn set_status_bar_override(
        &self,
        status_bar: Option<&StatusBarOverride>,
    ) -> DeviceResult<()> {
        Ok(self
            .0
            .set_status_bar_override(status_bar.map(Into::into))
            .await?)
    }

    async fn reset_keychain(&self) -> DeviceResult<()> {
        Ok(self.0.reset_keychain().await?)
    }

    async fn list_app_permissions(
        &self,
        bundle_id: Option<&str>,
    ) -> DeviceResult<serde_json::Value> {
        let encoded = self
            .0
            .list_app_permissions(bundle_id.map(str::to_owned))
            .await?;
        serde_json::from_str(&encoded)
            .map_err(|error| DeviceError::OperationFailed(error.to_string()))
    }

    async fn set_ca_debug(&self, option: &str, enabled: bool) -> DeviceResult<()> {
        Ok(self.0.set_ca_debug(option.into(), enabled).await?)
    }

    async fn simulate_memory_warning(&self) -> DeviceResult<()> {
        Ok(self.0.simulate_memory_warning().await?)
    }

    async fn device_utility(&self, request: &DeviceUtility) -> DeviceResult<String> {
        Ok(self.0.device_utility(request.into()).await?)
    }

    async fn send_emulator_event(&self, event: &EmulatorEvent) -> DeviceResult<()> {
        Ok(self.0.send_emulator_event(event.into()).await?)
    }

    async fn add_media(&self, paths: &[String]) -> DeviceResult<()> {
        Ok(self.0.add_media(paths.to_vec()).await?)
    }

    async fn paste_text(&self, text: &str, insert: bool) -> DeviceResult<()> {
        Ok(self.0.paste_text(text.into(), insert).await?)
    }

    fn clipboard_unavailable(&self) -> Option<String> {
        self.0.clipboard_unavailable()
    }

    async fn clipboard_text(&self) -> DeviceResult<String> {
        Ok(self.0.clipboard_text().await?)
    }

    async fn set_clipboard_text(&self, text: &str) -> DeviceResult<()> {
        Ok(self.0.set_clipboard_text(text.into()).await?)
    }

    async fn copy_selection(&self, cut: bool) -> DeviceResult<Option<String>> {
        Ok(self.0.copy_selection(cut).await?)
    }

    async fn pasteboard_text(&self) -> DeviceResult<Option<String>> {
        Ok(self.0.pasteboard_text().await?)
    }

    async fn list_emulator_snapshots(
        &self,
    ) -> DeviceResult<Vec<tether_core::snapshot::EmulatorSnapshot>> {
        Ok(self
            .0
            .list_emulator_snapshots()
            .await?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    async fn save_emulator_snapshot(
        &self,
        name: &str,
    ) -> DeviceResult<tether_core::snapshot::EmulatorSnapshot> {
        Ok(self.0.save_emulator_snapshot(name.into()).await?.into())
    }

    async fn load_emulator_snapshot(&self, name: &str) -> DeviceResult<()> {
        Ok(self.0.load_emulator_snapshot(name.into()).await?)
    }

    async fn delete_emulator_snapshot(&self, name: &str) -> DeviceResult<()> {
        Ok(self.0.delete_emulator_snapshot(name.into()).await?)
    }

    async fn get_camera_feed(&self) -> DeviceResult<CameraFeedReport> {
        Ok(self.0.get_camera_feed().await?.into())
    }

    async fn set_camera_mirror(&self, mirror: &str) -> DeviceResult<()> {
        Ok(self.0.set_camera_mirror(mirror.into()).await?)
    }

    async fn list_cameras(&self) -> DeviceResult<Vec<MacCamera>> {
        Ok(self
            .0
            .list_cameras()
            .await?
            .into_iter()
            .map(|camera| MacCamera {
                id: camera.id,
                name: camera.name,
            })
            .collect())
    }

    async fn set_camera_feed(
        &self,
        source: Option<&CameraSource>,
    ) -> DeviceResult<CameraFeedReport> {
        Ok(self.0.set_camera_feed(source.map(Into::into)).await?.into())
    }

    async fn launch_app_with_camera(
        &self,
        bundle_id: &str,
        options: &AppLaunchOptions,
    ) -> DeviceResult<Option<i32>> {
        Ok(self
            .0
            .launch_app_with_camera(bundle_id.to_owned(), options.into())
            .await?)
    }

    async fn user_defaults(
        &self,
        bundle_id: &str,
        domain: Option<&str>,
    ) -> DeviceResult<Vec<DomainContents>> {
        self.0
            .user_defaults(bundle_id.to_owned(), domain.map(str::to_owned))
            .await?
            .into_iter()
            .map(|contents| {
                DomainContents::try_from(contents).map_err(DeviceError::OperationFailed)
            })
            .collect()
    }

    async fn set_user_default(
        &self,
        bundle_id: &str,
        domain: Option<&str>,
        key: &str,
        value: &serde_json::Value,
    ) -> DeviceResult<()> {
        Ok(self
            .0
            .set_user_default(
                bundle_id.to_owned(),
                domain.map(str::to_owned),
                key.to_owned(),
                value.to_string(),
            )
            .await?)
    }

    async fn remove_user_default(
        &self,
        bundle_id: &str,
        domain: Option<&str>,
        key: &str,
    ) -> DeviceResult<bool> {
        Ok(self
            .0
            .remove_user_default(
                bundle_id.to_owned(),
                domain.map(str::to_owned),
                key.to_owned(),
            )
            .await?)
    }

    async fn locale(&self) -> DeviceResult<DeviceLocale> {
        Ok(self.0.locale().await?.into())
    }

    async fn set_locale(&self, locale: &DeviceLocale) -> DeviceResult<LocaleChange> {
        Ok(self.0.set_locale(locale.into()).await?.into())
    }

    async fn list_app_files(
        &self,
        bundle_id: &str,
        container: &AppContainer,
        path: &str,
    ) -> DeviceResult<Vec<AppFileEntry>> {
        Ok(self
            .0
            .list_app_files(bundle_id.to_owned(), group_of(container), path.to_owned())
            .await?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    async fn app_file_info(
        &self,
        bundle_id: &str,
        container: &AppContainer,
        path: &str,
    ) -> DeviceResult<Option<AppFileEntry>> {
        Ok(self
            .0
            .app_file_info(bundle_id.to_owned(), group_of(container), path.to_owned())
            .await?
            .map(Into::into))
    }

    async fn pull_app_file(
        &self,
        bundle_id: &str,
        container: &AppContainer,
        path: &str,
        destination: &Path,
        limit: Option<u64>,
    ) -> DeviceResult<u64> {
        Ok(self
            .0
            .pull_app_file(
                bundle_id.to_owned(),
                group_of(container),
                path.to_owned(),
                path_string(destination),
                limit,
            )
            .await?)
    }

    async fn push_app_file(
        &self,
        bundle_id: &str,
        container: &AppContainer,
        path: &str,
        source: &Path,
    ) -> DeviceResult<()> {
        Ok(self
            .0
            .push_app_file(
                bundle_id.to_owned(),
                group_of(container),
                path.to_owned(),
                path_string(source),
            )
            .await?)
    }
}

// MARK: People

/// An MCP client. `id` identifies the connection.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAgentClient {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
}

impl From<AgentClient> for FfiAgentClient {
    fn from(c: AgentClient) -> Self {
        Self {
            id: c.id,
            name: c.name,
            version: c.version,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiApprovalRequest {
    pub id: String,
    pub client: FfiAgentClient,
    pub tool: String,
    pub title: String,
    pub detail: Option<String>,
    pub device_id: Option<String>,
    pub erases_data: bool,
    pub asked_every_time: bool,
    pub action_key: String,
    pub can_stop_asking: bool,
}

impl From<ApprovalRequest> for FfiApprovalRequest {
    fn from(r: ApprovalRequest) -> Self {
        Self {
            id: r.id,
            client: r.client.into(),
            tool: r.tool,
            title: r.title,
            detail: r.detail,
            device_id: r.device_id,
            erases_data: r.erases_data,
            asked_every_time: r.asked_every_time,
            action_key: r.action_key,
            can_stop_asking: r.can_stop_asking,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApprovalDecision {
    AllowOnce,
    AllowForSession,
    AllowAlways,
    Deny,
    AllowedEarlier,
    AllowedWithoutAsking,
    /// Nobody is there to ask (a standalone daemon with no terminal): the server asks the
    /// caller's terminal if it has one, and otherwise fails the call without saying anyone
    /// declined.
    NobodyToAsk,
}

/// Asks the user to approve a call. Cancelling the task withdraws the question.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiApprovalHost: Send + Sync {
    async fn decide(&self, request: FfiApprovalRequest) -> FfiApprovalDecision;
}

pub struct ApprovalAdapter(pub Arc<dyn FfiApprovalHost>);

#[async_trait]
impl ApprovalProvider for ApprovalAdapter {
    async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision {
        match self.0.decide(request.into()).await {
            FfiApprovalDecision::AllowOnce => ApprovalDecision::AllowOnce,
            FfiApprovalDecision::AllowForSession => ApprovalDecision::AllowForSession,
            FfiApprovalDecision::AllowAlways => ApprovalDecision::AllowAlways,
            FfiApprovalDecision::Deny => ApprovalDecision::Deny,
            FfiApprovalDecision::AllowedEarlier => ApprovalDecision::AllowedEarlier,
            FfiApprovalDecision::AllowedWithoutAsking => ApprovalDecision::AllowedWithoutAsking,
            FfiApprovalDecision::NobodyToAsk => ApprovalDecision::NobodyToAsk,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiHandoffReason {
    AgentRequest,
    DeviceLocked,
    Authentication,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHandoffRequest {
    pub id: String,
    pub client: Option<FfiAgentClient>,
    pub device_id: Option<String>,
    pub reason: FfiHandoffReason,
    pub message: String,
    pub created_at: SystemTime,
}

impl From<HandoffRequest> for FfiHandoffRequest {
    fn from(r: HandoffRequest) -> Self {
        Self {
            id: r.id,
            client: r.client.map(Into::into),
            device_id: r.device_id,
            reason: match r.reason {
                HandoffReason::AgentRequest => FfiHandoffReason::AgentRequest,
                HandoffReason::DeviceLocked => FfiHandoffReason::DeviceLocked,
                HandoffReason::Authentication => FfiHandoffReason::Authentication,
            },
            message: r.message,
            created_at: r.created_at,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiHandoffOutcome {
    Done,
    Declined,
    Cancelled,
    /// Nobody is there to take over; the server tries the caller's terminal next.
    NobodyThere,
}

/// Asks the user to take over. Cancelling the task withdraws the request.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiHandoffHost: Send + Sync {
    async fn request_user(&self, request: FfiHandoffRequest) -> FfiHandoffOutcome;
}

pub struct HandoffAdapter(pub Arc<dyn FfiHandoffHost>);

#[async_trait]
impl HandoffProvider for HandoffAdapter {
    async fn request_user(&self, request: HandoffRequest) -> HandoffOutcome {
        match self.0.request_user(request.into()).await {
            FfiHandoffOutcome::Done => HandoffOutcome::Done,
            FfiHandoffOutcome::Declined => HandoffOutcome::Declined,
            FfiHandoffOutcome::Cancelled => HandoffOutcome::Cancelled,
            FfiHandoffOutcome::NobodyThere => HandoffOutcome::NobodyThere,
        }
    }
}

// MARK: Unlocking a real iPhone or iPad

/// Whether this Mac's Keychain keeps a device's passcode, and how it opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSavedPasscode {
    None,
    /// Opened only by a fingerprint at this Mac.
    TouchId,
    WithoutTouchId,
    /// The Keychain cannot be read now.
    Unavailable,
}

impl From<FfiSavedPasscode> for SavedPasscode {
    fn from(saved: FfiSavedPasscode) -> Self {
        match saved {
            FfiSavedPasscode::None => Self::None,
            FfiSavedPasscode::TouchId => Self::TouchId,
            FfiSavedPasscode::WithoutTouchId => Self::WithoutTouchId,
            FfiSavedPasscode::Unavailable => Self::Unavailable,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiUnlockStatus {
    /// This host can type on this device's lock screen now.
    pub can_unlock: bool,
    /// `None`: cannot tell.
    pub locked: Option<bool>,
    pub saved: FfiSavedPasscode,
    pub touch_id_available: bool,
    /// Settings ▸ Automation lets agents use a passcode saved without Touch ID.
    pub allowed_for_agents: bool,
    /// Not locked, but shows a prompt for its passcode.
    pub asks_for_passcode: bool,
}

impl From<FfiUnlockStatus> for UnlockStatus {
    fn from(status: FfiUnlockStatus) -> Self {
        Self {
            can_unlock: status.can_unlock,
            locked: status.locked,
            saved: status.saved.into(),
            touch_id_available: status.touch_id_available,
            allowed_for_agents: status.allowed_for_agents,
            asks_for_passcode: status.asks_for_passcode,
        }
    }
}

/// Whether to save a passcode once it unlocked the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRememberPasscode {
    No,
    TouchId,
    WithoutTouchId,
}

impl From<RememberPasscode> for FfiRememberPasscode {
    fn from(remember: RememberPasscode) -> Self {
        match remember {
            RememberPasscode::No => Self::No,
            RememberPasscode::TouchId => Self::TouchId,
            RememberPasscode::WithoutTouchId => Self::WithoutTouchId,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiUnlockOutcome {
    Done,
    /// Unlocked, but the passcode could not be saved.
    DoneNotSaved,
    StillLocked,
    /// The Touch ID prompt was dismissed.
    Cancelled,
    /// A sentence for the person, never the passcode.
    Failed {
        message: String,
    },
}

impl From<FfiUnlockOutcome> for UnlockOutcome {
    fn from(outcome: FfiUnlockOutcome) -> Self {
        match outcome {
            FfiUnlockOutcome::Done => Self::Done,
            FfiUnlockOutcome::DoneNotSaved => Self::DoneNotSaved,
            FfiUnlockOutcome::StillLocked => Self::StillLocked,
            FfiUnlockOutcome::Cancelled => Self::Cancelled,
            FfiUnlockOutcome::Failed { message } => Self::Failed(message),
        }
    }
}

/// Unlocks a real iPhone or iPad. Every code is sent once, and a saved one never leaves the host.
/// Cancelling the task withdraws the Touch ID prompt.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiUnlockHost: Send + Sync {
    async fn unlock_status(&self, device_id: String) -> FfiUnlockStatus;
    /// A passcode behind Touch ID shows the prompt at this Mac, which names `client`.
    ///
    /// `allow_without_touch_id`: the person agreed to one that needs no fingerprint. Without it
    /// such a copy is refused, whatever `unlock_status` said before: check it where the copy is
    /// loaded.
    async fn use_saved_passcode(
        &self,
        device_id: String,
        client: FfiAgentClient,
        allow_without_touch_id: bool,
    ) -> FfiUnlockOutcome;
    /// `passcode` is 1 to 128 characters of a US keyboard. It is saved as `remember` says once the device is unlocked.
    /// Never log it, and never put it in an outcome's message.
    async fn enter_passcode(
        &self,
        device_id: String,
        passcode: String,
        remember: FfiRememberPasscode,
    ) -> FfiUnlockOutcome;
    /// `Done` also when nothing was saved.
    async fn forget_passcode(&self, device_id: String) -> FfiUnlockOutcome;
}

pub struct UnlockAdapter(pub Arc<dyn FfiUnlockHost>);

#[async_trait]
impl UnlockProvider for UnlockAdapter {
    async fn unlock_status(&self, device_id: &str) -> UnlockStatus {
        self.0.unlock_status(device_id.to_owned()).await.into()
    }

    async fn use_saved_passcode(
        &self,
        device_id: &str,
        client: AgentClient,
        allow_without_touch_id: bool,
    ) -> UnlockOutcome {
        self.0
            .use_saved_passcode(device_id.to_owned(), client.into(), allow_without_touch_id)
            .await
            .into()
    }

    async fn enter_passcode(
        &self,
        device_id: &str,
        passcode: Passcode,
        remember: RememberPasscode,
    ) -> UnlockOutcome {
        self.0
            .enter_passcode(
                device_id.to_owned(),
                passcode.reveal().to_owned(),
                remember.into(),
            )
            .await
            .into()
    }

    async fn forget_passcode(&self, device_id: &str) -> UnlockOutcome {
        self.0.forget_passcode(device_id.to_owned()).await.into()
    }
}

// MARK: Rolling frame buffer

#[derive(uniffi::Record)]
pub struct FfiBufferResult {
    pub json: String,
    pub jpeg: Option<Vec<u8>>,
}

#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiRollingBufferHost: Send + Sync {
    async fn buffer(
        &self,
        device_id: String,
        action: String,
        arguments: String,
    ) -> Result<FfiBufferResult, FfiHostError>;
}

pub struct RollingBufferAdapter(pub Arc<dyn FfiRollingBufferHost>);

#[async_trait]
impl RollingBufferHost for RollingBufferAdapter {
    async fn buffer(&self, device_id: &str, call: &BufferCall) -> Result<BufferResult, String> {
        self.0
            .buffer(
                device_id.into(),
                call.tool.name().into(),
                serde_json::to_string(&call.arguments).map_err(|e| e.to_string())?,
            )
            .await
            .map(|result| BufferResult {
                json: result.json,
                jpeg: result.jpeg,
            })
            .map_err(|e| e.to_string())
    }
}

// MARK: Recording

#[derive(uniffi::Record)]
pub struct FfiRecordingResult {
    pub path: String,
    pub index_path: Option<String>,
}

/// The app's recording service, addressed by device id.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiRecordingHost: Send + Sync {
    /// With no `path` the service picks a file in its default folder.
    async fn start_recording(
        &self,
        device_id: String,
        path: Option<String>,
        write_index: bool,
    ) -> Result<FfiRecording, FfiHostError>;
    /// Finishes the movie and returns its path.
    async fn stop_recording(&self, device_id: String) -> Result<FfiRecordingResult, FfiHostError>;
    async fn recording_status(&self, device_id: String) -> bool;
}

pub struct RecordingAdapter(pub Arc<dyn FfiRecordingHost>);

#[async_trait]
impl RecordingService for RecordingAdapter {
    async fn start_recording(
        &self,
        device_id: &str,
        path: Option<PathBuf>,
    ) -> Result<Recording, String> {
        self.start_recording_with_index(device_id, path, false)
            .await
    }

    async fn start_recording_with_index(
        &self,
        device_id: &str,
        path: Option<PathBuf>,
        write_index: bool,
    ) -> Result<Recording, String> {
        self.0
            .start_recording(
                device_id.to_owned(),
                path.as_deref().map(path_string),
                write_index,
            )
            .await
            .map(Into::into)
            .map_err(|e| e.to_string())
    }

    async fn stop_recording(&self, device_id: &str) -> Result<PathBuf, String> {
        self.stop_recording_with_index(device_id)
            .await
            .map(|(path, _)| path)
    }

    async fn stop_recording_with_index(
        &self,
        device_id: &str,
    ) -> Result<(PathBuf, Option<PathBuf>), String> {
        self.0
            .stop_recording(device_id.to_owned())
            .await
            .map(|result| (result.path.into(), result.index_path.map(PathBuf::from)))
            .map_err(|e| e.to_string())
    }

    async fn recording_status(&self, device_id: &str) -> Result<bool, String> {
        Ok(self.0.recording_status(device_id.to_owned()).await)
    }
}

// MARK: Observer

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiServerStatus {
    Stopped,
    Running { client_count: u32 },
    Failed { message: String },
}

impl From<ServerStatus> for FfiServerStatus {
    fn from(s: ServerStatus) -> Self {
        match s {
            ServerStatus::Stopped => Self::Stopped,
            ServerStatus::Running { client_count } => Self::Running { client_count },
            ServerStatus::Failed(message) => Self::Failed { message },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiActivityOutcome {
    Running,
    Succeeded,
    Failed { message: String },
    Denied,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiActivity {
    pub id: String,
    pub client: FfiAgentClient,
    pub tool: String,
    pub summary: String,
    pub device_id: Option<String>,
    pub started_at: SystemTime,
    pub finished_at: Option<SystemTime>,
    pub outcome: FfiActivityOutcome,
}

impl From<AgentActivity> for FfiActivity {
    fn from(a: AgentActivity) -> Self {
        Self {
            id: a.id,
            client: a.client.into(),
            tool: a.tool,
            summary: a.summary,
            device_id: a.device_id,
            started_at: a.started_at,
            finished_at: a.finished_at,
            outcome: match a.outcome {
                ActivityOutcome::Running => FfiActivityOutcome::Running,
                ActivityOutcome::Succeeded => FfiActivityOutcome::Succeeded,
                ActivityOutcome::Failed(message) => FfiActivityOutcome::Failed { message },
                ActivityOutcome::Denied => FfiActivityOutcome::Denied,
            },
        }
    }
}

/// Told about every status change and activity, in order, from the server's threads. Must
/// return quickly.
#[uniffi::export(with_foreign)]
pub trait FfiServerObserver: Send + Sync {
    fn status_changed(&self, status: FfiServerStatus);
    fn activity(&self, activity: FfiActivity);
}

pub struct ObserverAdapter(pub Arc<dyn FfiServerObserver>);

impl ServerObserver for ObserverAdapter {
    fn status_changed(&self, status: ServerStatus) {
        self.0.status_changed(status.into());
    }

    fn activity(&self, activity: host::AgentActivity) {
        self.0.activity(activity.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_simulator_catalog_crosses_with_its_platforms_and_runtimes() {
        let catalog: SimulatorCatalog = FfiSimulatorCatalog {
            models: vec![FfiSimulatorModel {
                id: "com.apple.CoreSimulator.SimDeviceType.iPad-A16".into(),
                name: "iPad (A16)".into(),
                platform: FfiDevicePlatform::IpadOs,
                hardware: None,
                runtime_ids: vec!["com.apple.CoreSimulator.SimRuntime.iOS-27-0".into()],
            }],
            runtimes: vec![FfiSimulatorRuntime {
                id: "com.apple.CoreSimulator.SimRuntime.iOS-27-0".into(),
                name: "iOS 27.0".into(),
                platform: FfiDevicePlatform::Ios,
                version: "27.0".into(),
            }],
            unavailable: Vec::new(),
        }
        .into();
        assert_eq!(catalog.models[0].platform, DevicePlatform::IpadOs);
        assert_eq!(catalog.models[0].name, "iPad (A16)");
        assert_eq!(catalog.runtimes[0].platform, DevicePlatform::Ios);
        assert_eq!(catalog.runtimes[0].version, "27.0");
        assert_eq!(
            catalog.models[0].runtime_ids,
            [catalog.runtimes[0].id.clone()]
        );
    }

    #[test]
    fn android_profiles_cross_with_their_hardware_and_a_missing_image_with_its_reason() {
        let catalog: SimulatorCatalog = FfiSimulatorCatalog {
            models: vec![FfiSimulatorModel {
                id: "pixel-9".into(),
                name: "Pixel 9".into(),
                platform: FfiDevicePlatform::Android,
                hardware: Some("1080 × 2424, 420 dpi".into()),
                runtime_ids: vec!["system-images/android-36/google_apis/arm64-v8a/".into()],
            }],
            runtimes: vec![FfiSimulatorRuntime {
                id: "system-images/android-36/google_apis/arm64-v8a/".into(),
                name: "Android 16 (API 36) · Google APIs".into(),
                platform: FfiDevicePlatform::Android,
                version: "16".into(),
            }],
            unavailable: vec![FfiUnavailablePlatform {
                platform: FfiDevicePlatform::Android,
                reason: "No image.".into(),
            }],
        }
        .into();
        assert_eq!(catalog.models[0].platform, DevicePlatform::Android);
        assert_eq!(
            catalog.models[0].hardware.as_deref(),
            Some("1080 × 2424, 420 dpi")
        );
        assert_eq!(catalog.runtimes[0].platform, DevicePlatform::Android);
        assert_eq!(
            catalog.unavailable,
            [UnavailablePlatform {
                platform: DevicePlatform::Android,
                reason: "No image.".into()
            }]
        );
    }
}
