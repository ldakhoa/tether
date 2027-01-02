use std::io;
use std::sync::Arc;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, timeout, timeout_at};
use tokio_util::sync::CancellationToken;

use crate::capacity::{MAX_START_SECONDS, REASONS_ARGUMENT, START_SECONDS};

pub mod build;
pub mod guest;
pub mod local;
pub mod restart;
pub mod services;
#[cfg(test)]
mod tests;

pub const MAX_REQUEST: usize = 64 * 1024;
pub const MAX_REPLY: usize = 12 * 1024 * 1024;
pub const IDLE: Duration = Duration::from_secs(300);
/// The shortest and longest idle limit a hub may ask for (its `lease-idle` setting).
pub const MIN_IDLE: Duration = Duration::from_secs(30);
pub const MAX_IDLE: Duration = Duration::from_secs(3600);
/// Exact public refusal from DeviceSessions. Keep other host errors private.
pub const START_STORAGE_FAILURE: &str =
    "The Mac could not record this start. Check Fleet storage before retrying.";
/// The Mac's answer to a start with a service tier its owner does not allow (`tether serve
/// --service-tiers`). It starts with the reason a program can match, and nothing was started or
/// stopped.
pub const SERVICE_TIER_UNAVAILABLE: &str = "service_tier_unavailable: This Mac does not accept the requested service tier. Nothing was started.";
/// The part of it the Mac's own device code says (`SimulatorServicePolicy.refusal` in Swift).
pub const SERVICE_TIER_REFUSAL: &str = "This Mac does not accept the requested service tier.";
/// The Mac's answer to a live view when its owner turned them off (`tether serve --watching off`).
pub const WATCHING_OFF: &str = "Live views are turned off on this Mac.";
/// The answer of the hub and of the Mac to a live view or a recording of a device whose holder
/// asked that nothing of it is kept (`retention: none`).
pub const NOTHING_KEPT: &str = "This device was booked with retention none, so nothing of it is recorded, shared or stored. Nothing was kept.";
/// The Mac's answer to `install_app` when nobody there could approve the install. The fleet client
/// matches it to say which option or setting on the Mac allows installs.
pub const INSTALL_NEEDS_APPROVAL: &str = "Nobody at the Mac could approve the install.";
/// The same from a machine nobody sits at, a worker whose operator says in advance what agents
/// may do. The fleet client passes it on as it is.
pub const INSTALL_NOT_ALLOWED: &str = "This machine does not allow installs, so nothing was installed. Nobody is there to ask: its operator allows them with `install_app` in `limits.approve` of the workers file.";
/// The Mac's answer to `install_app` when the person there declined it, or the hold ended.
pub const INSTALL_DECLINED: &str = "The Mac denied the install or the hold ended.";
/// The Mac's answer to a step that would fill its disk below what it keeps free (`tether serve
/// --free-disk`). Its own tools also say how much is free, which stays on the Mac.
pub const INSUFFICIENT_DISK: &str = "insufficient_disk: This Mac has less free disk space than it keeps free. Nothing was changed. Free some space on it, or use another Mac.";

/// Whether the Mac refused a step because its disk is too full. Only the reason at the front
/// counts (`DiskFloor.reason` in Swift).
pub fn disk_is_short(message: &str) -> bool {
    message.starts_with("insufficient_disk: ")
}

/// The Mac's answer to a command it stopped at its owner's time limit (`tether serve
/// --command-timeout`).
pub const COMMAND_STOPPED: &str = "The Mac stopped this command at its time limit. It may have taken effect: look at the device first.";

/// The hub's answers to `install_app` when it sent no build to the Mac.
pub const INSTALL_NOT_SENT: &[&str] = &[
    "No Fleet builds are supported on this platform.",
    "Use only a positive buildId from list_builds.",
    "Choose an existing build whose review is not Done.",
    "No such build.",
    "Choose a build matching this virtual device.",
    "Choose a build no larger than 500 MiB.",
    "Cannot check the build digest.",
    "The build library is unavailable.",
    "The hub is busy. Try again later.",
    "The build file is unavailable.",
    "The build file has changed.",
];

/// What the hub and the Mac both answer to a build made for the other kind of device. The hub
/// says it before it sends anything, and the Mac checks again before it asks for approval.
pub const BUILD_FOR_DEVICES: &str =
    "This build is for real devices, and this is a simulator or emulator. Nothing was installed.";
pub const BUILD_FOR_SIMULATORS: &str =
    "This build is for simulators, and this is a real device. Nothing was installed.";
pub const BUILD_FOR_OTHER_PLATFORM: &str =
    "This build is for another platform than this phone's. Nothing was installed.";
/// The hub's answer to a build or an uninstall for a lab phone of a Mac from before them.
pub const LAB_BUILDS_UNSUPPORTED: &str = "The Mac's Tether is too old to install apps on lab phones. Update Tether on the Mac. Nothing was sent to it.";
/// The Mac's answers to a build that this phone does not take. The first three come from the
/// app's own provisioning profile, and name nothing in it.
pub const PROFILE_EXPIRED: &str =
    "The build's provisioning profile has expired. Sign the app again. Nothing was installed.";
pub const PROFILE_WITHOUT_PHONE: &str = "The build's provisioning profile does not contain this phone. Add the phone to the profile and sign the app again. Nothing was installed.";
pub const PROFILE_UNREADABLE: &str =
    "The build's provisioning profile cannot be read. Nothing was installed.";
/// The Mac's answer to a build for a lab phone whose app ID it cannot read itself.
pub const BUILD_UNREADABLE: &str =
    "The Mac cannot read this build's app ID. Nothing was installed.";
pub const APP_KEPT_ON_PHONE: &str =
    "This app belongs to the phone, so a hold does not replace or remove it. Nothing was changed.";
/// How the hub's refusal of a build begins that this device cannot run: the ABIs of an APK, and
/// the system version an app needs. What follows names the two values.
pub const ABI_REFUSED: &str = "This APK has native code for ";
pub const OS_REFUSED: &str = "This build needs iOS ";
/// The Mac's answers to clearing an app's data on a lab iPhone or iPad. iOS cannot clear one app,
/// so the Mac uninstalls it and installs the same build again.
pub const REINSTALL_NOT_POSSIBLE: &str = "iOS cannot clear one app's data, so Tether installs the app again, and the Mac has no copy of its build from this hold. Install it with install_app first. Nothing was changed.";
pub const REINSTALLED: &str = "Uninstalled the app and installed the same build again, because iOS cannot clear one app's data. The app is not running. Its Keychain items may still be there.";
pub const REINSTALL_FAILED: &str =
    "The app was uninstalled and could not be installed again. Install it with install_app.";
/// The Mac's answers to an uninstall on a lab phone, and to a clear there that uninstalls the app.
pub const UNINSTALL_NOT_INSTALLED: &str = "This app is not installed on the phone, came with its system, or its app list could not be read. Nothing was changed.";
pub const UNINSTALL_UNFINISHED: &str = "The Mac did not finish this in time: nobody approved it, or the uninstall still runs. Look at the phone before you go on.";
pub const APP_REMOVAL_NOBODY: &str = "Nobody at the Mac could be asked to approve this step, so it did not run. Someone has to answer each time an app or its data is removed: open Tether on the Mac, or run `tether serve` in a terminal someone watches.";

