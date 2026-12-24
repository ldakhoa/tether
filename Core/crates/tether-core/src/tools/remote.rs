//! The tools a paired remote client may call: the debugging panel of the browser page.
//!
//! Pairing is the authorization here and this list is the limit. A call on the list is not put to
//! the person at the Mac as a question, so the list holds tools that read the screen, apps, logs
//! and diagnostic reports, start and quit apps, open a link, read an app's UIKit views through
//! LookinServer, read what an app saved, or change reversible settings on the device. It excludes
//! tools that erase data, write or delete an app's files, run JavaScript in a web view, build or
//! need the person's approval, with the exceptions below. The largest exception: a paired browser
//! can delete and erase simulators and Android emulators on the Mac, and wipe an emulator's data
//! (see "Deleting, wiping and erasing" below). Each tool also takes only the arguments listed with it, so a
//! listed tool cannot be stretched (`launch_app` takes no environment, which on a simulator could
//! load code into the app). `batch` is not listed, so no call reaches another tool through it.
//!
//! `uninstall_app` and `clear_app_data` remove local app data. Both ask the person at
//! the host (or in the daemon's terminal): every time, as for an agent, with the browser named as
//! the caller. Pairing is not consent to lose an app's data. Such a call may wait for the answer
//! longer than the others, and is withdrawn when the browser goes away: see
//! [`asks_the_person`].
//! `system_action` takes only actions that open system UI or that a person does with their hands
//! on the device, and that store nothing: opening Control Center (Quick Settings), Notification
//! Center (the notification shade) or Spotlight, a shake and a touch of the fingerprint sensor.
//! The page offers them in More Actions. A browser always touches with the first finger.
//! `rotate_crown` turns an Apple Watch's Digital Crown, as scrolling over the watch's screen
//! does on the Mac; like a touch it stores nothing.
//! `type_text` types the page's Type Text box, as the protocol's own `Text` message does; it is
//! listed so that the page hears whether the device took the text, and why not.
//! `press_button` is how the page holds a hardware button for a time: a plain press travels as
//! the protocol's own `Button` message, which a paired browser can already send.
//! `toggle_mute` stays out: it flips a setting rather than opening anything, simulators have no
//! ring/silent switch, and the page mutes a simulator with `set_device_setting` `volume` instead.
//!
//! Installing an app is not on the list and is not a call a browser can name: pairing a browser is
//! not consent to install. A browser sends the app file to the host instead, and
//! [`RemoteTools::install_uploaded_app`] runs `install_app` on the copy the host keeps, which asks
//! the person at the Mac (or in the daemon's terminal) as it does for an agent.
//!
//! `open_url` opens a link on the device, in whatever app the device chooses for it. An agent's
//! call asks the person at the Mac, because the agent chose the address. A browser's does not:
//! its own person typed the address, and a paired browser can already reach any page by typing on
//! the device. A `file:` address is refused, since on a simulator it can name a file of this
//! Mac's.
//!
//! `boot_device` starts a shut-down simulator or emulator, as the protocol's own `Boot` message
//! does; it is listed for its `cold_boot` option, which starts an Android emulator without the
//! state it saved when it last shut down. Nothing is erased: the saved state stays on the Mac and
//! is replaced, as after any boot, only when the emulator next shuts down.
//!
//! `get_user_defaults`, `list_app_files` and `read_app_file` show what an app saved on a
//! simulator or, for files, an Android emulator. That can include stored tokens and other
//! credentials, as on the Mac. They only read: `set_user_default`, `delete_user_default`,
//! `write_app_file` and `download_app_data` are not listed. `read_app_file` behaves differently
//! for a remote call: the file's bytes come with the answer, at most
//! [`MAX_REMOTE_FILE_BYTES`](super::app_files::MAX_REMOTE_FILE_BYTES) of them, nothing is kept
//! on this Mac and no path on it is named. A path that leaves the app's data container, links
//! followed, is refused as it is for an agent.
//!
//! Network capture is listed but takes a second consent: the host offers and runs the
//! `network_*` tools only when it was made with `network_capture` on, which the app does only
//! while Allow Network Capture in the Browser is on (it is until the person turns it off).
//! Captured traffic shows credentials as the app sent them, so this is a separate choice from
//! the debugging tools themselves. Within it:
//!
//! - `network_start` would normally ask the person. Turning the setting on is the answer, so a
//!   remote start does not ask, and it is refused for real devices: an iPhone is set up by hand
//!   and its proxy listens on this Mac's network, which only the person at the Mac should open.
//!   On a simulator or an emulator the routing is taken off again when capture stops.
//! - `network_export_har` is not listed: it writes a file on this Mac.
//! - The host that serves the browser stops a capture a browser started when that browser
//!   has been gone for a while (see `RemoteControlServer` in TetherRemoteHost), so a closed tab
//!   does not leave a device's traffic recorded.
//!
//! Almost every listed tool acts on one device, which the call names and this module puts in the
//! arguments. [`REMOTE_HOST_TOOLS`] act on the Mac instead and are given no device: a call to one
//! that names a device is refused, as is a device tool that names none. They let the page make a
//! simulator or an Android emulator: `list_simulator_models` reads the device types, Android
//! profiles, runtimes and system images there are, and `create_simulator` makes a shut-down
//! simulator or emulator. Creating is bounded because a paired browser can now leave something
//! on the Mac's disk: the name is short and plain and holds a letter or digit that an Android
//! AVD ID can be made from ([`check_remote_simulator_name`]), an emulator whose AVD ID is taken is
//! refused by the host rather than overwritten, `temporary` is not offered (it ties a simulator to
//! an agent's connection, which a remote call does not have), and one client may have at most
//! [`MAX_REMOTE_SIMULATORS`] of the simulators and emulators it made on the Mac at once.
//!
//! `rename_simulator` changes the name a simulator or an Android emulator is listed under, as
//! Rename… in Tether's menu does: the id stays and nothing is erased. The new name passes
//! [`check_remote_simulator_name`].
//!
//! `edit_emulator` and `duplicate_emulator` act on a shut-down Android emulator the call names.
//! Neither erases or overwrites: editing changes the name, memory, cores and boot option (the
//! storage, which would lose data, is not an argument at all), and a duplicate whose AVD ID is
//! taken is refused. A new name given to either passes [`check_remote_simulator_name`], memory and
//! cores are bounded by the tool's own parsing, and a duplicate counts against the same
//! [`MAX_REMOTE_SIMULATORS`] as the simulators and emulators the client created.
//!
//! Deleting, wiping and erasing. A paired browser can erase simulators and Android emulators on
//! the Mac: `delete_simulator` deletes any simulator or Android emulator, with every app and all
//! the data on it, `wipe_emulator_data` erases a shut-down Android emulator's apps and data, and
//! `erase_device` does the same to a simulator or an emulator whether or not it is running (Erase
//! All Content and Settings): a running one is shut down, erased and started again. These are the
//! devices Tether's own menu on the Mac can delete or wipe, whoever made them; a browser is not
//! limited to the ones it created. For an agent all three ask the person at the Mac every time.
//! For a browser they do not: the page shows its own confirmation, which names the device and says
//! that every app and all its data are removed, and that confirmation in the browser is the only
//! question asked. Anyone holding a paired browser can therefore erase every simulator and
//! emulator on the Mac, and pairing a browser should be treated that way. What still holds: the
//! tools' own refusals run first (a real device is never deleted, wiped or erased, and
//! `wipe_emulator_data` takes a shut-down emulator only), none takes any argument besides the
//! device the call names, and each call is in the activity list under the browser's name with a
//! note that nobody was asked on the Mac. A deleted simulator or emulator that the browser made
//! stops counting against [`MAX_REMOTE_SIMULATORS`] at once.
//!
//! A simulator clone counts against the same quota as a new device. Like deleting a
//! simulator, erasing one, clearing an app's data and clearing its delivered notifications
//! use the browser's confirmation. The new data, radio and time zone controls only operate
//! on virtual devices. Host file paths and contacts are never accepted here.
//!
//! To limit a browser to the simulators and emulators it made itself, [`RemoteTools::call`]
//! would refuse these tools for a device that is not among the ids [`RemoteSimulators`] recorded
//! for that client (kept in memory while Tether runs, so a restart would leave the browser able to
//! erase none of them).
//!
//! `restart_device` turns a running simulator or emulator off and on again, which closes what is
//! running on it and erases nothing, so like `shutdown_device` it is not put to the person at the
//! Mac. It and `erase_device` finish what they started even when the page goes away, so a closed
//! tab does not leave a device turned off.
//!
//! Tether's own settings are listed too, as host tools: `get_tether_settings` and
//! `set_tether_setting`, so the page can offer a Settings window of its own. They reach exactly
//! what an agent reaches: the harmless settings of [`crate::app_host::SETTABLE`] that this host
//! offers. The person-only ones ([`crate::app_host::PROTECTED`]: safety, automation, remote
//! access, updates and the like) and unknown names are refused by the tool's own parsing before
//! anything runs, and `export_diagnostics` is not listed. An agent's `set_tether_setting` asks
//! the person; a browser's does not: pairing is its consent, as for `set_camera_feed` and
//! `network_start`, so [`RemoteTools::call`] allows it for that one call's session. The change
//! is still recorded in the activity list under the browser's name.
//!
//! `start_recording` and `stop_recording` take no arguments, so a recording goes to Tether's
//! recordings folder under the name Tether gives it, and their answers never name a path on the
//! Mac ([`recording_answer`]): the host that serves the browser reads the finished movie's path
//! from `stop_recording`'s answer and lets only the browser that made the recording download it.
//!
//! A running Android emulator's snapshots are listed too, and the page may save one:
//! `list_emulator_snapshots` and `save_emulator_snapshot`. Saving is bounded the same way, since a
//! snapshot takes as much of the Mac's disk as the emulator has memory: the name follows the rule
//! for a simulator's ([`check_remote_snapshot_name`]), a taken name is refused rather than
//! replaced, and one client may have at most [`MAX_REMOTE_SNAPSHOTS`] of the snapshots it saved on
//! the Mac at once. Loading and deleting stay out, with no argument of the listed tools reaching
//! them: `load_emulator_snapshot` discards the emulator's state and `delete_emulator_snapshot`
//! loses a snapshot, both erase data and ask the person, so they are done in Tether on the Mac.
//!
//! The device's pasteboard is listed both ways, for the page's Send Clipboard and Get Clipboard:
//! `paste_text` puts the browser's text on it (and pastes it with `insert`) and `get_pasteboard`
//! reads it. Neither asks the person at the Mac: the person at the browser pressed the button,
//! and a paired browser could type the same text or paste the pasteboard into a field it can
//! see anyway. Both calls are in the activity list under the browser's name.
//!
//! Calls run through [`ToolSession`] like an agent's, so they appear in the activity list under
//! the client's name and wait for the device's turn like any other call.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use super::lease_operation::{DeviceEnd, device_end};
use super::session::without_folder;
use super::{Content, Tool, ToolFailure, ToolHost, ToolOutput, ToolSession};
use crate::device::with_cancellation;
use crate::host::AgentClient;
use crate::model::DeviceKind;
use crate::terminal::NOBODY_HERE_PREFIX;