/// Whether a failed `install_app` is known to have installed nothing. Any other failure leaves
/// that open.
pub fn nothing_installed(sentence: &str) -> bool {
    matches!(
        sentence,
        BUILD_FOR_DEVICES
            | BUILD_FOR_SIMULATORS
            | BUILD_FOR_OTHER_PLATFORM
            | LAB_BUILDS_UNSUPPORTED
            | INSTALL_NEEDS_APPROVAL
            | INSTALL_NOT_ALLOWED
            | INSTALL_DECLINED
            | INSUFFICIENT_DISK
            | PROFILE_EXPIRED
            | PROFILE_WITHOUT_PHONE
            | PROFILE_UNREADABLE
            | BUILD_UNREADABLE
            | APP_KEPT_ON_PHONE
            | APP_CONTROL_HOLD_ENDED
            | build::TOO_MANY_BUILDS
    ) || INSTALL_NOT_SENT.contains(&sentence)
        || sentence.starts_with(ABI_REFUSED)
        || sentence.starts_with(OS_REFUSED)
}

/// What a Mac answers to a request it does not know, or that holds an argument it does not know.
pub const UNSUPPORTED: &str = "Unsupported device operation or arguments.";
/// What a Mac answers to an operation that a person declined or whose hold ended first.
pub const OPERATION_DENIED: &str = "The Mac denied this operation or the hold ended.";
/// What a Mac answers to arguments whose values it does not take.
pub const ARGUMENTS_REFUSED: &str = "Check the device tool's arguments.";
/// What a Mac answers to an operation that was cancelled.
pub const OPERATION_CANCELLED: &str = "Cancelled.";
/// What a Mac answers to the launch of an app that a simulator or an emulator does not have.
pub const LAUNCH_NOT_INSTALLED: &str = "This app is not installed on the device, so nothing was launched. Install it first, or check the app ID.";

/// The Mac's answers to `open_url` and `terminate_app` on a held device. Only these fixed
/// sentences leave the Mac.
pub const APP_CONTROL_DECLINED: &str =
    "The person at the Mac declined this step. Nothing was changed on the device.";
pub const APP_CONTROL_NOBODY: &str = "Nobody at the Mac could be asked to approve this step, so it did not run. On the Mac, run `tether serve` in a terminal someone watches, or start it with `--allow open_url`.";
/// The same from a machine nobody sits at.
pub const APP_CONTROL_NOT_ALLOWED: &str = "This machine does not allow this step, so it did not run. Nobody is there to ask: its operator allows steps by name, such as `open_url` or `terminate_app`, in `limits.approve` of the workers file.";
pub const APP_CONTROL_HOLD_ENDED: &str =
    "The hold ended before this step ran. Nothing was changed on the device.";
/// The Mac's answer to the first request after the held device stopped by itself, and the end of
/// the hold: whatever was asked for was not done, or it cannot be told whether it was. Nothing
/// is tried again.
pub const DEVICE_STOPPED: &str = "The device stopped by itself during the hold, so this step did not run or did not finish. The hold has ended. Take a device again before you go on.";
pub const APP_CONTROL_FILE_URL: &str = "A held device does not open a file: address, because it can name a file on the Mac. Use another address.";
pub const APP_CONTROL_NOT_INSTALLED: &str = "Only an app a person installed can be ended. This one is a system app, is not installed on the device, or its app list could not be read. Nothing was ended.";
/// What a client says when a Mac refuses a typing choice it does not know.
pub const TYPING_CHOICE_TOO_OLD: &str = "This Mac's Tether is too old to take a typing choice. Update it, or connect without one. Nothing was typed.";
/// How long the Mac waits for a person to approve a step before it answers, which is less than
/// the circuit's limit for a call, so the answer arrives and is not a timeout.
pub const APP_CONTROL_APPROVAL_LIMIT: Duration = Duration::from_secs(170);
/// Restart a held device with the library build this hold installed: restart it, install the
/// same bytes again, clear that app's data and launch it. A Mac takes it only when it lists
/// [`crate::protocol::FEATURE_RESTART_WITH_BUILD`]. The client names only `buildId`; the hub adds
/// the build's `bundle_id` and sends the build again, and the Mac checks that the bytes are those
/// this hold installed.
pub const RESTART_WITH_BUILD: &str = "restart_with_build";
/// The Mac's answer when this hold has no installation of that build to restart with.
pub const RESTART_NOT_INSTALLED: &str = "This hold has not installed that build. Install it with install_app first. Nothing was restarted.";
/// The Mac's answer when the bytes the hub sent are not those this hold installed.
pub const RESTART_OTHER_BYTES: &str = "The build differs from the one this hold installed. Install it again first. Nothing was restarted.";
/// The answer from a Mac whose Tether cannot restart with a build.
pub const RESTART_UNSUPPORTED: &str =
    "This Mac's Tether cannot restart with a build. Update Tether on the Mac.";
/// The Mac's answers to a restart that stopped before it touched the device.
pub const RESTART_NEEDS_APPROVAL: &str = "Restarting with the build needs approval on the Mac, and nobody there could give it. Have someone at the Mac approve it in Tether, or run tether serve in a terminal someone watches. Nothing was restarted.";
pub const RESTART_UNANSWERED: &str = "Nobody at the Mac answered the request to restart with the build in time. Nothing was restarted.";
pub const RESTART_DECLINED: &str =
    "The Mac declined the restart with the build, or the hold ended. Nothing was restarted.";