/// The longest argument object a remote client may send, in bytes of JSON.
pub const MAX_ARGUMENTS_BYTES: usize = 64 * 1024;
/// The longest device identifier a remote client may send.
const MAX_DEVICE_ID: usize = 256;
/// The longest simulator name a remote client may give, in characters.
pub const MAX_REMOTE_SIMULATOR_NAME: usize = 64;
/// How many of the simulators and Android emulators one remote client made may be on the Mac at
/// once.
pub const MAX_REMOTE_SIMULATORS: usize = 10;
/// How many of the emulator snapshots one remote client saved may be on the Mac at once. Each
/// takes about as much disk as the emulator has memory, a few gigabytes.
pub const MAX_REMOTE_SNAPSHOTS: usize = 3;

/// The longest [`RemoteTools::install_fleet_build`] takes to answer: less than the time the
/// fleet link gives the whole request.
pub const FLEET_INSTALL_LIMIT: Duration = Duration::from_secs(175);
/// How long it asks the person at the Mac, when the host would ask longer.
const FLEET_INSTALL_QUESTION_LIMIT: Duration = Duration::from_secs(110);
/// How long the device's own install takes at most.
const FLEET_INSTALL_DEVICE_LIMIT: Duration = Duration::from_secs(120);
/// How long an install that met its limit has to stop, within [`FLEET_INSTALL_LIMIT`].
const FLEET_INSTALL_STOP: Duration = Duration::from_secs(5);

/// A tool a remote client may call, with the arguments it may pass. The device is never one of
/// them: it comes from the call itself, or, for the tools in [`REMOTE_HOST_TOOLS`], there is
/// none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteTool {
    pub tool: Tool,
    pub arguments: &'static [&'static str],
}

impl RemoteTool {
    pub fn name(&self) -> &'static str {
        self.tool.name()
    }

    pub fn title(&self) -> &'static str {
        self.tool.title()
    }

    /// Whether a call names a device: false for the tools in [`REMOTE_HOST_TOOLS`], which act on
    /// the Mac.
    pub fn takes_device(&self) -> bool {
        !REMOTE_HOST_TOOLS.iter().any(|spec| spec.tool == self.tool)
    }
}

/// The tools a remote client may call that act on the Mac rather than on a device. A call to
/// one names no device and is given none. Adding one is a security decision, as for
/// [`REMOTE_TOOLS`].
pub const REMOTE_HOST_TOOLS: [RemoteTool; 4] = [
    RemoteTool {
        tool: Tool::ListSimulatorModels,
        arguments: &["format"],
    },
    RemoteTool {
        tool: Tool::CreateSimulator,
        arguments: &["name", "model", "os_version"],
    },
    // Tether's own settings, for the page's Settings window: see the module documentation.
    RemoteTool {
        tool: Tool::GetTetherSettings,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::SetTetherSetting,
        arguments: &["key", "value"],
    },
];

/// The `system_action` actions a remote client may pass: see the module documentation.
pub const REMOTE_SYSTEM_ACTIONS: [&str; 5] = [
    "control_center",
    "notification_center",
    "spotlight",
    "shake",
    super::emulator_events::TOUCH_FINGERPRINT,
];

/// Every tool a remote client may call. Adding one is a security decision: see the module
/// documentation for what may never be here.
pub const REMOTE_TOOLS: [RemoteTool; 90] = [
    RemoteTool {
        tool: Tool::DescribeUi,
        arguments: &[
            "interactive_only",
            "refs",
            "reading_order",
            "format",
            "keyboard_only",
        ],
    },
    RemoteTool {
        tool: Tool::AccessibilityAudit,
        arguments: &["contrast", "largest_text", "format"],
    },
    RemoteTool {
        tool: Tool::AssertUi,
        arguments: &["label", "identifier", "role", "state", "value", "predicate"],
    },
    RemoteTool {
        tool: Tool::SetSlider,
        arguments: &["label", "identifier", "role", "state", "value"],
    },
    RemoteTool {
        tool: Tool::Scroll,
        arguments: &["until", "inside", "direction", "distance", "max_passes"],
    },
    RemoteTool {
        tool: Tool::Drag,
        arguments: &["from", "to", "duration_ms", "hold_ms"],
    },
    RemoteTool {
        tool: Tool::PressKey,
        arguments: &["sequence"],
    },
    RemoteTool {
        tool: Tool::TypeText,
        arguments: &["text", "layout"],
    },
    RemoteTool {
        tool: Tool::ShutdownDevice,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::BootDevice,
        arguments: &["cold_boot"],
    },
    // Off and on again, as one call the host finishes even when the page goes away; `slim`
    // is the Info tab's Restart as Slim / Full Simulator.
    RemoteTool {
        tool: Tool::RestartDevice,
        arguments: &["slim"],
    },
    // The Info tab's Slim and Shared Cache rows, and its Build Cache button, which sits under
    // the text saying what a build costs. A build erases nothing; it takes minutes and about
    // 4 GB of disk.
    RemoteTool {
        tool: Tool::DescribeSimulator,
        arguments: &["format"],
    },
    RemoteTool {
        tool: Tool::BuildSharedCache,
        arguments: &[],
    },
    // Erase All Content and Settings, after the page's own confirmation (see "Deleting, wiping
    // and erasing" in the module documentation).
    RemoteTool {
        tool: Tool::EraseDevice,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::EditEmulator,
        arguments: &["name", "memory_mb", "cores", "boot", "format"],
    },
    RemoteTool {
        tool: Tool::CloneSimulator,
        arguments: &["name"],
    },
    RemoteTool {
        tool: Tool::EraseSimulator,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::SimulateBiometric,
        arguments: &["sensor", "action"],
    },
    RemoteTool {
        tool: Tool::SetRadio,
        arguments: &["radio", "enabled"],
    },
    RemoteTool {
        tool: Tool::SetTimeZone,
        arguments: &["zone"],
    },
    RemoteTool {
        tool: Tool::SplitView,
        arguments: &["action"],
    },
    RemoteTool {
        tool: Tool::ClearAppData,
        arguments: &["bundle_id"],
    },
    RemoteTool {
        tool: Tool::ListNotifications,
        arguments: &["bundle_id"],
    },
    RemoteTool {
        tool: Tool::ClearNotifications,
        arguments: &["bundle_id"],
    },
    RemoteTool {
        tool: Tool::Gesture,
        arguments: &[
            "kind",
            "x",
            "y",
            "radius",
            "degrees",
            "dx",
            "dy",
            "scale",
            "duration_ms",
            "samples",
            "from_x",
            "from_y",
            "to_x",
            "to_y",
        ],
    },
    RemoteTool {
        tool: Tool::FoldTimeline,
        arguments: &["keyframes"],
    },
    RemoteTool {
        tool: Tool::DuplicateEmulator,
        arguments: &["name"],
    },
    // Tether's own menu for a simulator or an emulator: rename, and, after the page's own
    // confirmation, delete and wipe (see the module documentation).
    RemoteTool {
        tool: Tool::RenameSimulator,
        arguments: &["name"],
    },
    RemoteTool {
        tool: Tool::DeleteSimulator,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::WipeEmulatorData,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::GoBack,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::HideKeyboard,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::ToggleKeyboard,
        arguments: &[],
    },
    // ⌘C and ⌘X in the page: what the key itself copied, never what the clipboard held.
    RemoteTool {
        tool: Tool::CopySelection,
        arguments: &["cut", "format"],
    },
    // A button held down: a plain press travels as the protocol's own message, which cannot hold.
    RemoteTool {
        tool: Tool::PressButton,
        arguments: &["button", "hold_ms"],
    },
    RemoteTool {
        tool: Tool::SystemAction,
        arguments: &["action"],
    },
    RemoteTool {
        tool: Tool::RotateCrown,
        arguments: &["amount", "duration_ms"],
    },
    RemoteTool {
        tool: Tool::ListApps,
        arguments: &["include_system", "running_only", "format"],
    },
    RemoteTool {
        tool: Tool::LaunchApp,
        arguments: &[
            "bundle_id",
            "terminate_running",
            "language",
            "locale",
            "time_zone",
        ],
    },
    RemoteTool {
        tool: Tool::TerminateApp,
        arguments: &["bundle_id"],
    },
    RemoteTool {
        tool: Tool::OpenUrl,
        arguments: &["url"],
    },
    // Asked about every time: see the module documentation.
    RemoteTool {
        tool: Tool::UninstallApp,
        arguments: &["bundle_id"],
    },
    RemoteTool {
        tool: Tool::ReadLogs,
        arguments: &[
            "format",
            "process",
            "subsystem",
            "text",
            "level",
            "last_seconds",
            "limit",
        ],
    },
    RemoteTool {
        tool: Tool::ListCrashReports,
        arguments: &["kind", "app", "limit", "format"],
    },
    RemoteTool {
        tool: Tool::ReadCrashReport,
        arguments: &["id", "raw", "format"],
    },
    RemoteTool {
        tool: Tool::GetDeviceSettings,
        arguments: &["format"],
    },
    RemoteTool {
        tool: Tool::SetDeviceSetting,
        arguments: &["setting", "value"],
    },
    RemoteTool {
        tool: Tool::SetLocation,
        arguments: &["latitude", "longitude"],
    },
    RemoteTool {
        tool: Tool::ClearLocation,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::PlayRoute,
        arguments: &["points", "speed"],
    },
    RemoteTool {
        tool: Tool::SetDeviceLanguage,
        arguments: &["language", "region", "locale"],
    },
    RemoteTool {
        tool: Tool::SendPushNotification,
        arguments: &["bundle_id", "payload"],
    },
    RemoteTool {
        tool: Tool::SetAppPermission,
        arguments: &["action", "service", "bundle_id"],
    },
    RemoteTool {
        tool: Tool::SetStatusBar,
        arguments: &[
            "time",
            "data_network",
            "wifi_mode",
            "wifi_bars",
            "cellular_mode",
            "cellular_bars",
            "operator_name",
            "battery_state",
            "battery_level",
            "clean",
        ],
    },
    RemoteTool {
        tool: Tool::ClearStatusBar,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::StartRecording,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::StopRecording,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::ListAppPermissions,
        arguments: &["bundle_id"],
    },
    RemoteTool {
        tool: Tool::SetCaDebug,
        arguments: &["option", "enabled"],
    },
    RemoteTool {
        tool: Tool::SimulateMemoryWarning,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::IncomingCall,
        arguments: &["action", "number"],
    },
    RemoteTool {
        tool: Tool::IncomingSms,
        arguments: &["number", "text"],
    },
    RemoteTool {
        tool: Tool::GetCameraFeed,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::SetCameraFeed,
        arguments: &["source", "mirror"],
    },
    RemoteTool {
        tool: Tool::ListWebviews,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::GetWebviewConsole,
        arguments: &["page", "limit"],
    },
    RemoteTool {
        tool: Tool::GetWebviewHtml,
        arguments: &["page", "selector", "max_length"],
    },
    RemoteTool {
        tool: Tool::InspectWebviewElement,
        arguments: &["page", "selector", "x", "y"],
    },
    // Which app is in front, for the page's App Actions to start on.
    RemoteTool {
        tool: Tool::GetForegroundApp,
        arguments: &[],
    },
    // What an app saved in its preferences, read only. No `domain` and no `key`: a browser reads
    // the app's own preferences and its app groups, as the Mac's sheet does.
    RemoteTool {
        tool: Tool::GetUserDefaults,
        arguments: &["bundle_id", "format"],
    },
    // An app's own data container, read only: no `group` and no `destination`, so a browser
    // names neither another container nor a place on this Mac.
    RemoteTool {
        tool: Tool::ListAppFiles,
        arguments: &["bundle_id", "path", "limit", "format"],
    },
    RemoteTool {
        tool: Tool::ReadAppFile,
        arguments: &["bundle_id", "path"],
    },
    // The page's view inspector: reading an app's UIKit views through LookinServer. Changing a
    // view (`lookin_modify_view`) asks first, so it is not here; the inspector filters its own
    // copy of the hierarchy rather than calling `lookin_find_views`.
    RemoteTool {
        tool: Tool::LookinStatus,
        arguments: &["format"],
    },
    RemoteTool {
        tool: Tool::LookinHierarchy,
        arguments: &[
            "bundle_id",
            "include_hidden",
            "include_text",
            "limit",
            "format",
        ],
    },
    RemoteTool {
        tool: Tool::LookinViewAttributes,
        arguments: &["bundle_id", "id", "format"],
    },
    RemoteTool {
        tool: Tool::LookinViewImage,
        arguments: &["bundle_id", "id", "ids", "include_subviews", "format"],
    },
    // Network capture: offered only when the host allows it (see the module documentation).
    RemoteTool {
        tool: Tool::NetworkStatus,
        arguments: &["format"],
    },
    RemoteTool {
        tool: Tool::NetworkRequests,
        arguments: &[
            "url_contains",
            "method",
            "status",
            "after_id",
            "before_id",
            "changed_after",
            "limit",
            "format",
        ],
    },
    RemoteTool {
        tool: Tool::NetworkRequest,
        arguments: &["id", "body", "max_body_bytes", "curl", "format"],
    },
    RemoteTool {
        tool: Tool::NetworkStart,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::NetworkStop,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::NetworkClear,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::NetworkSetConditions,
        arguments: &[
            "preset",
            "latency_ms",
            "download_kbps",
            "upload_kbps",
            "failure_percent",
            "offline",
            "hosts",
        ],
    },
    // A running emulator's snapshots: list and save only (see the module documentation).
    RemoteTool {
        tool: Tool::ListEmulatorSnapshots,
        arguments: &["format"],
    },
    RemoteTool {
        tool: Tool::SaveEmulatorSnapshot,
        arguments: &["name"],
    },
    // Send Clipboard and Get Clipboard: see the module documentation.
    RemoteTool {
        tool: Tool::PasteText,
        arguments: &["text", "insert"],
    },
    RemoteTool {
        tool: Tool::GetPasteboard,
        arguments: &[],
    },
    // Visual reviews: list, read, and save/edit/delete reviews from the browser's Review mode.
    RemoteTool {
        tool: Tool::ListReviews,
        arguments: &["open_only", "limit", "format"],
    },
    RemoteTool {
        tool: Tool::GetReview,
        arguments: &[
            "id",
            "include_images",
            "raw_screens",
            "screens_only",
            "format",
        ],
    },
    RemoteTool {
        tool: Tool::SaveReview,
        arguments: &[
            "device_registration",
            "review_id",
            "edit_token",
            "remove",
            "note_status",
            "request_id",
            "outcome",
            "prompt",
            "title",
            "notes",
            "context",
            "format",
        ],
    },
];

// Camera approval depends on the source. Remote camera calls are checked below before
// they reach ToolSession, which still applies Mac-camera approval to other callers.
// `network_start` is answered by the host's network-capture setting, `open_url` and
// `set_tether_setting` by pairing, and `delete_simulator`, `wipe_emulator_data`, `erase_device`
// and `build_shared_cache` by the page's own confirmation (see `RemoteTools::call`). App removal and data resets still ask.
fn may_offer(tool: Tool) -> bool {
    !tool.needs_approval()
        || asks_the_person(tool.name())
        || matches!(
            tool,
            Tool::SetCameraFeed
                | Tool::OpenUrl
                | Tool::NetworkStart
                | Tool::SetTetherSetting
                | Tool::SetRadio
                | Tool::SimulateBiometric
                | Tool::ListNotifications
                | Tool::ClearNotifications
                | Tool::EraseSimulator
                | Tool::DeleteSimulator
                | Tool::WipeEmulatorData
                | Tool::EraseDevice
                | Tool::BuildSharedCache
                | Tool::PasteText
                | Tool::GetPasteboard
        )
}

/// Whether a remote client's call to the tool named `name` is put to the person at the host. A
/// host gives such a call time for the answer, and withdraws it when the client goes away.
pub fn asks_the_person(name: &str) -> bool {
    name == Tool::UninstallApp.name() || name == Tool::ClearAppData.name()
}

/// Every listed tool: [`REMOTE_TOOLS`], then [`REMOTE_HOST_TOOLS`].
fn all_remote_tools() -> impl Iterator<Item = &'static RemoteTool> {
    REMOTE_TOOLS.iter().chain(REMOTE_HOST_TOOLS.iter())
}

/// The listed tool called `name`.
pub fn remote_tool(name: &str) -> Option<&'static RemoteTool> {
    all_remote_tools().find(|spec| spec.name() == name && may_offer(spec.tool))
}

/// Checks a simulator name a remote client gave: 1 to [`MAX_REMOTE_SIMULATOR_NAME`] characters
/// of letters, digits, single spaces and `- _ . , ( ) ' ’ +`, with no space at either end, and at
/// least one letter A to Z or digit. That covers every device type's own name ("iPad Pro 13-inch
/// (M5)", "iPhone Xʀ") and keeps out control, invisible and direction-changing characters that
/// could make a name in Tether's window read as something else. The ASCII letter or digit is what
/// an Android emulator's AVD ID is made from: a name without one has no AVD ID (Tether's sheet on
/// the Mac refuses it too), so it is refused for every platform.
pub fn check_remote_simulator_name(name: &str) -> Result<(), String> {
    check_browser_name(name, "simulator")
}

/// Checks a snapshot name a remote client gave, by the rule for a simulator's
/// ([`check_remote_simulator_name`]). `save_emulator_snapshot` then checks its own rule too
/// (`crate::snapshot::check_snapshot_name`), which also refuses a leading dot and the emulator's
/// Quick Boot snapshot.
pub fn check_remote_snapshot_name(name: &str) -> Result<(), String> {
    check_browser_name(name, "snapshot")
}

/// The rule for a name made from a browser; `what` is the thing named, for the messages.
fn check_browser_name(name: &str, what: &str) -> Result<(), String> {
    let count = name.chars().count();
    if count == 0 || name.trim().is_empty() {
        return Err(format!("A {what} needs a name."));
    }
    if count > MAX_REMOTE_SIMULATOR_NAME {
        return Err(format!(
            "A {what} name made from a browser can be at most {MAX_REMOTE_SIMULATOR_NAME} characters long."
        ));
    }
    if name.trim() != name || name.contains("  ") {
        return Err(format!(
            "A {what} name cannot start or end with a space or have two spaces in a row."
        ));
    }
    if let Some(bad) = name.chars().find(|c| {
        !(c.is_alphanumeric()
            || matches!(
                c,
                ' ' | '-' | '_' | '.' | ',' | '(' | ')' | '\'' | '’' | '+'
            ))
    }) {
        let shown = if bad.is_ascii_graphic() {
            format!("\"{bad}\"")
        } else {
            format!("U+{:04X}", bad as u32)
        };
        return Err(format!(
            "A {what} name can hold letters, digits, spaces and - _ . , ( ) ' + only, not {shown}."
        ));
    }
    if !name.chars().any(|c| c.is_ascii_alphanumeric()) {
        return Err(format!(
            "A {what} name needs at least one letter from A to Z or a digit from 0 to 9."
        ));
    }
    Ok(())
}

impl Tool {
    /// The browser tracks ownership and cleanup of these resources by the device ID it sent.
    pub(super) fn requires_exact_browser_id(self) -> bool {
        self.is_network() || matches!(self, Self::StartRecording | Self::StopRecording)
    }
}

/// Checks a remote call against the list and returns the tool and the arguments to run it with:
/// the client's own, after checking each is allowed, and `device`.
pub fn remote_arguments(
    name: &str,
    device_id: &str,
    arguments_json: &str,
) -> Result<(&'static RemoteTool, Map<String, Value>), ToolFailure> {
    let Some(spec) = remote_tool(name) else {
        return Err(ToolFailure::Invalid(format!(
            "\"{}\" is not one of the tools a browser may call.",
            name.chars().take(64).collect::<String>()
        )));
    };
    if arguments_json.len() > MAX_ARGUMENTS_BYTES {
        return Err(ToolFailure::Invalid(format!(
            "{name}: the arguments are larger than {} KB.",
            MAX_ARGUMENTS_BYTES / 1024
        )));
    }
    // Automatic cleanup uses the exact browser key. Do not let trimming or
    // name resolution start a capture that its matching cleanup cannot find.
    if spec.tool.requires_exact_browser_id() && device_id != device_id.trim() {
        return Err(ToolFailure::Invalid(
            "Select the exact device ID for recording or network capture.".into(),
        ));
    }
    let device_id = device_id.trim();
    if spec.takes_device() {
        if device_id.is_empty() || device_id.len() > MAX_DEVICE_ID {
            return Err(ToolFailure::Invalid(format!("{name}: no device given.")));
        }
    } else if !device_id.is_empty() {
        return Err(ToolFailure::Invalid(format!(
            "{name} acts on the Mac, not on a device: the call must name no device."
        )));
    }
    let mut arguments = if arguments_json.trim().is_empty() {
        Map::new()
    } else {
        match serde_json::from_str::<Value>(arguments_json) {
            Ok(Value::Object(object)) => object,
            Ok(_) => {
                return Err(ToolFailure::Invalid(format!(
                    "{name}: the arguments must be a JSON object."
                )));
            }
            Err(_) => {
                return Err(ToolFailure::Invalid(format!(
                    "{name}: the arguments are not valid JSON."
                )));
            }
        }
    };
    if let Some(key) = arguments
        .keys()
        .find(|key| !spec.arguments.contains(&key.as_str()))
    {
        return Err(ToolFailure::Invalid(format!(
            "{name}: a browser cannot pass \"{}\".",
            key.chars().take(64).collect::<String>()
        )));
    }
    if spec.tool == Tool::SaveReview
        && !arguments
            .get("device_registration")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty() && s.len() <= 128)
    {
        return Err(ToolFailure::Invalid(
            "Reload the browser page to submit a review for this device.".into(),
        ));
    }
    // The same review number may already belong to a different submission.
    if spec.tool == Tool::SaveReview
        && (arguments.contains_key("review_id")
            || arguments.contains_key("note_status")
            || arguments.get("remove") == Some(&Value::Bool(true)))
        && !["review_id", "edit_token"].iter().all(|key| {
            arguments
                .get(*key)
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
        })
    {
        return Err(ToolFailure::Invalid(
            "save_review: reopen the saved review to supply its review_id and edit_token.".into(),
        ));
    }
    // The Type Text box uses plain input. Only explicit hardware layouts have this limit.
    if spec.tool == Tool::TypeText
        && arguments.contains_key("layout")
        && (arguments.get("layout").and_then(Value::as_str).is_none()
            || !arguments
                .get("text")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty() && s.chars().count() <= 500))
    {
        return Err(ToolFailure::Invalid(
            "type_text: choose a hardware layout and give 1 to 500 characters.".into(),
        ));
    }
    // Browser clients do not publish AX refs. Never borrow another caller's snapshot.
    if matches!(spec.tool, Tool::Drag | Tool::Scroll)
        && ["from", "to", "until", "inside"]
            .iter()
            .filter_map(|k| arguments.get(*k))
            .any(|target| {
                target.get("ref").is_some()
                    || target.as_str().is_some_and(crate::ax_refs::is_element_ref)
            })
    {
        return Err(ToolFailure::Invalid(format!(
            "{name}: select the element by label or identifier in the browser."
        )));
    }
    if spec.tool == Tool::SetCameraFeed {
        if let Some(source) = arguments.get("source")
            && !matches!(source.as_str(), Some("placeholder" | "off"))
        {
            return Err(ToolFailure::Invalid(
                "set_camera_feed: a browser may only select placeholder or off.".into(),
            ));
        }
        if let Some(mirror) = arguments.get("mirror")
            && !matches!(mirror.as_str(), Some("auto" | "on" | "off"))
        {
            return Err(ToolFailure::Invalid(
                "set_camera_feed: mirroring must be auto, on or off.".into(),
            ));
        }
    }
    if spec.tool == Tool::SystemAction
        && !arguments
            .get("action")
            .and_then(Value::as_str)
            .is_some_and(|action| REMOTE_SYSTEM_ACTIONS.contains(&action))
    {
        return Err(ToolFailure::Invalid(
            "system_action: a browser may only open Control Center, Notification Center or Spotlight, shake the device or touch its fingerprint sensor."
                .into(),
        ));
    }
    if spec.tool == Tool::OpenUrl
        && let Some(Value::String(url)) = arguments.get("url")
        && url
            .split_once(':')
            .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("file"))
    {
        return Err(ToolFailure::Invalid(
            "open_url: a browser cannot open a file: address.".into(),
        ));
    }
    // A missing name, or one that is not text, is left to the tool's own parsing to report.
    if matches!(
        spec.tool,
        Tool::CreateSimulator
            | Tool::RenameSimulator
            | Tool::EditEmulator
            | Tool::CloneSimulator
            | Tool::DuplicateEmulator
    ) && let Some(Value::String(simulator)) = arguments.get("name")
    {
        check_remote_simulator_name(simulator)
            .map_err(|reason| ToolFailure::Invalid(format!("{name}: {reason}")))?;
    }
    if spec.tool == Tool::SaveEmulatorSnapshot
        && let Some(Value::String(snapshot)) = arguments.get("name")
    {
        check_remote_snapshot_name(snapshot)
            .map_err(|reason| ToolFailure::Invalid(format!("save_emulator_snapshot: {reason}")))?;
    }
    if spec.takes_device() {
        arguments.insert("device".into(), Value::String(device_id.to_owned()));
    }
    Ok((spec, arguments))
}