pub const RESTART_NO_TURN: &str = "The Mac would not start the device now: it may be cleaning up, at its load or agent device limit, or starting another device. Nothing was restarted.";
/// Save the held device as a new version (`name`, written `name@version`) that later bookings
/// start from, and end the hold. A Mac takes it only when it lists
/// [`crate::protocol::FEATURE_SAVE_BASELINE`]. The client names only `name`; the hub adds `save`,
/// its own id of the save, by which it finds the booking again when the pool reports the end
/// ([`crate::protocol::HostEventKind::BaselineSaveEnded`]). [`Reply::Done`] says that the save
/// began, and the hold is over with it.
pub const SAVE_BASELINE: &str = "save_baseline";
/// How every refusal of a save begins. After one, nothing was saved and the hold goes on.
pub const SAVE_REFUSED: &str = "baseline_save_refused: ";
pub const SAVE_NOT_OFFERED: &str = "baseline_save_refused: This Mac does not let a caller save the device it holds. Its owner can allow it with `save` in the workers file. Nothing was saved, and the hold goes on.";
pub const SAVE_POOL: &str = "baseline_save_refused: This token's pool does not allow saving devices. The hub's operator can add `baselines` to the pool's `allow`. Nothing was saved, and the hold goes on.";
pub const SAVE_NAME: &str = "baseline_save_refused: The Mac's workers file does not allow this name for a saved device. Nothing was saved, and the hold goes on.";
pub const SAVE_NAME_TAKEN: &str = "baseline_save_refused: This version exists already, and a version never changes. Use the next number. Nothing was saved, and the hold goes on.";
pub const SAVE_DEVICE_OFF: &str = "baseline_save_refused: The device is not running, or it is still starting. Start it first. Nothing was saved, and the hold goes on.";
pub const SAVE_COMMANDS: &str = "baseline_save_refused: Commands or adb ran in this device during the hold, and nothing can list what they changed. Use a device that had neither. Nothing was saved, and the hold goes on.";
pub const SAVE_NETWORK: &str = "baseline_save_refused: This device may be offline, or its web traffic goes to the machine of its holder. Bring it back online or end the egress first. Nothing was saved, and the hold goes on.";
pub const SAVE_LAUNCH_DEFAULTS: &str = "baseline_save_refused: The hub gave an app on this device its launch defaults, which may be stored in it. Use a device that got none. Nothing was saved, and the hold goes on.";
pub const SAVE_PASTEBOARD: &str = "baseline_save_refused: The Simulator app shares the Mac's clipboard with this device. Someone at the Mac has to turn off Edit > Automatically Sync Pasteboard. Nothing was saved, and the hold goes on.";
pub const SAVE_NOT_RECORDED: &str = "baseline_save_refused: The Mac could not record the save. Nothing was saved, and the hold goes on.";
/// What a Mac answers when the save began.
pub const SAVE_BEGAN: &str = "The save began, and the hold has ended.";
/// Remove an app from a held lab phone. Only for a Mac that lists
/// [`crate::lab::FEATURE_LAB_BUILDS`].
pub const UNINSTALL_APP: &str = "uninstall_app";
pub const SHARE: &str = "share_live";
pub const FRAME: &str = "watch_frame";
pub const ACTIVITY: &str = "watch_activity";
pub const PREPARE_NETWORK: &str = "prepare_flow_network";
pub const NETWORK_READY: &str = "network-ready";
pub const PREPARE_CAPTURE: &str = "prepare_flow_capture";
pub const CAPTURE_READY: &str = "capture-ready";
/// The network of a held device for a flow's `network` steps: without arguments the Mac checks that
/// it can cut the network and prove it, and that a simulator is online now; `offline` cuts it or
/// brings it back, and the answer comes after the device was read again. A Mac takes it only when
/// it lists [`crate::protocol::FEATURE_FLOW_NETWORK`]. Whatever a flow leaves behind ends with the
/// hold.
pub const FLOW_NETWORK: &str = "flow_network";
pub const NETWORK_CONTROL_READY: &str = "network-control-ready";
pub const NETWORK_OFFLINE: &str = "network-offline";
pub const NETWORK_ONLINE: &str = "network-online";
/// What a hub says for a Mac that does not list [`crate::protocol::FEATURE_FLOW_NETWORK`].
pub const NETWORK_TOO_OLD: &str =
    "This Mac is too old for the flow's network steps. Update Tether on the Mac. No steps ran.";
/// The Mac's answers to [`FLOW_NETWORK`].
pub const NETWORK_UNAVAILABLE: &str = "The Mac cannot take this device offline and prove it. An emulator needs an airplane mode that Tether can read and set, and a simulator needs the Tether Network filter with offline tests allowed on the Mac. A real phone keeps its network. No steps ran.";
pub const NETWORK_LED_HERE: &str = "This emulator's web traffic goes through the machine of whoever holds it, which airplane mode does not cut. Turn that off first (device egress off). No steps ran.";
pub const NETWORK_NOT_OFFLINE: &str =
    "The device did not confirm that it is offline, so the step failed.";
pub const NETWORK_NOT_ONLINE: &str = "The device did not confirm that it is online again. Its Mac brings it back when the hold ends.";
pub const NETWORK_INTERRUPTED: &str = "The device was online before the flow brought it back, so what the flow saw does not count as offline. It is online now.";
pub const VIDEO_START: &str = "start_flow_video";
pub const VIDEO_STOP: &str = "stop_flow_video";
pub const VIDEO_READ: &str = "read_flow_video";
pub const VIDEO_BYTES: u64 = 100 * 1024 * 1024;
pub const VIDEO_CHUNK: u64 = 2 * 1024 * 1024;

pub fn screenshot_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 57
        && bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        && bytes.ends_with(b"\0\0\0\0IEND\xaeB`\x82")
    {
        Some("image/png")
    } else if bytes.len() >= 12
        && bytes.starts_with(b"\xff\xd8\xff")
        && bytes.ends_with(b"\xff\xd9")
    {
        Some("image/jpeg")
    } else {
        None
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub tool: String,
    pub arguments: Map<String, Value>,
}

/// A reset names one bundle or package, with no prefix matching.
pub fn exact_app_id(app: &str) -> bool {
    app.len() <= 255
        && app.contains('.')
        && app.split('.').all(|segment| {
            segment
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
        })
}

/// An address with a scheme, of a length a device can take. The Mac parses it again with the
/// local tool's own rules.
fn link_with_scheme(url: &str) -> bool {
    let Some((scheme, _)) = url.split_once(':') else {
        return false;
    };
    url.len() <= 2048
        && !url.chars().any(char::is_control)
        && scheme
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|letter| letter.is_ascii_alphanumeric() || "+.-".contains(letter))
}

/// Whether `url` is a `file:` address, in any letter case. On a simulator it can name a file of
/// the Mac, so a held device never opens one.
pub fn is_file_url(url: &str) -> bool {
    url.split_once(':')
        .is_some_and(|(scheme, _)| scheme.trim().eq_ignore_ascii_case("file"))
}

// Fleet accepts app-scoped test settings only. Never expose the host
// environment or a subprocess environment through the remote launcher.
pub fn launch_variables(args: &Map<String, Value>) -> bool {
    let Some(env) = args.get("environment") else {
        return true;
    };
    args.get("terminate_running") == Some(&Value::Bool(true))
        && env.as_object().is_some_and(|fields| {
            (1..=32).contains(&fields.len())
                && fields.iter().all(|(name, value)| {
                    let suffix = name
                        .strip_prefix("APP_")
                        .or_else(|| name.strip_prefix("QA_"));
                    name.len() <= 64
                        && suffix.is_some_and(|s| {
                            !s.is_empty()
                                && s.bytes().all(|c| {
                                    c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_'
                                })
                        })
                        && match value {
                            Value::String(text) => text.len() <= 4096 && !text.contains('\0'),
                            Value::Number(_) | Value::Bool(_) => true,
                            _ => false,
                        }
                })
        })
}

/// Whether the launch settings of a restart with a build are what a launch takes. The restart
/// always starts the app anew, so no `terminate_running` comes with them.
fn restart_settings(args: &Map<String, Value>) -> bool {
    let mut launch = args.clone();
    launch.insert("terminate_running".into(), Value::Bool(true));
    args.get("arguments").is_none_or(Value::is_object) && launch_variables(&launch)
}