/// What a remote client is told when it calls a network tool the host does not allow.
pub const NETWORK_CAPTURE_OFF: &str = "Network capture in the browser is turned off on the Mac (Settings > Remote > Allow Network Capture in the Browser).";

/// One browser call's host-side record. Its result may arrive too late to answer the
/// browser, but the session still needs to know exactly what it has to stop.
#[derive(Default)]
pub struct RemoteWork {
    dispatched: AtomicBool,
    dispatching: AtomicBool,
    pub(super) recording: OnceLock<String>,
    pub(super) capture: OnceLock<u64>,
}

impl RemoteWork {
    /// Whether this call reached the recorder or proxy. A failed setup can
    /// leave a route to restore without returning a capture ID.
    pub fn dispatched(&self) -> bool {
        self.dispatched.load(Ordering::Acquire)
    }

    pub fn recording(&self) -> Option<String> {
        self.recording.get().cloned()
    }

    pub fn capture_id(&self) -> Option<u64> {
        self.capture.get().copied()
    }

    /// Dropping the future that waits for a Swift callback does not stop the host operation.
    /// Keep the browser's work ticket until a dispatched start or stop has actually returned.
    pub(super) async fn dispatch<T>(
        &self,
        operation: impl std::future::Future<Output = T>,
    ) -> Result<T, ToolFailure> {
        if crate::device::current_cancellation().is_some_and(|token| token.is_cancelled()) {
            return Err(ToolFailure::Cancelled);
        }
        self.dispatched.store(true, Ordering::Release);
        self.dispatching.store(true, Ordering::Release);
        let result = operation.await;
        self.dispatching.store(false, Ordering::Release);
        Ok(result)
    }
}

/// Runs remote clients' calls on one tool host.
pub struct RemoteTools {
    host: Arc<ToolHost>,
    /// Whether the `network_*` tools are offered: the person's second consent, off unless the host turns it on.
    network_capture: bool,
    /// Network requests, log entries and crash reports are limited to this session: see
    /// [`RemoteTools::with_session_since`].
    session_since: Option<SystemTime>,
}

impl RemoteTools {
    /// Remote tools without network capture.
    pub fn new(host: Arc<ToolHost>) -> Self {
        Self {
            host,
            network_capture: false,
            session_since: None,
        }
    }

    /// Offers and runs the listed `network_*` tools too, when `allowed`.
    pub fn with_network_capture(mut self, allowed: bool) -> Self {
        self.network_capture = allowed;
        self
    }

    /// Shows and counts only network requests, logs and reports from this session. Set
    /// `since` to the start of the browser's session on the
    /// device, so a person never reads what the session before theirs recorded.
    pub fn with_session_since(mut self, since: Option<SystemTime>) -> Self {
        self.session_since = since;
        self
    }

    fn allows(&self, tool: Tool) -> bool {
        self.host.offers(tool) && may_offer(tool) && (self.network_capture || !tool.is_network())
    }

    /// The listed tools this host offers.
    pub fn tools(&self) -> Vec<&'static RemoteTool> {
        all_remote_tools()
            .filter(|spec| self.allows(spec.tool))
            .collect()
    }

    /// A session for a browser's call. What it reads (`describe_ui` with refs keeps it as refs)
    /// is its person's: none of it reaches an agent as a ref, a tap hint or a diff's baseline.
    fn persons_session(&self, client: AgentClient) -> ToolSession {
        let mut session = ToolSession::new(Arc::clone(&self.host), client);
        session.reads_for_person();
        session
    }

    /// Runs one call for `client`. It is cancelled, and fails, when `cancel` fires or after
    /// `timeout`.
    pub async fn call(
        &self,
        client: AgentClient,
        device_id: &str,
        name: &str,
        arguments_json: &str,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<ToolOutput, ToolFailure> {
        self.call_with_capture_id(client, device_id, name, arguments_json, timeout, cancel)
            .await
            .map(|(output, _)| output)
    }

    /// Like [`Self::call`], with a host-only receipt for a capture started or observed
    /// by this call. Only the tool output is for the browser.
    pub async fn call_with_capture_id(
        &self,
        client: AgentClient,
        device_id: &str,
        name: &str,
        arguments_json: &str,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<(ToolOutput, Option<u64>), ToolFailure> {
        let work = Arc::new(RemoteWork::default());
        let output = self
            .call_tracking(
                client,
                device_id,
                name,
                arguments_json,
                timeout,
                cancel,
                work.clone(),
            )
            .await?;
        Ok((output, work.capture_id()))
    }

    /// As above, retaining the host receipt even if the response was withdrawn.
    /// The caller supplies a fresh receipt for this call only.
    #[allow(clippy::too_many_arguments)]
    pub async fn call_tracking(
        &self,
        client: AgentClient,
        device_id: &str,
        name: &str,
        arguments_json: &str,
        timeout: Duration,
        cancel: CancellationToken,
        work: Arc<RemoteWork>,
    ) -> Result<ToolOutput, ToolFailure> {
        let (spec, arguments) = remote_arguments(name, device_id, arguments_json)?;
        if spec.tool.is_network() && !self.network_capture {
            return Err(ToolFailure::Invalid(NETWORK_CAPTURE_OFF.into()));
        }
        if !self.allows(spec.tool) {
            return Err(ToolFailure::Invalid(format!(
                "{name} is not available in this Tether."
            )));
        }
        // Held until the call ends, so calls running at once count against the limit too.
        let creating = if matches!(
            spec.tool,
            Tool::CreateSimulator | Tool::CloneSimulator | Tool::DuplicateEmulator
        ) {
            let existing: Vec<String> = self
                .host
                .registry
                .devices(false)
                .await
                .into_iter()
                .map(|device| device.id)
                .collect();
            Some(self.host.remote_simulators.reserve(&client.id, &existing)?)
        } else {
            None
        };
        let saving = if spec.tool == Tool::SaveEmulatorSnapshot {
            Some(self.reserve_snapshot(&client, device_id).await?)
        } else {
            None
        };
        let mut session = self.persons_session(client);
        if matches!(
            spec.tool,
            Tool::StartRecording
                | Tool::StopRecording
                | Tool::NetworkStart
                | Tool::NetworkStop
                | Tool::NetworkStatus
        ) {
            session.remote_work = Some(work.clone());
        }
        // Use the descriptor the session actually resolves. Checking a name here and
        // resolving it again later could select a different device after a rename.
        if matches!(
            spec.tool,
            Tool::SetRadio | Tool::SetTimeZone | Tool::ClearAppData
        ) {
            session.restrict_to_virtual_devices();
        }
        if matches!(
            spec.tool,
            Tool::SetRadio | Tool::SimulateBiometric | Tool::ListNotifications
        ) {
            session.confirmed_by_caller(spec.tool);
        }
        // The page reads a simulator's Slim and Shared Cache rows by itself while its Info tab
        // is open, every few seconds while a build runs: not something to list as activity.
        if spec.tool == Tool::DescribeSimulator {
            session.leave_out_of_activity();
        }
        // The page's Restart as Slim (or Full) Simulator is the person's choice, kept as the Mac
        // keeps it.
        if spec.tool == Tool::RestartDevice {
            session.remember_slim_choice();
        }
        // A browser cannot open a file on this Mac, so a file it reads comes with the answer.
        session.return_app_files();
        if let Some(since) = self.session_since {
            session.show_session_since(since);
        }
        if spec.tool == Tool::NetworkStart {
            // The device must be one Tether routes itself; a phone is set up from the Mac.
            let device = self
                .host
                .registry
                .resolve(Some(device_id))
                .await
                .map_err(|error| ToolFailure::Failed(error.to_string()))?;
            if device.kind == DeviceKind::Physical {
                return Err(ToolFailure::Invalid(format!(
                    "network_start: a browser may start capture only on a simulator or an emulator. Start it for {} on the host Mac, from the Network tab of Tether or with `tether network start`.",
                    device.name
                )));
            }
            session.allow_without_asking(Tool::NetworkStart);
        }
        if spec.tool == Tool::OpenUrl {
            // The browser's person typed the address: see the module documentation.
            session.allow_without_asking(Tool::OpenUrl);
        }
        // The person at the browser pressed Send Clipboard or Get Clipboard (see the module
        // documentation). `paste_text` is asked about every time, which an answer for the session
        // never covers, so it is confirmed by the caller like the page's own confirmations.
        if spec.tool == Tool::PasteText {
            session.confirmed_by_caller(Tool::PasteText);
        }
        if spec.tool == Tool::GetPasteboard {
            session.allow_without_asking(Tool::GetPasteboard);
        }
        if spec.tool == Tool::SetTetherSetting {
            // Pairing is the browser's consent. Only the session made for this one call is
            // allowed, so an agent's call still asks; which keys are reachable is decided by the
            // tool's own parsing, as for an agent.
            session.allow_without_asking(Tool::SetTetherSetting);
        }
        // The page asked its person with the Mac's own words, so the person at the Mac is not
        // asked again (a shared-cache build erases nothing, but is confirmed the same way). Only this call's session is allowed, so an agent's call still asks; the
        // tool still refuses a real device and a running emulator before anything is erased.
        let erasing = matches!(
            spec.tool,
            Tool::DeleteSimulator
                | Tool::WipeEmulatorData
                | Tool::EraseDevice
                | Tool::EraseSimulator
                | Tool::ClearNotifications
                | Tool::BuildSharedCache
        );
        if erasing {
            session.confirmed_by_caller(spec.tool);
        }
        // The id the call resolves to, to stop counting a deleted device against the limit.
        let deleting = if spec.tool == Tool::DeleteSimulator {
            self.host
                .registry
                .resolve(Some(device_id))
                .await
                .ok()
                .map(|device| device.id)
        } else {
            None
        };
        let result = {
            let call = with_cancellation(cancel.clone(), session.call(spec.name(), &arguments));
            tokio::pin!(call);
            tokio::select! {
                result = &mut call => result,
                _ = tokio::time::sleep(timeout) => {
                    cancel.cancel();
                    if work.dispatching.load(Ordering::Acquire) {
                        let _ = call.await;
                    }
                    let after = super::session::describe_duration(timeout);
                    Err(ToolFailure::Failed(timed_out(spec.tool, name, &after)))
                }
            }
        };
        if let (Some(reservation), Ok(output)) = (creating, &result)
            && !output.is_error
            && let Some(Content::Text(text)) = output.content.first()
            && let Some(id) = super::simulators::created_simulator_id(text)
        {
            reservation.record(id);
        }
        if let (Some(id), Ok(output)) = (deleting, &result)
            && !output.is_error
        {
            self.host.remote_simulators.forget(&id);
        }
        if let (Some(reservation), Ok(output)) = (saving, &result)
            && !output.is_error
            && let Some(Content::Text(text)) = output.content.first()
            && let Some(id) = super::snapshots::saved_snapshot_id(text)
        {
            reservation.record(id);
        }
        let output = match (spec.tool, result) {
            (Tool::TypeText, Ok(output))
                if !output.is_error && arguments.contains_key("layout") =>
            {
                Ok(ToolOutput::text("Sent hardware keystrokes."))
            }
            (Tool::StartRecording | Tool::StopRecording, Ok(output)) if !output.is_error => {
                let device = self
                    .host
                    .registry
                    .resolve(Some(device_id))
                    .await
                    .map_err(|error| ToolFailure::Failed(error.to_string()))?;
                Ok(recording_answer(spec.tool, &device.name, &output))
            }
            // The person who said no is at the host, not at the browser that reads this.
            (Tool::UninstallApp, Err(ToolFailure::Denied(_))) => Err(ToolFailure::Denied(
                "The uninstall was declined on the host Mac.".into(),
            )),
            (_, result) => result,
        }?;
        Ok(output)
    }

    /// Installs an app file a paired browser uploaded, which the host keeps at `staged_path`
    /// under the file's own name. This is the one remote request put to the person at the host:
    /// it runs `install_app` as an agent's call does, with the same question, the same answers
    /// and the same `--allow`. `cancel` withdraws the question; an install that has started
    /// finishes. What comes back names the file, never the folder it was kept in.
    pub async fn install_uploaded_app(
        &self,
        client: AgentClient,
        device_id: &str,
        staged_path: &str,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<ToolOutput, ToolFailure> {
        let session = self.persons_session(client);
        Self::install_staged(&session, device_id, staged_path, Some(timeout), cancel).await
    }

    /// Installs a build of the fleet library on a held device, and answers within
    /// [`FLEET_INSTALL_LIMIT`]. The question for the person at the Mac and the device's own
    /// install each have their limit: a person who takes long to answer leaves the install at
    /// least a minute, and one who answers soon all of [`FLEET_INSTALL_DEVICE_LIMIT`]. An install
    /// that meets its limit is cancelled. The second value says whether it may still go on.
    /// `lab` is the lab's word on a real phone, as in [`ToolSession::pin_device`]. The caller
    /// has the app recorded first ([`crate::lab::HeldPhones::installing`]).
    pub async fn install_fleet_build(
        &self,
        client: AgentClient,
        device_id: &str,
        lease: Arc<dyn crate::device_holds::DeviceHolds>,
        lab: Option<Arc<dyn crate::lab::HeldPhones>>,
        staged_path: &str,
        cancel: CancellationToken,
    ) -> (Result<ToolOutput, ToolFailure>, DeviceEnd) {
        let session = ToolSession::new(Arc::clone(&self.host), client)
            .pin_device(device_id.to_owned(), lease, lab)
            .asks_within(FLEET_INSTALL_QUESTION_LIMIT);
        let stop_at = tokio::time::Instant::now() + FLEET_INSTALL_LIMIT - FLEET_INSTALL_STOP;
        let limit = async {
            let reached = tokio::time::timeout_at(stop_at, session.reaches_device()).await;
            if reached.is_ok() {
                let device = tokio::time::Instant::now() + FLEET_INSTALL_DEVICE_LIMIT;
                tokio::time::sleep_until(device.min(stop_at)).await;
            }
        };
        let call = Self::install_staged(&session, device_id, staged_path, None, cancel.clone());
        tokio::pin!(call);
        let result = tokio::select! {
            biased;
            result = &mut call => result,
            () = limit => {
                cancel.cancel();
                // The install may end just now, or say how it was stopped.
                match tokio::time::timeout(FLEET_INSTALL_STOP, call).await {
                    Ok(Err(ToolFailure::Cancelled)) | Err(_) => Err(ToolFailure::Failed(
                        "The install did not end in time and was stopped.".into(),
                    )),
                    Ok(result) => result,
                }
            }
        };
        let end = device_end(&session, &result, cancel.is_cancelled());
        (result, end)
    }

    /// As [`Self::install_fleet_build`], for a build among a hold's files. It returns only once
    /// the device is done with the install, also after a cancel: the hold must not pass the
    /// device on before. The question for the person at the Mac and the device's own install
    /// each end at their own limit, so a late answer does not shorten the install. The second
    /// value says whether the install may still go on after that.
    pub async fn install_lease_build(
        &self,
        client: AgentClient,
        device_id: &str,
        lease: Arc<dyn crate::device_holds::DeviceHolds>,
        staged_path: &str,
        cancel: CancellationToken,
    ) -> (Result<ToolOutput, ToolFailure>, DeviceEnd) {
        let session = ToolSession::new(Arc::clone(&self.host), client)
            .pin_virtual_device(device_id.to_owned(), lease);
        let result =
            Self::install_staged(&session, device_id, staged_path, None, cancel.clone()).await;
        let end = device_end(&session, &result, cancel.is_cancelled());
        (result, end)
    }

    /// Restarts a held device with the fleet build its hold installed, as one action with one
    /// question to the person at the Mac: see [`ToolSession::restart_with_build`]. Cancelling
    /// withdraws the question or stops before the next step; a restart already under way still
    /// finishes.
    #[allow(clippy::too_many_arguments)]
    pub async fn restart_fleet_build(
        &self,
        client: AgentClient,
        device_id: &str,
        lease: Arc<dyn crate::device_holds::DeviceHolds>,
        staged_path: &str,
        app: &str,
        settings: &Map<String, Value>,
        cancel: CancellationToken,
    ) -> Result<ToolOutput, super::session::BuildRestartFailure> {
        let session = ToolSession::new(Arc::clone(&self.host), client)
            .pin_virtual_device(device_id.to_owned(), lease);
        with_cancellation(
            cancel,
            session.restart_with_build(staged_path, app, settings),
        )
        .await
    }

    /// Clears the data of `app` on a held lab phone by uninstalling it and installing
    /// `staged_path` again, with one question to the person at the Mac: see
    /// [`ToolSession::reinstall_build`]. It answers within [`FLEET_INSTALL_LIMIT`], and leaves
    /// the two steps at least a minute after the question.
    #[allow(clippy::too_many_arguments)]
    pub async fn reinstall_fleet_build(
        &self,
        client: AgentClient,
        device_id: &str,
        lease: Arc<dyn crate::device_holds::DeviceHolds>,
        lab: Arc<dyn crate::lab::HeldPhones>,
        staged_path: &str,
        app: &str,
        cancel: CancellationToken,
    ) -> Result<ToolOutput, super::session::ReinstallFailure> {
        let until = tokio::time::Instant::now() + FLEET_INSTALL_LIMIT - FLEET_INSTALL_STOP;
        let session = ToolSession::new(Arc::clone(&self.host), client)
            .pin_device(device_id.to_owned(), lease, Some(lab))
            .asks_within(FLEET_INSTALL_QUESTION_LIMIT);
        with_cancellation(cancel, session.reinstall_build(staged_path, app, until)).await
    }

    async fn install_staged(
        session: &ToolSession,
        device_id: &str,
        staged_path: &str,
        timeout: Option<Duration>,
        cancel: CancellationToken,
    ) -> Result<ToolOutput, ToolFailure> {
        if !session.offers(Tool::InstallApp) {
            return Err(ToolFailure::Invalid(
                "Installing apps is not available in this Tether.".into(),
            ));
        }
        let arguments = Map::from_iter([
            ("device".to_owned(), Value::String(device_id.to_owned())),
            ("path".to_owned(), Value::String(staged_path.to_owned())),
        ]);
        session.installs_sent_file(staged_path);
        let call = with_cancellation(
            cancel.clone(),
            session.call(Tool::InstallApp.name(), &arguments),
        );
        let Some(timeout) = timeout else {
            return install_answer(call.await, staged_path);
        };
        let result = tokio::select! {
            result = call => result,
            _ = tokio::time::sleep(timeout) => {
                cancel.cancel();
                Err(ToolFailure::Failed(format!(
                    "The install took longer than {} and was stopped.",
                    super::session::describe_duration(timeout)
                )))
            }
        };
        install_answer(result, staged_path)
    }

    /// Lets `client` save one more snapshot on the device it named, counting the snapshots it
    /// saved that are still there.
    async fn reserve_snapshot(
        &self,
        client: &AgentClient,
        device_id: &str,
    ) -> Result<SnapshotReservation<'_>, ToolFailure> {
        let registry = &self.host.registry;
        let device = registry
            .resolve(Some(device_id))
            .await
            .map_err(|error| ToolFailure::Failed(error.to_string()))?;
        let devices: Vec<String> = registry
            .devices(false)
            .await
            .into_iter()
            .map(|device| device.id)
            .collect();
        // The device's snapshots now, when it can say; a stopped one is refused by the tool.
        let existing = if device.state == crate::model::DeviceState::Booted {
            match registry.session(&device.id).await {
                Ok(session) => session
                    .list_emulator_snapshots()
                    .await
                    .ok()
                    .map(|list| list.into_iter().map(|s| s.id).collect::<Vec<_>>()),
                Err(_) => None,
            }
        } else {
            None
        };
        self.host
            .remote_snapshots
            .reserve(&client.id, &device.id, existing.as_deref(), &devices)
    }
}

/// The emulator snapshots each remote client saved, by client id, so that one client cannot fill
/// the Mac's disk: see [`MAX_REMOTE_SNAPSHOTS`]. Kept while Tether runs.
#[derive(Default)]
pub struct RemoteSnapshots {
    state: Mutex<HashMap<String, ClientSnapshots>>,
}

#[derive(Default)]
struct ClientSnapshots {
    /// The device id and snapshot id of each snapshot the client saved.
    made: Vec<(String, String)>,
    /// Calls to `save_emulator_snapshot` running now.
    running: usize,
}

impl RemoteSnapshots {
    /// Lets `client` save one more snapshot on `device` when fewer than [`MAX_REMOTE_SNAPSHOTS`]
    /// of the ones it saved are still on the Mac, counting its calls still running. A snapshot
    /// stops counting when it is not among `existing` (the device's snapshot ids now, when it
    /// could list them) or its device is not among `devices` (the ids on the Mac now).
    pub fn reserve(
        &self,
        client: &str,
        device: &str,
        existing: Option<&[String]>,
        devices: &[String],
    ) -> Result<SnapshotReservation<'_>, ToolFailure> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let entry = state.entry(client.to_owned()).or_default();
        entry.made.retain(|(made_on, id)| {
            devices.contains(made_on)
                && (made_on != device || existing.is_none_or(|ids| ids.contains(id)))
        });
        if entry.made.len() + entry.running >= MAX_REMOTE_SNAPSHOTS {
            return Err(ToolFailure::Failed(format!(
                "This browser has saved {MAX_REMOTE_SNAPSHOTS} emulator snapshots that are still on the Mac, the most it may. Delete some in Tether on the Mac to make room."
            )));
        }
        entry.running += 1;
        Ok(SnapshotReservation {
            owner: self,
            client: client.to_owned(),
            device: device.to_owned(),
        })
    }

    /// How many snapshots `client` saved that it still counts.
    pub fn count(&self, client: &str) -> usize {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.get(client).map_or(0, |entry| entry.made.len())
    }
}