impl Request {
    /// Removes the flag a flow check carries for the hub alone, and answers a request that needs a
    /// Mac with app control (opening a link, ending an app, a place inside an element, a launch
    /// wait, or a flow that uses them) when `supported` is false. The answer is the sentence to
    /// show; the request never reaches the Mac.
    pub fn app_control_refusal(&mut self, supported: bool) -> Option<&'static str> {
        let flow = self.tool == "check_flow"
            && self.arguments.remove("appControl") == Some(Value::Bool(true));
        let needed = flow
            || matches!(self.tool.as_str(), "open_url" | "terminate_app")
            || (matches!(self.tool.as_str(), "tap" | "double_tap")
                && self.arguments.contains_key("at"))
            || (self.tool == "launch_app" && self.arguments.contains_key("wait_seconds"));
        if !needed || supported {
            return None;
        }
        Some(if flow {
            crate::protocol::APP_CONTROL_FLOW_REFUSED
        } else {
            crate::protocol::APP_CONTROL_STEP_REFUSED
        })
    }

    /// Removes the flag a flow check carries for the hub alone, and answers a request that needs a
    /// Mac with [`FLOW_NETWORK`] when `supported` is false. The request never reaches the Mac.
    pub fn network_refusal(&mut self, supported: bool) -> Option<&'static str> {
        let flow = self.tool == "check_flow"
            && self.arguments.remove("network") == Some(Value::Bool(true));
        (!supported && (flow || self.tool == FLOW_NETWORK)).then_some(NETWORK_TOO_OLD)
    }

    /// What a [`FLOW_NETWORK`] request asks for: a check, or the state the device should have.
    /// `None` for any other request and for arguments it does not know.
    pub fn flow_network(&self) -> Option<Option<bool>> {
        if self.tool != FLOW_NETWORK {
            return None;
        }
        match (self.arguments.len(), self.arguments.get("offline")) {
            (0, None) => Some(None),
            (1, Some(Value::Bool(offline))) => Some(Some(*offline)),
            _ => None,
        }
    }

    /// The answer to a step inside the device ([`guest`]) that never reaches the Mac: a tool a
    /// held device does not offer, or a step the Mac is too old for when `supported` is false.
    pub fn guest_refusal(&self, supported: bool) -> Option<&'static str> {
        guest::not_offered(&self.tool)
            .or_else(|| (!supported && guest::kind(&self.tool).is_some()).then_some(guest::TOO_OLD))
    }

    /// The hub resolves the library digest. Callers cannot nominate one.
    pub fn check_installation(build: i64, app: &str) -> Self {
        Self {
            tool: "check_flow".into(),
            arguments: Map::from_iter([
                ("buildId".into(), Value::from(build)),
                ("bundle_id".into(), Value::from(app)),
                ("requireInstalled".into(), Value::Bool(true)),
            ]),
        }
    }

    // Cold CoreSimulator bootstatus alone can take 300s. Bound the entire
    // boot, including startup, while the independent renewal loop runs.
    // `start` is what the Mac says its longest start takes.
    fn operation_limit(&self, start: u64) -> Duration {
        let start = start.clamp(START_SECONDS, MAX_START_SECONDS);
        Duration::from_secs(match self.tool.as_str() {
            "boot_device" => start,
            // The question to a person (up to 120 seconds), a restart (a cold boot alone can take
            // 300), an install of up to 120 seconds, a clear and a launch. The hub's transfer of
            // up to 120 seconds comes before it. With launch variables from the hub, a second
            // question of up to 120 seconds comes before the restart.
            RESTART_WITH_BUILD => {
                let question = if self.arguments.contains_key("environment") {
                    120
                } else {
                    0
                };
                630 + question + (start - START_SECONDS)
            }
            _ => 180,
        })
    }

    /// How long a hub waits for the Mac's answer, when a start there takes up to `start` seconds
    /// ([`crate::capacity::MacCapacity::longest_start`]).
    pub fn host_reply_limit(&self, start: u64) -> Duration {
        self.operation_limit(start) + Duration::from_secs(15)
    }

    /// How long a client waits for the hub's answer.
    pub fn boot_client_limit(&self, start: u64) -> Duration {
        self.host_reply_limit(start) + Duration::from_secs(25)
    }

    /// Whether the hub says that the client of this start knows the reasons that came with a
    /// Mac's limits.
    pub fn knows_limits(&self) -> bool {
        self.tool == "boot_device"
            && self.arguments.get(REASONS_ARGUMENT) == Some(&Value::Bool(true))
    }

    pub fn immediate_start(&self) -> bool {
        self.tool == "boot_device"
            && self.arguments.get("admission").and_then(Value::as_str) == Some("immediate")
            && (self.arguments.len() == 1 + usize::from(self.knows_limits())
                || self.service_tier().is_some())
    }

    pub fn service_tier(&self) -> Option<services::ServiceTier> {
        if self.tool != "boot_device"
            || self.arguments.len() != 2 + usize::from(self.knows_limits())
            || self.arguments.get("admission")?.as_str()? != "immediate"
        {
            return None;
        }
        services::ServiceTier::parse(self.arguments.get("serviceTier")?).ok()
    }

    pub fn build_id(&self) -> Option<i64> {
        let id = self
            .arguments
            .get("buildId")?
            .as_i64()
            .filter(|id| *id > 0)?;
        match self.tool.as_str() {
            "install_app" if self.arguments.len() == 1 => Some(id),
            // From a client only `buildId`; from the hub also the build's own app ID, and the
            // arguments and variables of its launch defaults.
            RESTART_WITH_BUILD
                if self.arguments.keys().all(|key| {
                    matches!(
                        key.as_str(),
                        "buildId" | "bundle_id" | "arguments" | "environment"
                    )
                }) && self
                    .arguments
                    .get("bundle_id")
                    .is_none_or(|app| app.as_str().is_some_and(exact_app_id))
                    && restart_settings(&self.arguments) =>
            {
                Some(id)
            }
            "launch_app"
                if !self.arguments.contains_key("bundle_id")
                    && self.arguments.keys().all(|key| {
                        matches!(
                            key.as_str(),
                            "buildId"
                                | "environment"
                                | "terminate_running"
                                | "arguments"
                                | "wait_seconds"
                        )
                    })
                    && self
                        .arguments
                        .get("terminate_running")
                        .is_none_or(Value::is_boolean)
                    && launch_variables(&self.arguments) =>
            {
                Some(id)
            }
            _ => None,
        }
    }

    pub fn operation(&self) -> Option<(&'static str, Map<String, Value>)> {
        let mut args = self.arguments.clone();
        let (name, fields): (&str, &[&str]) = match self.tool.as_str() {
            "boot_device" if self.immediate_start() => return Some(("boot_device", Map::new())),
            "boot_device" => ("boot_device", &[]),
            "shutdown_device" => ("shutdown_device", &[]),
            "query_ui_tree" if args.is_empty() => {
                args.insert("format".into(), json!("json"));
                args.insert("refs".into(), json!(true));
                return Some(("describe_ui", args));
            }
            "query_ui_tree" if args.len() == 1 && args.get("reach")?.is_array() => {
                return Some(("describe_ui", args));
            }
            "screenshot" => ("screenshot", &["format"]),
            "tap" if args.contains_key("if_checked") => {
                if args.len() != 2
                    || !args.get("if_checked")?.is_boolean()
                    || !args.get("ref")?.is_string()
                {
                    return None;
                }
                ("tap", &["ref", "if_checked"])
            }
            "tap" => {
                let target = &["x", "y", "label", "identifier", "ref", "at"];
                if let Some(hold) = args.remove("holdMs") {
                    if !matches!(hold.as_u64(), Some(1..=60_000))
                        || args.keys().any(|key| !target.contains(&key.as_str()))
                    {
                        return None;
                    }
                    args.insert("duration_ms".into(), hold);
                    return Some(("long_press", args));
                }
                ("tap", target)
            }
            "swipe" => (
                "swipe",
                &["from_x", "from_y", "to_x", "to_y", "duration_ms"],
            ),
            "double_tap" => ("double_tap", &["x", "y", "ref", "at"]),
            "pinch" => ("pinch", &["x", "y", "ref", "scale", "duration_ms"]),
            "scroll" => ("scroll", &["direction", "distance", "stop_before_lift"]),
            "settle" => ("settle", &["timeout_ms", "format"]),
            "go_back" => ("go_back", &[]),
            "rotate" => {
                if let Some(timeout) = args.get("timeout_ms")
                    && !matches!(timeout.as_u64(), Some(1..=600_000))
                {
                    return None;
                }
                ("rotate", &["orientation", "timeout_ms"])
            }
            "fold" if args.len() == 1 && args.get("value")?.is_string() => {
                args.insert("setting".into(), json!("posture"));
                return Some(("set_device_setting", args));
            }
            "hide_keyboard" => ("hide_keyboard", &[]),
            "toggle_keyboard" => ("toggle_keyboard", &[]),
            "press_key" => ("press_key", &["key"]),
            "press_button" => ("press_button", &["button"]),
            "type_text" => {
                args.get("text")?.as_str()?;
                if args.get("clear").is_some_and(|clear| !clear.is_boolean())
                    || args.get("typing").is_some_and(|typing| {
                        !matches!(typing.as_str(), Some("auto" | "direct" | "keys"))
                    })
                {
                    return None;
                }
                ("type_text", &["text", "clear", "typing"])
            }
            RESTART_WITH_BUILD => {
                // Runs on the staged build in `serve`, never as a plain tool call.
                self.build_id()?;
                args.remove("buildId");
                args.get("bundle_id")?;
                return Some((RESTART_WITH_BUILD, args));
            }
            SAVE_BASELINE => {
                crate::baseline::version(args.get("name")?.as_str()?).ok()?;
                // The hub's own, never a client's.
                if let Some(save) = args.get("save")
                    && !save.as_str().is_some_and(crate::protocol::event_word)
                {
                    return None;
                }
                return args
                    .keys()
                    .all(|key| matches!(key.as_str(), "name" | "save"))
                    .then_some((SAVE_BASELINE, args));
            }
            "clear_app_data" => {
                let app = args.get("bundle_id")?.as_str()?;
                if !exact_app_id(app) {
                    return None;
                }
                ("clear_app_data", &["bundle_id"])
            }
            "launch_app" => {
                let bundle = args.get("bundle_id")?.as_str()?;
                if !(1..=255).contains(&bundle.len())
                    || !bundle.as_bytes()[0].is_ascii_alphanumeric()
                    || !bundle
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
                {
                    return None;
                }
                if !launch_variables(&args)
                    || args
                        .get("wait_seconds")
                        .is_some_and(|wait| !matches!(wait.as_u64(), Some(1..=120)))
                    || args
                        .get("arguments")
                        .is_some_and(|value| !value.is_object())
                    || args
                        .get("terminate_running")
                        .is_some_and(|value| !value.is_boolean())
                {
                    return None;
                }
                (
                    "launch_app",
                    &[
                        "bundle_id",
                        "arguments",
                        "environment",
                        "terminate_running",
                        "wait_seconds",
                    ],
                )
            }
            "terminate_app" => {
                if !exact_app_id(args.get("bundle_id")?.as_str()?) {
                    return None;
                }
                ("terminate_app", &["bundle_id"])
            }
            "open_url" => {
                let url = args.get("url")?.as_str()?;
                if !link_with_scheme(url) || is_file_url(url) {
                    return None;
                }
                ("open_url", &["url"])
            }
            tool => return guest::operation(tool, &args),
        };
        args.keys()
            .all(|key| fields.contains(&key.as_str()))
            .then_some((name, args))
    }

    pub fn disconnect(&self) -> bool {
        self.tool == "disconnect_device" && self.arguments.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum Admission {
    #[error("The Mac is over its CPU or memory limit.")]
    Load,
    #[error("Another device has the next turn to start on this Mac.")]
    AnotherStarting,
    #[error("The Mac is critically short of memory.")]
    LowMemory,
    #[error("The Mac has reached its limit for agent devices.")]
    Capacity,
    // Only for a client that says it knows them ([`crate::capacity::REASONS_HEADER`]). Everyone
    // else reads `Capacity` instead.
    #[error("The Mac already runs as many simulators as it allows.")]
    IosLimit,
    #[error("The Mac already runs as many Android emulators as it allows.")]
    AndroidLimit,
    #[error("The Mac already runs as many simulators and emulators as it allows.")]
    RunningLimit,
    #[error("What runs on the Mac leaves too little of its memory for this device.")]
    MemoryBudget,
}

/// Definitive pre-grant response from the hub. No request reached the Mac.
pub const RESERVED: &str = "Device already in use.";
/// The hub's answer when no device was free before the wait ended.
pub const QUEUE_EXPIRED: &str = "Device queue wait expired.";
/// The hub's answer when the queue, or the account's part of it, is full.
pub const QUEUE_FULL: &str = "Device queue is full.";
/// The hub's answer to an account that holds as many devices as its total or platform limit allows.
pub const ACCOUNT_FULL: &str =
    "Your account already holds as many devices as this hub allows at once. Let one go, or wait.";

#[derive(Debug, thiserror::Error)]
pub enum ClaimError {
    #[error("{0}")]
    Refused(String),
    #[error(transparent)]
    Waiting(Admission),
}

impl From<&'static str> for ClaimError {
    fn from(message: &'static str) -> Self {
        Self::Refused(message.into())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    Ready,
    /// Hub only. Every automatic queue ticket vanished before any Mac
    /// dispatch. Never infer this from a timeout, disconnect or error text.
    QueueInvalidated,
    /// Hub only, before dispatch. Reply with one revision-bound alternative or null.
    QueueRefresh,
    /// Hub-only response to an explicit choice among revision-bound targets.
    Selected {
        cold: bool,
        session: String,
        revision: String,
        /// How the hub chose, `list` or `warm`, for a client that sent
        /// [`crate::dial::ROUTING_HEADER`]. Absent from an older hub.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        routing: Option<String>,
    },
    Waiting {
        reason: Admission,
    },
    WatchEnabled,
    Watching {
        id: String,
        origin: Option<String>,
    },
    /// Hub confirms that only the device token's owner may subscribe.
    /// A team link is never an acceptable reply to an owner-only request.
    WatchingPrivate {
        id: String,
        origin: Option<String>,
    },
    Gesture {
        point: [f64; 2],
        end: Option<[f64; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pinch_radii: Option<[f64; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        verified: Option<bool>,
    },
    ReceiveBuild,
    Done {
        text: String,
    },
    Image {
        mime: String,
        data: String,
    },
    FlowVideo {
        bytes: u64,
        limited: bool,
    },
    VideoChunk {
        data: String,
    },
    Failed {
        message: String,
    },
    Released,
}

impl Reply {
    pub fn delivered(verified: Option<bool>) -> Self {
        Self::Done {
            text: match verified {
                Some(true) => json!({"reach":"verified"}).to_string(),
                Some(false) => json!({"reach":"unchecked"}).to_string(),
                None => "Done.".into(),
            },
        }
    }
}

pub async fn send(
    stream: &mut (impl AsyncWrite + Unpin),
    value: &impl Serialize,
    limit: usize,
) -> io::Result<()> {
    let data = serde_json::to_vec(value)?;
    if data.len() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    stream.write_u32(data.len() as u32).await?;
    stream.write_all(&data).await?;
    stream.flush().await
}

pub async fn receive<T: DeserializeOwned>(
    stream: &mut (impl AsyncRead + Unpin),
    limit: usize,
) -> io::Result<T> {
    let size = stream.read_u32().await? as usize;
    if size == 0 || size > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; size];
    stream.read_exact(&mut data).await?;
    Ok(serde_json::from_slice(&data)?)
}

/// What a restart with a build answered, and whether it may have changed the device. A refusal
/// before the restart touched the device changed nothing, so the hold's installation stands.
pub struct Rebuilt {
    pub reply: Reply,
    pub changed: bool,
}

#[async_trait::async_trait]
pub trait DeviceAgent: Send + Sync + 'static {
    async fn claim(&self) -> Result<(), ClaimError>;
    /// Whether the hold goes on. It does after the device stopped by itself, until the holder has
    /// heard of that ([`Self::stopped`]).
    async fn renew(&self) -> bool;
    /// Whether the held device stopped by itself, as the last [`Self::renew`] learnt it. It stays
    /// true for this hold, also when someone starts the device again.
    fn stopped(&self) -> bool {
        false
    }
    async fn frame(&self) -> Option<Vec<u8>>;
    /// The last nonempty frame was flushed to the Watch circuit. Called
    /// before the next capture or tool call, never for local video samples.
    fn frame_sent(&self) {}
    /// Whether this Mac lets anyone watch the device live.
    fn allows_watching(&self) -> bool {
        true
    }
    /// The longest one start may take on this Mac, in seconds.
    fn start_seconds(&self) -> u64 {
        crate::capacity::START_SECONDS
    }
    async fn call(&self, request: Request, cancel: CancellationToken) -> Reply;
    /// The build of this hold that `request` installs again, as clearing an app's data does on a
    /// lab iPhone. The call is then an operation like an install, which may go on after the answer
    /// and is reported with [`build::Staged::ended`].
    fn kept_build(&self, _request: &Request) -> Option<build::Staged> {
        None
    }
    /// Install `build` on the held device. An install that may go on after the answer is
    /// reported with [`build::Staged::ended`].
    async fn install(&self, build: &build::Staged, cancel: CancellationToken) -> Reply;
    /// Restart the held device with `build`, which `serve` checked is the build this hold
    /// installed: one approval, then restart, install, clear `app`'s data and launch it. A step
    /// that may go on after the answer is reported with [`build::Staged::ended`].
    /// `settings` holds the `arguments` and `environment` of the launch, when the hub has any;
    /// only a Mac that lists [`crate::protocol::FEATURE_RESTART_SETTINGS`] is sent them.
    async fn restart_with_build(
        &self,
        _build: &build::Staged,
        _app: &str,
        _settings: &Map<String, Value>,
        _cancel: CancellationToken,
    ) -> Rebuilt {
        Rebuilt {
            reply: Reply::Failed {
                message: RESTART_UNSUPPORTED.into(),
            },
            changed: false,
        }
    }
    /// Read only the selected app's presence. An older provider cannot prove it.
    async fn installed(&self, _app: &str, _cancel: CancellationToken) -> bool {
        false
    }
    /// Relinquish only this circuit's owner. This can follow a refused or
    /// interrupted claim. Finish cleanup independently of client lifetime.
    async fn release(&self);
    /// What the held device does for the lease's files ([`crate::lease`]). None for a device
    /// that does nothing for them, such as a physical one, and for a provider from before.
    fn lease_device(&self) -> Option<Arc<dyn crate::lease::server::LeaseDevice>> {
        None
    }
    /// How many installs the hold's lease channel has sent to the device. Any of them makes an
    /// installation receipt of this circuit uncertain.
    fn lease_installs(&self) -> u64 {
        0
    }

    /// When the hold last did something through its lease channel, which keeps it from going
    /// idle.
    fn lease_activity(&self) -> Option<crate::lease::activity::Activity> {
        None
    }
}

struct Lease(Option<Arc<dyn DeviceAgent>>);

impl Lease {
    // Move cleanup to a single independent task before yielding. Losing the
    // circuit can drop the waiter but must never replay the provider call.
    fn release(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        let agent = self.0.take()?;
        let runtime = tokio::runtime::Handle::try_current().ok()?;
        Some(runtime.spawn(async move { agent.release().await }))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        drop(self.release());
    }
}

// The provider can keep renewing while a peer stops reading. Bound every
// control write, including its flush, and end the circuit on partial output.
const CONTROL_WRITE: Duration = Duration::from_secs(5);
const REPLY_WRITE: Duration = Duration::from_secs(15);

/// How often a claimed circuit asks its provider whether it still holds the device.
const RENEW_INTERVAL: Duration = Duration::from_secs(3);

/// How long one ownership check may take before the Mac gives the hold up. A denial ends the
/// hold at once; this limit only applies to a provider that has not answered.
///
/// A Mac that compiles while it serves devices can leave a task that its provider has already
/// answered unpolled for several seconds, so a single late answer is not evidence that the
/// provider is gone. A provider that stops answering still ends the circuit within
/// `RENEW_INTERVAL + RENEWAL_LIMIT` of its last answer. Nothing is granted while a check is
/// pending: every device call checks the hold again, and a read's reply waits for its own check.
const RENEWAL_LIMIT: Duration = Duration::from_secs(20);

/// How long a hold whose device stopped by itself waits for a request to say so to.
const STOPPED_WAITS: Duration = IDLE;

/// A read's reply waits for an ownership check, but never past this much after the read's own
/// limit, so it still reaches the hub within [`Request::host_reply_limit`].
const READ_FENCE_AFTER_LIMIT: Duration = Duration::from_secs(4);

/// How long a live frame may take to capture, and how long the whole frame may take: the capture
/// and then the check that confirms the hold before the picture leaves the Mac. The hub waits
/// five seconds for a whole frame, and ends the hold when none comes, so the answer leaves with
/// two seconds to spare for a Mac that is slow to run this task again. A frame whose check is
/// only slow is sent empty and the hold stays: the periodic check above decides whether a silent
/// provider has lost it.
const FRAME_CAPTURE_LIMIT: Duration = Duration::from_secs(2);
const FRAME_LIMIT: Duration = Duration::from_secs(3);

/// Stop polling a stalled exchange at its deadline, even if input or output
/// is already buffered. Reject a result from a poll that crossed the deadline.
/// Dropping a dispatched call leaves its outcome unknown.
pub async fn with_deadline<T>(limit: Duration, work: impl Future<Output = T>) -> io::Result<T> {
    provider_until(Instant::now() + limit, work).await
}

async fn provider_until<T>(deadline: Instant, work: impl Future<Output = T>) -> io::Result<T> {
    tokio::pin!(work);
    timeout_at(
        deadline,
        std::future::poll_fn(|cx| {
            if Instant::now() >= deadline {
                return std::task::Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
            }
            let result = work.as_mut().poll(cx);
            if Instant::now() >= deadline {
                return std::task::Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
            }
            result.map(Ok)
        }),
    )
    .await?
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionEnd {
    Disconnect,
    RenewalDenied,
    RenewalTimeout,
    PeerDuringCall,
    PeerDuringFrame,
    Idle,
    /// The device stopped by itself and the holder has heard of it, or did not ask in time.
    DeviceStopped,
    ReadDenied,
    FrameUnverified,
    SessionTimeout,
    SessionIo,
}

#[cfg(test)]
pub(crate) async fn serve(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    agent: Arc<dyn DeviceAgent>,
    library_transfers: bool,
) {
    let terms = Terms {
        library_transfers,
        ..Terms::default()
    };
    serve_on(stream, agent, terms).await;
}

/// What the hub said of a hold when it opened the hold's circuit.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Terms {
    /// The circuit carries builds from the library.
    pub library_transfers: bool,
    /// The hold ends after so long without a request.
    pub idle: Duration,
    /// Nothing of the hold is recorded or shared.
    pub keep_nothing: bool,
}

impl Default for Terms {
    fn default() -> Self {
        Self {
            library_transfers: false,
            idle: IDLE,
            keep_nothing: false,
        }
    }
}

/// [`serve`] on the terms the hub gave.
pub(crate) async fn serve_on(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    agent: Arc<dyn DeviceAgent>,
    terms: Terms,
) {
    // Schedule cleanup before any debug trace output, including on cancellation.
    let mut trace;
    let mut lease = Lease(Some(agent.clone()));
    // The hub waits for Ready before sending any request. A closed
    // circuit or premature input must cancel provider preparation too.
    let claim = tokio::select! {
        biased;
        _ = stream.read_u8() => return,
        result = with_deadline(Duration::from_secs(10), agent.claim()) => result,
    };
    match claim {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            let reply = match error {
                ClaimError::Refused(message) => Reply::Failed { message },
                ClaimError::Waiting(reason) => Reply::Waiting { reason },
            };
            let _ = timeout(CONTROL_WRITE, send(&mut stream, &reply, MAX_REPLY)).await;
            return;
        }
        Err(_) => return,
    }
    trace = local::LeaseTrace::new();
    let end = run_claimed(&mut stream, agent.as_ref(), terms, &mut trace).await;
    trace.end = Some(end);
    // Stop renewal first. A provider may revoke access immediately and
    // still need time to close its streams. Never confirm a timed-out release.
    if end == SessionEnd::Disconnect
        && let Some(task) = lease.release()
        && matches!(
            with_deadline(Duration::from_secs(5), task).await,
            Ok(Ok(()))
        )
    {
        let _ = timeout(
            CONTROL_WRITE,
            send(&mut stream, &Reply::Released, MAX_REPLY),
        )
        .await;
    }
}