/// One `save_emulator_snapshot` call [`RemoteSnapshots::reserve`] let through; dropping it ends
/// the call.
pub struct SnapshotReservation<'a> {
    owner: &'a RemoteSnapshots,
    client: String,
    device: String,
}

impl SnapshotReservation<'_> {
    /// The call saved the snapshot `id`.
    pub fn record(self, id: &str) {
        let mut state = self.owner.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .entry(self.client.clone())
            .or_default()
            .made
            .push((self.device.clone(), id.to_owned()));
    }
}

impl Drop for SnapshotReservation<'_> {
    fn drop(&mut self) {
        let mut state = self.owner.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = state.get_mut(&self.client) {
            entry.running = entry.running.saturating_sub(1);
        }
    }
}

/// What a remote client is told when a recording starts or stops, in place of the tool's own
/// answer, which names the movie's path on the Mac. `start_recording` says only that the device is
/// recording. `stop_recording` answers with JSON: `message`, a sentence for the person, and `file`,
/// the movie's path, for the host alone: it hands the movie to the browser that made the recording
/// and never passes the path on (see `BrowserRecordings` in TetherRemoteHost).
pub fn recording_answer(tool: Tool, device_name: &str, output: &ToolOutput) -> ToolOutput {
    if tool == Tool::StartRecording {
        return ToolOutput::text(format!("Recording {device_name}."));
    }
    let text = output.joined_text();
    // A recording an agent started with `write_index` stops with a JSON answer.
    let file = match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(answer)) => answer
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_owned),
        _ => text
            .strip_prefix(&format!("Saved the recording of {device_name} to "))
            .and_then(|rest| rest.strip_suffix('.'))
            .filter(|path| path.starts_with('/'))
            .map(str::to_owned),
    };
    let mut answer =
        serde_json::json!({ "message": format!("Saved the recording of {device_name}.") });
    if let Some(file) = file {
        answer["file"] = Value::String(file);
    }
    ToolOutput::text(answer.to_string())
}

/// The simulators each remote client made, by client id, so that one client cannot fill the
/// Mac's disk: see [`MAX_REMOTE_SIMULATORS`]. Kept while Tether runs.
#[derive(Default)]
pub struct RemoteSimulators {
    state: Mutex<HashMap<String, ClientSimulators>>,
}

#[derive(Default)]
struct ClientSimulators {
    /// The ids of the simulators the client made.
    made: Vec<String>,
    /// Calls to `create_simulator` running now.
    running: usize,
}

impl RemoteSimulators {
    /// Lets `client` create one more simulator when fewer than [`MAX_REMOTE_SIMULATORS`] of the
    /// ones it made are still among `existing` (the ids on the Mac now), counting its calls
    /// still running.
    pub fn reserve(
        &self,
        client: &str,
        existing: &[String],
    ) -> Result<SimulatorReservation<'_>, ToolFailure> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let entry = state.entry(client.to_owned()).or_default();
        entry.made.retain(|id| existing.contains(id));
        if entry.made.len() + entry.running >= MAX_REMOTE_SIMULATORS {
            return Err(ToolFailure::Failed(format!(
                "This browser has made {MAX_REMOTE_SIMULATORS} simulators and emulators that are still on the Mac, the most it may. Delete some to make room."
            )));
        }
        entry.running += 1;
        Ok(SimulatorReservation {
            owner: self,
            client: client.to_owned(),
        })
    }

    /// Stops counting the simulator or emulator `id` for whichever client made it: it was deleted.
    pub fn forget(&self, id: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for entry in state.values_mut() {
            entry.made.retain(|made| made != id);
        }
    }

    /// How many simulators `client` made that it still counts.
    pub fn count(&self, client: &str) -> usize {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.get(client).map_or(0, |entry| entry.made.len())
    }
}

/// One `create_simulator` call [`RemoteSimulators::reserve`] let through; dropping it ends the
/// call.
pub struct SimulatorReservation<'a> {
    owner: &'a RemoteSimulators,
    client: String,
}

impl SimulatorReservation<'_> {
    /// The call made the simulator `id`.
    pub fn record(self, id: &str) {
        let mut state = self.owner.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .entry(self.client.clone())
            .or_default()
            .made
            .push(id.to_owned());
    }
}

impl Drop for SimulatorReservation<'_> {
    fn drop(&mut self) {
        let mut state = self.owner.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = state.get_mut(&self.client) {
            entry.running = entry.running.saturating_sub(1);
        }
    }
}

/// What a browser is told about installing its upload: the tool's own answer, in words for
/// someone who is not at the host and without the host's folder for the upload.
fn install_answer(
    result: Result<ToolOutput, ToolFailure>,
    staged_path: &str,
) -> Result<ToolOutput, ToolFailure> {
    let scrub = |message: String| without_folder(message, staged_path);
    match result {
        Ok(mut output) => {
            for content in &mut output.content {
                if let Content::Text(text) = content {
                    *text = scrub(std::mem::take(text));
                }
            }
            Ok(output)
        }
        Err(ToolFailure::Denied(_)) => Err(ToolFailure::Denied(
            "The install was declined on the host Mac.".into(),
        )),
        Err(ToolFailure::Failed(message)) if message.starts_with(NOBODY_HERE_PREFIX) => {
            Err(ToolFailure::Failed(INSTALL_NOBODY_TO_ASK.into()))
        }
        Err(ToolFailure::Failed(message)) => Err(ToolFailure::Failed(scrub(message))),
        Err(ToolFailure::Invalid(message)) => Err(ToolFailure::Invalid(scrub(message))),
        Err(ToolFailure::Cancelled) => Err(ToolFailure::Cancelled),
    }
}

/// Why a remote install did not run when nobody at the host Mac could approve it. A fleet Mac
/// matches it to tell the fleet client so.
pub const INSTALL_NOBODY_TO_ASK: &str = "Nobody at the host Mac could be asked, so the app was not installed. Run `tether serve` in a terminal you watch, or start it with `--allow install_app`.";

/// What the answer to a restart or an erase that outlived its call ends with. The browser page
/// matches this, not the sentence before it, which may be reworded.
pub const STILL_RUNNING_CODE: &str = "[still-running]";

/// Why a call that ran for `after` is answered before it ended.
fn timed_out(tool: Tool, name: &str, after: &str) -> String {
    // These two run as a task of their own (`lifecycle`), which nothing stops.
    if matches!(tool, Tool::RestartDevice | Tool::EraseDevice) {
        format!(
            "{name} took longer than {after}. Tether is still at it; the device list shows when the device is back. {STILL_RUNNING_CODE}"
        )
    } else {
        format!("{name} took longer than {after} and was stopped.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_call_that_goes_on_says_so_in_code() {
        for tool in [Tool::RestartDevice, Tool::EraseDevice] {
            let answer = timed_out(tool, tool.name(), "6 minutes");
            assert!(answer.ends_with(STILL_RUNNING_CODE), "{answer}");
            // Pages from before the code know the answer by these words.
            assert!(answer.contains("took longer than"), "{answer}");
        }
        let stopped = timed_out(Tool::ReadLogs, "read_logs", "60 seconds");
        assert!(!stopped.contains(STILL_RUNNING_CODE), "{stopped}");
        assert!(stopped.contains("was stopped"), "{stopped}");
    }

    #[test]
    fn an_install_nobody_could_approve_gives_the_sentence_a_fleet_mac_matches() {
        let answer = install_answer(
            Err(ToolFailure::Failed(format!(
                "{NOBODY_HERE_PREFIX} at /var/folders/x/TetherApp-1/Sample.apk"
            ))),
            "/var/folders/x/TetherApp-1/Sample.apk",
        );
        assert_eq!(
            answer,
            Err(ToolFailure::Failed(INSTALL_NOBODY_TO_ASK.into()))
        );
    }

    #[test]
    fn an_install_answer_keeps_the_upload_folder_out() {
        let staged = "/var/folders/x/TetherApp-1/Sample.apk";
        let failed = install_answer(
            Err(ToolFailure::Failed(
                "adb: failed to install /private/var/folders/x/TetherApp-1/Sample.apk (also /var/folders/x/TetherApp-1/Sample.apk)"
                    .into(),
            )),
            staged,
        );
        assert_eq!(
            failed,
            Err(ToolFailure::Failed(
                "adb: failed to install Sample.apk (also Sample.apk)".into()
            ))
        );
    }

    #[test]
    fn the_list_holds_no_tool_that_asks_erases_or_reaches_further() {
        for spec in REMOTE_TOOLS {
            assert!(may_offer(spec.tool), "{} asks first", spec.name());
            // The tools that erase data are listed on purpose: see the module documentation.
            assert!(
                !spec.tool.erases_data()
                    || matches!(
                        spec.tool,
                        Tool::DeleteSimulator
                            | Tool::WipeEmulatorData
                            | Tool::EraseDevice
                            | Tool::EraseSimulator
                            | Tool::UninstallApp
                            | Tool::ClearAppData
                            | Tool::ClearNotifications
                    ),
                "{} erases data",
                spec.name()
            );
            assert!(
                (!spec.tool.is_webview()
                    || matches!(
                        spec.tool,
                        Tool::ListWebviews
                            | Tool::GetWebviewConsole
                            | Tool::GetWebviewHtml
                            | Tool::InspectWebviewElement
                    ))
                    && spec.tool != Tool::NetworkExportHar
                    && !spec.tool.is_tether_app(),
                "{} reaches beyond the device's screen and apps",
                spec.name()
            );
            assert!(!spec.arguments.contains(&"device"), "{}", spec.name());
        }
        let names: Vec<&str> = REMOTE_TOOLS.iter().map(RemoteTool::name).collect();
        assert_eq!(
            names,
            [
                "describe_ui",
                "accessibility_audit",
                "assert_ui",
                "set_slider",
                "scroll",
                "drag",
                "press_key",
                "type_text",
                "shutdown_device",
                "boot_device",
                "restart_device",
                "describe_simulator",
                "build_shared_cache",
                "erase_device",
                "edit_emulator",
                "clone_simulator",
                "erase_simulator",
                "simulate_biometric",
                "set_radio",
                "set_time_zone",
                "split_view",
                "clear_app_data",
                "list_notifications",
                "clear_notifications",
                "gesture",
                "fold_timeline",
                "duplicate_emulator",
                "rename_simulator",
                "delete_simulator",
                "wipe_emulator_data",
                "go_back",
                "hide_keyboard",
                "toggle_keyboard",
                "copy_selection",
                "press_button",
                "system_action",
                "rotate_crown",
                "list_apps",
                "launch_app",
                "terminate_app",
                "open_url",
                "uninstall_app",
                "read_logs",
                "list_crash_reports",
                "read_crash_report",
                "get_device_settings",
                "set_device_setting",
                "set_location",
                "clear_location",
                "play_route",
                "set_device_language",
                "send_push_notification",
                "set_app_permission",
                "set_status_bar",
                "clear_status_bar",
                "start_recording",
                "stop_recording",
                "list_app_permissions",
                "set_ca_debug",
                "simulate_memory_warning",
                "incoming_call",
                "incoming_sms",
                "get_camera_feed",
                "set_camera_feed",
                "list_webviews",
                "get_webview_console",
                "get_webview_html",
                "inspect_webview_element",
                "get_foreground_app",
                "get_user_defaults",
                "list_app_files",
                "read_app_file",
                "lookin_status",
                "lookin_hierarchy",
                "lookin_view_attributes",
                "lookin_view_image",
                "network_status",
                "network_requests",
                "network_request",
                "network_start",
                "network_stop",
                "network_clear",
                "network_set_conditions",
                "list_emulator_snapshots",
                "save_emulator_snapshot",
                "paste_text",
                "get_pasteboard",
                "list_reviews",
                "get_review",
                "save_review",
            ]
        );
    }

    #[test]
    fn recording_answers_keep_the_path_out_of_the_message() {
        let started = recording_answer(
            Tool::StartRecording,
            "Test iPhone",
            &ToolOutput::text(
                "Recording Test iPhone to /Users/someone/Movies/a.mp4. Call stop_recording to finish the movie.",
            ),
        );
        assert_eq!(started.joined_text(), "Recording Test iPhone.");

        let read = |text: &str, name: &str| -> Value {
            serde_json::from_str(
                &recording_answer(Tool::StopRecording, name, &ToolOutput::text(text)).joined_text(),
            )
            .unwrap()
        };
        let plain = read(
            "Saved the recording of Test iPhone to /Users/someone/Movies/Test iPhone 1.mp4.",
            "Test iPhone",
        );
        assert_eq!(plain["message"], "Saved the recording of Test iPhone.");
        assert_eq!(plain["file"], "/Users/someone/Movies/Test iPhone 1.mp4");

        let indexed = read(
            r#"{"path":"/Users/someone/a.mov","index_path":"/Users/someone/a.index.jsonl"}"#,
            "Test iPhone",
        );
        assert_eq!(indexed["file"], "/Users/someone/a.mov");
        assert!(!indexed.to_string().contains("index"));

        // An answer it cannot read gives the sentence alone.
        let other = read("Saved somewhere.", "Test iPhone");
        assert_eq!(other["message"], "Saved the recording of Test iPhone.");
        assert!(other.get("file").is_none());
    }

    #[test]
    fn every_listed_argument_is_in_the_tools_schema() {
        for spec in REMOTE_TOOLS {
            let schema = spec.tool.input_schema();
            for argument in spec.arguments {
                assert!(
                    schema["properties"].get(*argument).is_some(),
                    "{} has no {argument}",
                    spec.name()
                );
            }
        }
    }

    #[test]
    fn unlisted_tools_and_batch_are_refused() {
        for name in [
            "batch",
            "erase_keychain",
            "evaluate_webview_js",
            "add_media",
            "install_app",
            "start_browser_pairing",
            "write_app_file",
            "download_app_data",
            "set_user_default",
            "delete_user_default",
            "export_diagnostics",
            "build_and_run",
            "network_export_har",
            "tap",
            "settle",
            "no_such_tool",
        ] {
            let error = remote_arguments(name, "A", "{}").unwrap_err();
            assert!(
                matches!(&error, ToolFailure::Invalid(m) if m.contains("not one of the tools")),
                "{name}: {error:?}"
            );
        }
    }

    #[test]
    fn a_browser_opens_links_but_no_file_address() {
        for url in [
            "example://item/7",
            "https://example.com/item",
            "intent://item/7#Intent;scheme=example;end",
        ] {
            let arguments = serde_json::json!({ "url": url }).to_string();
            let (spec, _) = remote_arguments("open_url", "A", &arguments).unwrap();
            assert_eq!(spec.tool, Tool::OpenUrl, "{url}");
        }
        for url in ["file:///Users/someone/a.txt", "FILE:/etc/hosts", "File:a"] {
            let arguments = serde_json::json!({ "url": url }).to_string();
            let refused = remote_arguments("open_url", "A", &arguments);
            assert!(
                matches!(&refused, Err(ToolFailure::Invalid(m)) if m.contains("file:")),
                "{url}: {refused:?}"
            );
        }
    }

    #[test]
    fn arguments_outside_the_tools_list_are_refused() {
        for (tool, arguments) in [
            (
                "launch_app",
                r#"{"bundle_id":"com.example.app","environment":{"DYLD_INSERT_LIBRARIES":"/x"}}"#,
            ),
            (
                "launch_app",
                r#"{"bundle_id":"com.example.app","arguments":["-x"]}"#,
            ),
            ("launch_app", r#"{"name":"Notes"}"#),
            ("describe_ui", r#"{"device":"Other iPhone"}"#),
            ("describe_ui", r#"{"include_offscreen":true}"#),
            (
                "list_app_files",
                r#"{"bundle_id":"com.example.app","group":"group.com.example.app"}"#,
            ),
            (
                "read_app_file",
                r#"{"bundle_id":"com.example.app","path":"a","destination":"/tmp/a"}"#,
            ),
            (
                "read_app_file",
                r#"{"bundle_id":"com.example.app","path":"a","group":"group.com.example.app"}"#,
            ),
            (
                "read_app_file",
                r#"{"bundle_id":"com.example.app","path":"a","max_chars":100000}"#,
            ),
            (
                "get_user_defaults",
                r#"{"bundle_id":"com.example.app","domain":"group.com.example.app"}"#,
            ),
            (
                "get_user_defaults",
                r#"{"bundle_id":"com.example.app","key":"token"}"#,
            ),
            ("read_logs", r#"{"steps":[]}"#),
            ("start_recording", r#"{"path":"/tmp/out.mp4"}"#),
            ("network_start", r#"{"device":"Other iPhone"}"#),
            ("network_requests", r#"{"device":"Other iPhone"}"#),
        ] {
            let error = remote_arguments(tool, "A", arguments).unwrap_err();
            assert!(
                matches!(&error, ToolFailure::Invalid(m) if m.contains("cannot pass")),
                "{tool} {arguments}: {error:?}"
            );
        }
    }

    #[test]
    fn camera_is_limited_to_safe_sources_and_mirroring() {
        for arguments in [
            r#"{"source":"image"}"#,
            r#"{"source":"video"}"#,
            r#"{"source":"mac_camera"}"#,
            r#"{"source":"MAC_CAMERA"}"#,
            r#"{"source":"placeholder","path":"/tmp/file.png"}"#,
            r#"{"mirror":"invalid"}"#,
        ] {
            assert!(
                remote_arguments("set_camera_feed", "A", arguments).is_err(),
                "{arguments}"
            );
        }
        for arguments in [
            r#"{"source":"placeholder"}"#,
            r#"{"source":"off","mirror":"auto"}"#,
            r#"{"mirror":"on"}"#,
            r#"{"mirror":"off"}"#,
        ] {
            assert!(
                remote_arguments("set_camera_feed", "A", arguments).is_ok(),
                "{arguments}"
            );
        }
    }

    #[test]
    fn the_system_actions_are_those_that_open_system_ui_or_a_person_does_by_hand() {
        for arguments in [
            "{}",
            r#"{"action":"SHAKE"}"#,
            r#"{"action":["shake"]}"#,
            r#"{"action":"TOUCH_FINGERPRINT"}"#,
            r#"{"action":"Control_Center"}"#,
            r#"{"action":"toggle_mute"}"#,
            r#"{"action":"siri"}"#,
            r#"{"action":"erase"}"#,
            r#"{"action":""}"#,
            r#"{"action":null}"#,
        ] {
            let error = remote_arguments("system_action", "A", arguments).unwrap_err();
            assert!(
                matches!(&error, ToolFailure::Invalid(m) if m.contains("may only open")),
                "{arguments}: {error:?}"
            );
        }
        // Every action the tool knows but the ring/silent switch, which changes a setting.
        let mut known: Vec<&str> = crate::model::SystemAction::ALL
            .iter()
            .map(|action| action.tool_name())
            .filter(|name| *name != "toggle_mute")
            .collect();
        known.push(super::super::emulator_events::TOUCH_FINGERPRINT);
        assert_eq!(known, REMOTE_SYSTEM_ACTIONS);
        for action in REMOTE_SYSTEM_ACTIONS {
            let (spec, arguments) = remote_arguments(
                "system_action",
                "A",
                &serde_json::json!({ "action": action }).to_string(),
            )
            .unwrap();
            assert_eq!(spec.tool, Tool::SystemAction);
            assert_eq!(arguments["action"], action);
            assert_eq!(arguments.len(), 2, "{action}");
        }
        // The finger is not the browser's to choose.
        let arguments = r#"{"action":"touch_fingerprint","finger":2}"#;
        assert!(remote_arguments("system_action", "A", arguments).is_err());
    }

    #[test]
    fn a_browser_boots_with_cold_boot_and_nothing_else() {
        for arguments in ["", "{}", r#"{"cold_boot":true}"#, r#"{"cold_boot":false}"#] {
            let (spec, arguments) = remote_arguments("boot_device", "A", arguments).unwrap();
            assert_eq!(spec.tool, Tool::BootDevice);
            assert_eq!(arguments["device"], "A");
        }
        for arguments in [
            r#"{"device":"B"}"#,
            r#"{"cold_boot":true,"slim":true}"#,
            r#"{"wipe":true}"#,
        ] {
            let error = remote_arguments("boot_device", "A", arguments).unwrap_err();
            assert!(
                matches!(&error, ToolFailure::Invalid(m) if m.contains("cannot pass")),
                "{arguments}: {error:?}"
            );
        }
        assert!(remote_arguments("boot_device", "", "{}").is_err());
    }

    #[test]
    fn the_device_comes_from_the_call() {
        let (spec, arguments) = remote_arguments(
            "launch_app",
            "00000000-0000-0000-0000-00000000A001",
            r#"{"bundle_id":"com.example.app","terminate_running":true}"#,
        )
        .unwrap();
        assert_eq!(spec.tool, Tool::LaunchApp);
        assert_eq!(arguments["device"], "00000000-0000-0000-0000-00000000A001");
        assert_eq!(arguments["bundle_id"], "com.example.app");
        let (_, arguments) = remote_arguments("list_apps", "A", "").unwrap();
        assert_eq!(arguments.len(), 1);
        assert!(remote_arguments("list_apps", "  ", "{}").is_err());
    }

    #[test]
    fn malformed_and_oversized_arguments_are_refused() {
        assert!(remote_arguments("list_apps", "A", "[1]").is_err());
        assert!(remote_arguments("list_apps", "A", "{").is_err());
        let big = format!(r#"{{"text":"{}"}}"#, "x".repeat(MAX_ARGUMENTS_BYTES));
        let error = remote_arguments("read_logs", "A", &big).unwrap_err();
        assert!(
            matches!(&error, ToolFailure::Invalid(m) if m.contains("larger")),
            "{error:?}"
        );
    }

    #[test]
    fn host_tools_are_listed_once_and_never_ask_or_erase() {
        let names: Vec<&str> = REMOTE_HOST_TOOLS.iter().map(RemoteTool::name).collect();
        assert_eq!(
            names,
            [
                "list_simulator_models",
                "create_simulator",
                "get_tether_settings",
                "set_tether_setting"
            ]
        );
        for spec in REMOTE_HOST_TOOLS {
            assert!(may_offer(spec.tool), "{} asks first", spec.name());
            assert!(!spec.tool.erases_data(), "{} erases data", spec.name());
            assert!(!spec.takes_device(), "{}", spec.name());
            assert!(!spec.arguments.contains(&"device"), "{}", spec.name());
            assert!(
                !REMOTE_TOOLS.iter().any(|other| other.tool == spec.tool),
                "{} is in both lists",
                spec.name()
            );
            let schema = spec.tool.input_schema();
            for argument in spec.arguments {
                assert!(schema["properties"].get(*argument).is_some(), "{argument}");
            }
        }
        assert!(REMOTE_TOOLS.iter().all(RemoteTool::takes_device));
        // Deleting names a device, so it is a device tool, not one of these.
        assert!(remote_tool("delete_simulator").is_some_and(RemoteTool::takes_device));
        // Of Tether's own tools, a browser reads and changes settings but exports nothing.
        assert!(remote_tool("export_diagnostics").is_none());
    }

    #[test]
    fn a_host_tool_is_given_no_device_and_refuses_one() {
        let (spec, arguments) = remote_arguments(
            "create_simulator",
            "",
            r#"{"name":"TetherTest-Browser","model":"iPhone 17","os_version":"27.0"}"#,
        )
        .unwrap();
        assert_eq!(spec.tool, Tool::CreateSimulator);
        assert!(!arguments.contains_key("device"));
        assert_eq!(arguments.len(), 3);
        let (_, arguments) = remote_arguments("list_simulator_models", "  ", "").unwrap();
        assert!(arguments.is_empty());
        for device in ["A", "00000000-0000-0000-0000-00000000A001"] {
            let error = remote_arguments("list_simulator_models", device, "{}").unwrap_err();
            assert!(
                matches!(&error, ToolFailure::Invalid(m) if m.contains("must name no device")),
                "{error:?}"
            );
        }
    }

    #[test]
    fn a_device_tool_without_a_device_is_still_refused() {
        for tool in ["describe_ui", "shutdown_device", "list_apps"] {
            let error = remote_arguments(tool, "", "{}").unwrap_err();
            assert!(
                matches!(&error, ToolFailure::Invalid(m) if m.contains("no device given")),
                "{tool}: {error:?}"
            );
        }
    }

    #[test]
    fn a_browser_cannot_make_a_temporary_simulator_or_pass_a_device() {
        for arguments in [
            r#"{"name":"A","model":"iPhone 17","temporary":true}"#,
            r#"{"name":"A","model":"iPhone 17","device":"B"}"#,
        ] {
            let error = remote_arguments("create_simulator", "", arguments).unwrap_err();
            assert!(
                matches!(&error, ToolFailure::Invalid(m) if m.contains("cannot pass")),
                "{arguments}: {error:?}"
            );
        }
    }

    #[test]
    fn simulator_names_from_a_browser_are_short_and_plain() {
        for name in [
            "iPhone 17 Pro",
            "iPad Pro 13-inch (M5)",
            "iPhone Xʀ",
            "TetherTest-Browser_1.2",
            "Someone’s phone, 2",
            "Apple Watch Series 11 (46mm)",
            "Téléphone",
            &"x".repeat(MAX_REMOTE_SIMULATOR_NAME),
        ] {
            assert_eq!(check_remote_simulator_name(name), Ok(()), "{name}");
        }
        for (name, needle) in [
            ("", "needs a name"),
            ("   ", "needs a name"),
            (" leading", "start or end"),
            ("two  spaces", "two spaces"),
            ("tab\there", "U+0009"),
            ("new\nline", "U+000A"),
            ("right\u{202E}left", "U+202E"),
            ("zero\u{200B}width", "U+200B"),
            ("semi;colon", "\";\""),
            ("slash/name", "\"/\""),
            ("face 😀", "U+1F600"),
            (&"x".repeat(MAX_REMOTE_SIMULATOR_NAME + 1), "at most 64"),
            // Letters, but none an Android AVD ID can be made from.
            ("Ωμέγα", "A to Z"),
            ("電話", "A to Z"),
            ("-_.", "A to Z"),
        ] {
            let error = check_remote_simulator_name(name).unwrap_err();
            assert!(error.contains(needle), "{name:?}: {error}");
            let refused = remote_arguments(
                "create_simulator",
                "",
                &serde_json::json!({"name": name, "model": "iPhone 17"}).to_string(),
            )
            .unwrap_err();
            assert!(
                matches!(&refused, ToolFailure::Invalid(m) if m.starts_with("create_simulator: ")),
                "{refused:?}"
            );
        }
    }

    #[test]
    fn one_client_may_keep_a_bounded_number_of_simulators() {
        let simulators = RemoteSimulators::default();
        let mut existing = Vec::new();
        for index in 0..MAX_REMOTE_SIMULATORS {
            let reservation = simulators.reserve("browser", &existing).unwrap();
            let id = format!("SIM-{index}");
            reservation.record(&id);
            existing.push(id);
        }
        assert_eq!(simulators.count("browser"), MAX_REMOTE_SIMULATORS);
        let error = simulators.reserve("browser", &existing).err().unwrap();
        assert!(
            matches!(&error, ToolFailure::Failed(m) if m.contains("Delete some to make room")),
            "{error:?}"
        );
        // Another client has its own allowance.
        drop(simulators.reserve("other", &existing).unwrap());
        // Deleting one on the Mac makes room again.
        existing.remove(0);
        let again = simulators.reserve("browser", &existing).unwrap();
        // Calls running at once count too.
        assert!(simulators.reserve("browser", &existing).is_err());
        drop(again);
        assert!(simulators.reserve("browser", &existing).is_ok());
        // A deleted one stops counting at once, before the next reservation looks.
        let before = simulators.count("browser");
        simulators.forget("SIM-1");
        assert_eq!(simulators.count("browser"), before - 1);
    }

    #[test]
    fn a_browser_may_list_and_save_snapshots_but_never_load_or_delete_one() {
        for tool in [Tool::LoadEmulatorSnapshot, Tool::DeleteEmulatorSnapshot] {
            assert!(remote_tool(tool.name()).is_none(), "{tool:?}");
            assert!(
                !all_remote_tools().any(|spec| spec.tool == tool),
                "{tool:?} is listed"
            );
            let refused = remote_arguments(tool.name(), "EMU", r#"{"name":"Logged in"}"#);
            assert!(
                matches!(&refused, Err(ToolFailure::Invalid(m)) if m.contains("not one of the tools a browser may call")),
                "{refused:?}"
            );
        }
        // No listed tool takes an argument that could reach them.
        for spec in all_remote_tools() {
            for argument in spec.arguments {
                assert!(
                    !argument.split('_').any(|word| [
                        "load", "delete", "restore", "wipe", "snapshot", "tool", "steps"
                    ]
                    .contains(&word)),
                    "{}: {argument}",
                    spec.name()
                );
            }
        }
        for (name, arguments) in [
            ("list_emulator_snapshots", r#"{"name":"Logged in"}"#),
            ("save_emulator_snapshot", r#"{"name":"A","load":true}"#),
            (
                "save_emulator_snapshot",
                r#"{"name":"A","tool":"load_emulator_snapshot"}"#,
            ),
        ] {
            let refused = remote_arguments(name, "EMU", arguments);
            assert!(
                matches!(&refused, Err(ToolFailure::Invalid(m)) if m.contains("a browser cannot pass")),
                "{name} {arguments}: {refused:?}"
            );
        }
        let (spec, arguments) =
            remote_arguments("save_emulator_snapshot", "EMU", r#"{"name":"Logged in"}"#).unwrap();
        assert_eq!(spec.tool, Tool::SaveEmulatorSnapshot);
        assert_eq!(arguments["device"], "EMU");
        assert!(spec.takes_device());
    }

    #[test]
    fn snapshot_names_from_a_browser_follow_the_simulator_rule() {
        for name in ["Logged in", "Café (2) it’s+ok", "v1.2_beta-3"] {
            assert_eq!(check_remote_snapshot_name(name), Ok(()), "{name}");
        }
        for name in [
            " Logged in",
            "a  b",
            "a/b",
            "Ωμέγα",
            "rtl\u{202E}",
            &"x".repeat(65),
        ] {
            let refused = remote_arguments(
                "save_emulator_snapshot",
                "EMU",
                &serde_json::json!({ "name": name }).to_string(),
            )
            .unwrap_err();
            assert!(
                matches!(&refused, ToolFailure::Invalid(m) if m.starts_with("save_emulator_snapshot: A snapshot")),
                "{name:?}: {refused:?}"
            );
        }
        // The simulator messages are unchanged.
        assert_eq!(
            check_remote_simulator_name("").unwrap_err(),
            "A simulator needs a name."
        );
    }

    #[test]
    fn one_client_may_keep_a_bounded_number_of_snapshots() {
        let snapshots = RemoteSnapshots::default();
        let devices = vec!["EMU".to_owned(), "OTHER".to_owned()];
        let mut existing: Vec<String> = Vec::new();
        for index in 0..MAX_REMOTE_SNAPSHOTS {
            let reservation = snapshots
                .reserve("browser", "EMU", Some(&existing), &devices)
                .unwrap();
            let id = format!("snap-{index}");
            reservation.record(&id);
            existing.push(id);
        }
        assert_eq!(snapshots.count("browser"), MAX_REMOTE_SNAPSHOTS);
        let error = snapshots
            .reserve("browser", "OTHER", None, &devices)
            .err()
            .unwrap();
        assert!(
            matches!(&error, ToolFailure::Failed(m) if m.contains("the most it may")),
            "{error:?}"
        );
        // Another client has its own allowance.
        drop(
            snapshots
                .reserve("other", "EMU", Some(&existing), &devices)
                .unwrap(),
        );
        // A device that cannot list keeps its snapshots counted.
        assert!(snapshots.reserve("browser", "EMU", None, &devices).is_err());
        // A snapshot deleted on the Mac makes room again, and calls running at once count too.
        existing.remove(0);
        let again = snapshots
            .reserve("browser", "EMU", Some(&existing), &devices)
            .unwrap();
        assert!(
            snapshots
                .reserve("browser", "EMU", Some(&existing), &devices)
                .is_err()
        );
        drop(again);
        // An emulator gone from the Mac takes its snapshots with it.
        assert!(
            snapshots
                .reserve("browser", "OTHER", None, &["OTHER".to_owned()])
                .is_ok()
        );
        assert_eq!(snapshots.count("browser"), 0);
    }
}