fn stopped_reply() -> Reply {
    Reply::Failed {
        message: DEVICE_STOPPED.into(),
    }
}

async fn run_claimed(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    agent: &dyn DeviceAgent,
    terms: Terms,
    trace: &mut local::LeaseTrace,
) -> SessionEnd {
    let Terms {
        library_transfers,
        idle: idle_limit,
        keep_nothing,
    } = terms;
    let refresh = async {
        let mut stopped = None;
        loop {
            tokio::time::sleep(RENEW_INTERVAL).await;
            match trace.renew(RENEWAL_LIMIT, agent.renew()).await {
                // The holder hears of it with its next request. The device is of no use to it, so
                // the hold does not wait for that as long as an idle one may.
                Ok(true) if agent.stopped() => {
                    if stopped.get_or_insert_with(Instant::now).elapsed() >= STOPPED_WAITS {
                        return SessionEnd::DeviceStopped;
                    }
                }
                Ok(true) => {}
                Ok(false) => return SessionEnd::RenewalDenied,
                Err(_) => return SessionEnd::RenewalTimeout,
            }
        }
    };
    let session = async {
        timeout(CONTROL_WRITE, send(stream, &Reply::Ready, MAX_REPLY)).await??;
        let mut sharing = false;
        // Only this claimed circuit can create or consume an installation receipt.
        let mut installed: Option<String> = None;
        let mut lease_installs = agent.lease_installs();
        let mut idle = Instant::now() + idle_limit;
        loop {
            let request: Request = crate::lease::activity::until(
                &mut idle,
                idle_limit,
                agent.lease_activity().as_ref(),
                receive(stream, MAX_REQUEST),
            )
            .await??;
            let timer = local::ProofTimer::start(&request.tool);
            // timeout_at polls a ready request before its timer. A buffered
            // command must not restart the idle budget at the boundary.
            if Instant::now() >= idle {
                return Ok(SessionEnd::Idle);
            }
            if keep_nothing && matches!(request.tool.as_str(), SHARE | VIDEO_START | SAVE_BASELINE)
            {
                let refused = Reply::Failed {
                    message: NOTHING_KEPT.into(),
                };
                timeout_at(
                    idle.min(Instant::now() + CONTROL_WRITE),
                    send(stream, &refused, MAX_REPLY),
                )
                .await??;
                continue;
            }
            if request.tool == SHARE && !agent.allows_watching() {
                let refused = Reply::Failed {
                    message: WATCHING_OFF.into(),
                };
                timeout_at(
                    idle.min(Instant::now() + CONTROL_WRITE),
                    send(stream, &refused, MAX_REPLY),
                )
                .await??;
                continue;
            }
            if request.tool == SHARE && request.arguments.is_empty() && !sharing {
                sharing = true;
                timeout_at(
                    idle.min(Instant::now() + CONTROL_WRITE),
                    send(stream, &Reply::WatchEnabled, MAX_REPLY),
                )
                .await??;
                continue;
            }
            if request.tool == FRAME && request.arguments.is_empty() && sharing {
                let frame_by = Instant::now() + FRAME_LIMIT;
                let capture = async {
                    let data = with_deadline(FRAME_CAPTURE_LIMIT, agent.frame())
                        .await
                        .ok()
                        .flatten();
                    // Only a refusal ends the hold. A check that has not answered in
                    // time withholds this picture; the next frame asks again.
                    match provider_until(frame_by, agent.renew()).await {
                        Ok(true) => Some(data),
                        Ok(false) => None,
                        Err(_) => Some(None),
                    }
                };
                let Some(data) = (tokio::select! {
                    biased;
                    _ = stream.read_u8() => return Ok(SessionEnd::PeerDuringFrame),
                    result = provider_until(idle, capture) => result?,
                }) else {
                    return Ok(SessionEnd::FrameUnverified);
                };
                let png = data
                    .filter(|bytes| crate::watch::valid_frame(bytes))
                    .unwrap_or_default();
                provider_until(idle.min(Instant::now() + REPLY_WRITE), async {
                    stream.write_u32(png.len() as u32).await?;
                    stream.write_all(&png).await?;
                    stream.flush().await
                })
                .await??;
                if !png.is_empty() {
                    agent.frame_sent();
                }
                continue;
            }
            if matches!(request.tool.as_str(), FRAME | SHARE | ACTIVITY) {
                let failed = Reply::Failed {
                    message: "Invalid watch request.".into(),
                };
                timeout_at(
                    idle.min(Instant::now() + CONTROL_WRITE),
                    send(stream, &failed, MAX_REQUEST),
                )
                .await??;
                continue;
            }
            if request.disconnect() {
                return Ok::<_, io::Error>(SessionEnd::Disconnect);
            }
            // An attempted replacement makes any earlier installation uncertain, also one
            // through the lease channel.
            let installs = agent.lease_installs();
            let before = (installs == lease_installs)
                .then(|| installed.clone())
                .flatten();
            if matches!(
                request.tool.as_str(),
                "install_app" | "shutdown_device" | UNINSTALL_APP
            ) || installs != lease_installs
            {
                installed = None;
                lease_installs = installs;
            }
            let rebuild = request.tool == RESTART_WITH_BUILD;
            if rebuild {
                // Only the build this circuit installed, and only on a link that carries builds.
                let installed_here = request.build_id().is_some_and(|id| {
                    installed
                        .as_deref()
                        .and_then(|receipt| receipt.split_once(':'))
                        .is_some_and(|(build, _)| build == id.to_string())
                });
                if !library_transfers || request.operation().is_none() || !installed_here {
                    let failed = Reply::Failed {
                        message: RESTART_NOT_INSTALLED.into(),
                    };
                    timeout(REPLY_WRITE, send(stream, &failed, MAX_REPLY)).await??;
                    idle = Instant::now() + idle_limit;
                    continue;
                }
            }
            let cancel = CancellationToken::new();
            let _guard = cancel.clone().drop_guard();
            let staged = if library_transfers
                && (request.tool == "install_app" || rebuild)
                && let Some(id) = request.build_id()
            {
                let staged = with_deadline(Duration::from_secs(120), build::stage(stream, id));
                let Some(staged) = staged.await?? else {
                    // Nothing was replaced, so what this circuit installed before still counts.
                    installed = before;
                    let busy = Reply::Failed {
                        message: build::TOO_MANY_BUILDS.into(),
                    };
                    timeout(REPLY_WRITE, send(stream, &busy, MAX_REPLY)).await??;
                    idle = Instant::now() + idle_limit;
                    continue;
                };
                Some(staged)
            } else {
                None
            };
            let saves = request.tool == SAVE_BASELINE;
            let verify =
                request.tool == "check_flow" && request.arguments.contains_key("installation");
            let reading = verify
                || matches!(
                    request.tool.as_str(),
                    "query_ui_tree" | "screenshot" | VIDEO_START | VIDEO_STOP | VIDEO_READ
                )
                || guest::reads(&request.tool);
            // Nothing more reaches a device that stopped by itself, nor one that someone started
            // again: what the holder did on it may be gone.
            if agent.stopped() {
                timeout(REPLY_WRITE, send(stream, &stopped_reply(), MAX_REPLY)).await??;
                return Ok(SessionEnd::DeviceStopped);
            }
            let limit = request.operation_limit(agent.start_seconds());
            let fence_by = Instant::now() + limit + READ_FENCE_AFTER_LIMIT;
            let operation = async {
                timer.mark("provider");
                if rebuild && let Some(file) = staged.as_ref() {
                    if installed.as_deref() != Some(file.receipt.as_str()) {
                        return Reply::Failed {
                            message: RESTART_OTHER_BYTES.into(),
                        };
                    }
                    let mut settings = request
                        .operation()
                        .map(|(_, args)| args)
                        .unwrap_or_default();
                    let app = settings.remove("bundle_id");
                    let app = app.as_ref().and_then(Value::as_str).unwrap_or_default();
                    let Rebuilt { reply, changed } =
                        agent.restart_with_build(file, app, &settings, cancel).await;
                    // A step that failed may have left another installation or none. A refusal
                    // before the restart left the installation as it was.
                    if changed && !matches!(reply, Reply::Done { .. }) {
                        installed = None;
                    }
                    return reply;
                }
                if let Some(file) = staged {
                    let reply = agent.install(&file, cancel).await;
                    if matches!(reply, Reply::Done { .. }) {
                        installed = Some(file.receipt);
                    }
                    return reply;
                }
                if verify {
                    if request.arguments.len() == 2
                        && let Some(receipt) = installed.as_deref()
                        && request.arguments["installation"].as_str() == Some(receipt)
                        && let Some(app) =
                            request.arguments.get("bundle_id").and_then(Value::as_str)
                        && !app.is_empty()
                        && app.len() <= 255
                    {
                        if agent.installed(app, cancel).await {
                            return Reply::Done {
                                text: "build-ready".into(),
                            };
                        }
                        installed = None;
                    }
                    return Reply::Failed {
                        message: "Cannot verify this installation on the held device.".into(),
                    };
                }
                let clears = request.tool == "clear_app_data";
                let reply = agent.call(request, cancel).await;
                // On a lab iPhone the clear uninstalls the app and installs it again.
                if clears
                    && matches!(&reply, Reply::Failed { message } if message == REINSTALL_FAILED)
                {
                    installed = None;
                }
                reply
            };
            let reply = tokio::select! {
                biased;
                _ = stream.read_u8() => return Ok(SessionEnd::PeerDuringCall),
                result = with_deadline(limit, operation) => result?,
            };
            timer.mark("completed");
            // Send what was read only once the hold is confirmed. A slow answer
            // delays the reply; only a denial or a provider that never answers
            // ends the hold.
            let fence = (Instant::now() + RENEWAL_LIMIT).min(fence_by);
            if reading {
                // The hub closing the relay ends the hold here too, without waiting for the check.
                let held = tokio::select! {
                    biased;
                    _ = stream.read_u8() => return Ok(SessionEnd::PeerDuringCall),
                    result = provider_until(fence, agent.renew()) => result?,
                };
                if !held {
                    return Ok(SessionEnd::ReadDenied);
                }
            }
            // The provider refuses a step on a stopped device before it does anything, and a step
            // that was under way fails. A read that got through says nothing about a device that
            // has stopped since.
            let lost = agent.stopped() && (reading || matches!(reply, Reply::Failed { .. }));
            let reply = if lost { stopped_reply() } else { reply };
            timeout(REPLY_WRITE, send(stream, &reply, MAX_REPLY)).await??;
            timer.mark("replied");
            if lost {
                return Ok(SessionEnd::DeviceStopped);
            }
            // The device belongs to the save now. The hub hears `Released` after this answer.
            if saves && matches!(reply, Reply::Done { .. }) {
                return Ok(SessionEnd::Disconnect);
            }
            idle = Instant::now() + idle_limit;
        }
    };
    tokio::select! {
        // A failed renewal fences even input already waiting in the stream.
        biased;
        end = refresh => end,
        result = session => match result {
            Ok(end) => end,
            Err(error) if error.kind() == io::ErrorKind::TimedOut => SessionEnd::SessionTimeout,
            Err(_) => SessionEnd::SessionIo,
        },
    }
}
