//! Every tool Tether offers, with the metadata `tools/list` reports.
//!
//! To add a tool: add a variant here (name, title, description, schema, flags), parse its
//! arguments in `call.rs`, run it in `exec.rs`, and cover it in the tests.

use serde_json::{Map, Value, json};

use super::guest::RUN_IN_GUEST;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    ListDevices,
    BootDevice,
    ShutdownDevice,
    RestartDevice,
    EraseDevice,
    Screenshot,
    SaveScreenshot,
    WatchFrame,
    DescribeUi,
    Settle,
    AccessibilityAudit,
    GetAlert,
    HandleAlert,
    ListWebviews,
    InspectWebviewElement,
    GetWebviewHtml,
    GetWebviewConsole,
    EvaluateWebviewJs,
    OpenWebInspector,
    Tap,
    DoubleTap,
    LongPress,
    Swipe,
    Drag,
    Pinch,
    Gesture,
    FoldTimeline,
    Scroll,
    TypeText,
    Fill,
    PressKey,
    PressButton,
    RotateCrown,
    SystemAction,
    AssertUi,
    SetSlider,
    SetPickerValue,
    WaitFor,
    ListApps,
    LaunchApp,
    TerminateApp,
    InstallApp,
    UninstallApp,
    ClearAppData,
    OpenUrl,
    GetForegroundApp,
    DownloadAppData,
    StartRecording,
    StopRecording,
    RecordingStatus,
    BufferStart,
    BufferStop,
    BufferStatus,
    BufferList,
    BufferFrame,
    BufferDump,
    ListCrashReports,
    ReadCrashReport,
    ReadLogs,
    ListSchemes,
    BuildAndRun,
    BuildHistory,
    RequestUser,
    UnlockDevice,
    Batch,
    RunSteps,
    RunOnDevices,
    RunGoal,
    LookinStatus,
    LookinHierarchy,
    LookinViewAttributes,
    LookinViewImage,
    LookinFindViews,
    LookinModifyView,
    NetworkStart,
    NetworkStop,
    NetworkStatus,
    NetworkRequests,
    NetworkRequest,
    NetworkClear,
    NetworkExportHar,
    NetworkSetConditions,
    GetDeviceSettings,
    SetDeviceSetting,
    SetLocation,
    ClearLocation,
    PlayRoute,
    SendPushNotification,
    SetAppPermission,
    SetStatusBar,
    ClearStatusBar,
    ResetKeychain,
    SetCameraFeed,
    ListAppPermissions,
    SetCaDebug,
    SimulateMemoryWarning,
    AddMedia,
    PasteText,
    CopySelection,
    GetClipboard,
    SetClipboard,
    GetPasteboard,
    GetCameraFeed,
    ListCameras,
    SimulateBiometric,
    SetRadio,
    SetTimeZone,
    ListContacts,
    ImportContacts,
    ClearContacts,
    ClearPhotos,
    ListNotifications,
    ClearNotifications,
    SimulateMedia,
    SplitView,
    IncomingCall,
    IncomingSms,
    GetUserDefaults,
    SetUserDefault,
    DeleteUserDefault,
    Rotate,
    GoBack,
    HideKeyboard,
    ToggleKeyboard,
    CreateSimulator,
    RenameSimulator,
    CloneSimulator,
    EraseSimulator,
    DeleteSimulator,
    ListSimulatorModels,
    ListSimulatorRuntimes,
    DescribeSimulator,
    BuildSharedCache,
    WipeEmulatorData,
    EditEmulator,
    DuplicateEmulator,
    ListEmulatorSnapshots,
    SaveEmulatorSnapshot,
    LoadEmulatorSnapshot,
    DeleteEmulatorSnapshot,
    SetDeviceLanguage,
    ListAppFiles,
    ReadAppFile,
    WriteAppFile,
    SelectDevice,
    StartMirroring,
    StopMirroring,
    ReconnectMirroring,
    RemoveDeviceFromList,
    UnpairDevice,
    GetTetherSettings,
    SetTetherSetting,
    ExportDiagnostics,
    SetUpDeviceControl,
    RemoveDeviceControl,
    StartBrowserPairing,
    ReleaseDevice,
    ManageBrowserClients,
    RequestReview,
    ListReviews,
    GetReview,
    ResolveNote,
    SaveReview,
}

/// Annotations as MCP reports them. Read-only tools leave destructive and idempotent unset,
/// as the Swift server did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotations {
    pub title: &'static str,
    pub read_only: bool,
    pub destructive: Option<bool>,
    pub idempotent: Option<bool>,
    pub open_world: bool,
}

impl Tool {
    pub const ALL: [Self; 163] = [
        Self::ListDevices,
        Self::BootDevice,
        Self::ShutdownDevice,
        Self::RestartDevice,
        Self::EraseDevice,
        Self::Screenshot,
        Self::SaveScreenshot,
        Self::WatchFrame,
        Self::DescribeUi,
        Self::Settle,
        Self::AccessibilityAudit,
        Self::GetAlert,
        Self::HandleAlert,
        Self::ListWebviews,
        Self::InspectWebviewElement,
        Self::GetWebviewHtml,
        Self::GetWebviewConsole,
        Self::EvaluateWebviewJs,
        Self::OpenWebInspector,
        Self::Tap,
        Self::DoubleTap,
        Self::LongPress,
        Self::Swipe,
        Self::Drag,
        Self::Pinch,
        Self::Gesture,
        Self::FoldTimeline,
        Self::Scroll,
        Self::TypeText,
        Self::Fill,
        Self::PressKey,
        Self::PressButton,
        Self::RotateCrown,
        Self::SystemAction,
        Self::AssertUi,
        Self::SetSlider,
        Self::SetPickerValue,
        Self::WaitFor,
        Self::ListApps,
        Self::LaunchApp,
        Self::TerminateApp,
        Self::InstallApp,
        Self::UninstallApp,
        Self::ClearAppData,
        Self::OpenUrl,
        Self::GetForegroundApp,
        Self::DownloadAppData,
        Self::StartRecording,
        Self::StopRecording,
        Self::RecordingStatus,
        Self::BufferStart,
        Self::BufferStop,
        Self::BufferStatus,
        Self::BufferList,
        Self::BufferFrame,
        Self::BufferDump,
        Self::ListCrashReports,
        Self::ReadCrashReport,
        Self::ReadLogs,
        Self::ListSchemes,
        Self::BuildAndRun,
        Self::BuildHistory,
        Self::RequestUser,
        Self::UnlockDevice,
        Self::Batch,
        Self::RunSteps,
        Self::RunOnDevices,
        Self::RunGoal,
        Self::LookinStatus,
        Self::LookinHierarchy,
        Self::LookinViewAttributes,
        Self::LookinViewImage,
        Self::LookinFindViews,
        Self::LookinModifyView,
        Self::NetworkStart,
        Self::NetworkStop,
        Self::NetworkStatus,
        Self::NetworkRequests,
        Self::NetworkRequest,
        Self::NetworkClear,
        Self::NetworkExportHar,
        Self::NetworkSetConditions,
        Self::GetDeviceSettings,
        Self::SetDeviceSetting,
        Self::SetLocation,
        Self::ClearLocation,
        Self::PlayRoute,
        Self::SendPushNotification,
        Self::SetAppPermission,
        Self::SetStatusBar,
        Self::ClearStatusBar,
        Self::ResetKeychain,
        Self::SetCameraFeed,
        Self::ListAppPermissions,
        Self::SetCaDebug,
        Self::SimulateMemoryWarning,
        Self::AddMedia,
        Self::PasteText,
        Self::CopySelection,
        Self::GetClipboard,
        Self::SetClipboard,
        Self::GetPasteboard,
        Self::GetCameraFeed,
        Self::ListCameras,
        Self::SimulateBiometric,
        Self::SetRadio,
        Self::SetTimeZone,
        Self::ListContacts,
        Self::ImportContacts,
        Self::ClearContacts,
        Self::ClearPhotos,
        Self::ListNotifications,
        Self::ClearNotifications,
        Self::SimulateMedia,
        Self::SplitView,
        Self::IncomingCall,
        Self::IncomingSms,
        Self::GetUserDefaults,
        Self::SetUserDefault,
        Self::DeleteUserDefault,
        Self::Rotate,
        Self::GoBack,
        Self::HideKeyboard,
        Self::ToggleKeyboard,
        Self::CreateSimulator,
        Self::RenameSimulator,
        Self::CloneSimulator,
        Self::EraseSimulator,
        Self::DeleteSimulator,
        Self::ListSimulatorModels,
        Self::ListSimulatorRuntimes,
        Self::DescribeSimulator,
        Self::BuildSharedCache,
        Self::WipeEmulatorData,
        Self::EditEmulator,
        Self::DuplicateEmulator,
        Self::ListEmulatorSnapshots,
        Self::SaveEmulatorSnapshot,
        Self::LoadEmulatorSnapshot,
        Self::DeleteEmulatorSnapshot,
        Self::SetDeviceLanguage,
        Self::ListAppFiles,
        Self::ReadAppFile,
        Self::WriteAppFile,
        Self::SelectDevice,
        Self::StartMirroring,
        Self::StopMirroring,
        Self::ReconnectMirroring,
        Self::RemoveDeviceFromList,
        Self::UnpairDevice,
        Self::GetTetherSettings,
        Self::SetTetherSetting,
        Self::ExportDiagnostics,
        Self::SetUpDeviceControl,
        Self::RemoveDeviceControl,
        Self::StartBrowserPairing,
        Self::ReleaseDevice,
        Self::ManageBrowserClients,
        Self::RequestReview,
        Self::ListReviews,
        Self::GetReview,
        Self::ResolveNote,
        Self::SaveReview,
    ];

    /// The frame buffer tools need the host’s display capture service.
    pub fn is_buffer(self) -> bool {
        matches!(
            self,
            Self::BufferStart
                | Self::BufferStop
                | Self::BufferStatus
                | Self::BufferList
                | Self::BufferFrame
                | Self::BufferDump
        )
    }

    /// The view inspection tools, offered only when the host has LookinServer access.
    pub fn is_lookin(self) -> bool {
        matches!(
            self,
            Self::LookinStatus
                | Self::LookinHierarchy
                | Self::LookinViewAttributes
                | Self::LookinViewImage
                | Self::LookinFindViews
                | Self::LookinModifyView
        )
    }

    /// Whether `tools/list` offers this tool while Tether knows `devices`. `rotate_crown` is
    /// listed only while there is an Apple Watch, the one kind of device with a Digital Crown, so
    /// agents driving phones do not see a tool that cannot work for them. Alert tools need a
    /// known device. The host checks its accessibility tree support at call time.
    pub fn is_offered_for(self, devices: &[crate::model::DeviceDescriptor]) -> bool {
        match self {
            Self::RotateCrown => devices
                .iter()
                .any(|device| device.platform == crate::model::DevicePlatform::WatchOs),
            Self::GetAlert | Self::HandleAlert => devices.iter().any(super::alert::supports),
            Self::ClearAppData => devices.iter().any(|device| {
                matches!(
                    device.kind,
                    crate::model::DeviceKind::Simulator | crate::model::DeviceKind::Emulator
                )
            }),
            _ => true,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::ListDevices => "list_devices",
            Self::BootDevice => "boot_device",
            Self::ShutdownDevice => "shutdown_device",
            Self::RestartDevice => "restart_device",
            Self::EraseDevice => "erase_device",
            Self::Screenshot => "screenshot",
            Self::SaveScreenshot => "save_screenshot",
            Self::WatchFrame => "watch_frame",
            Self::DescribeUi => "describe_ui",
            Self::Settle => "settle",
            Self::AccessibilityAudit => super::accessibility::NAME,
            Self::GetAlert | Self::HandleAlert => super::alert::name(self),
            Self::ListWebviews
            | Self::InspectWebviewElement
            | Self::GetWebviewHtml
            | Self::GetWebviewConsole
            | Self::EvaluateWebviewJs
            | Self::OpenWebInspector => super::webview::name(self),
            Self::Tap => "tap",
            Self::DoubleTap => "double_tap",
            Self::LongPress => "long_press",
            Self::Swipe => "swipe",
            Self::Drag => "drag",
            Self::Pinch => "pinch",
            Self::Gesture => "gesture",
            Self::FoldTimeline => "fold_timeline",
            Self::Scroll => "scroll",
            Self::TypeText => "type_text",
            Self::Fill => "fill",
            Self::PressKey => "press_key",
            Self::PressButton => "press_button",
            Self::RotateCrown => "rotate_crown",
            Self::SystemAction => "system_action",
            Self::AssertUi => "assert_ui",
            Self::SetSlider => "set_slider",
            Self::SetPickerValue => "set_picker_value",
            Self::WaitFor => "wait_for",
            Self::ListApps => "list_apps",
            Self::LaunchApp => "launch_app",
            Self::TerminateApp => "terminate_app",
            Self::InstallApp => "install_app",
            Self::UninstallApp => "uninstall_app",
            Self::ClearAppData => "clear_app_data",
            Self::OpenUrl => "open_url",
            Self::GetForegroundApp => "get_foreground_app",
            Self::DownloadAppData => "download_app_data",
            Self::StartRecording => "start_recording",
            Self::StopRecording => "stop_recording",
            Self::BufferStart => "buffer_start",
            Self::BufferStop => "buffer_stop",
            Self::BufferStatus => "buffer_status",
            Self::BufferList => "buffer_list",
            Self::BufferFrame => "buffer_frame",
            Self::BufferDump => "buffer_dump",
            Self::RecordingStatus => "recording_status",
            Self::ListCrashReports => "list_crash_reports",
            Self::ReadCrashReport => "read_crash_report",
            Self::ReadLogs => "read_logs",
            Self::ListSchemes => "list_schemes",
            Self::BuildAndRun => "build_and_run",
            Self::BuildHistory => "build_history",
            Self::RequestUser => "request_user",
            Self::UnlockDevice => "unlock_device",
            Self::Batch => "batch",
            Self::RunSteps => "run_steps",
            Self::RunOnDevices => "run_on_devices",
            Self::RunGoal => "run_goal",
            Self::LookinStatus => "lookin_status",
            Self::LookinHierarchy => "lookin_hierarchy",
            Self::LookinViewAttributes => "lookin_view_attributes",
            Self::LookinViewImage => "lookin_view_image",
            Self::LookinFindViews => "lookin_find_views",
            Self::LookinModifyView => "lookin_modify_view",
            Self::NetworkStart
            | Self::NetworkStop
            | Self::NetworkStatus
            | Self::NetworkRequests
            | Self::NetworkRequest
            | Self::NetworkClear
            | Self::NetworkExportHar
            | Self::NetworkSetConditions => super::network::name(self),
            Self::GetDeviceSettings
            | Self::SetDeviceSetting
            | Self::SetLocation
            | Self::ClearLocation
            | Self::PlayRoute => super::settings::name(self),
            Self::SendPushNotification
            | Self::SetAppPermission
            | Self::SetStatusBar
            | Self::ClearStatusBar
            | Self::ResetKeychain => super::app_actions::name(self),
            Self::SetCameraFeed => super::camera::NAME,
            Self::ListAppPermissions
            | Self::SetCaDebug
            | Self::SimulateMemoryWarning
            | Self::AddMedia
            | Self::PasteText
            | Self::GetPasteboard
            | Self::GetCameraFeed
            | Self::ListCameras => super::simulator_controls::name(self),
            Self::CopySelection | Self::GetClipboard | Self::SetClipboard => {
                super::clipboard::name(self)
            }
            Self::SimulateBiometric
            | Self::SetRadio
            | Self::SetTimeZone
            | Self::ListContacts
            | Self::ImportContacts
            | Self::ClearContacts
            | Self::ClearPhotos
            | Self::ListNotifications
            | Self::ClearNotifications
            | Self::SimulateMedia
            | Self::SplitView => super::utilities::metadata(self).0,
            Self::IncomingCall | Self::IncomingSms => super::emulator_events::name(self),
            Self::GetUserDefaults | Self::SetUserDefault | Self::DeleteUserDefault => {
                super::user_defaults::name(self)
            }
            Self::Rotate | Self::GoBack | Self::HideKeyboard | Self::ToggleKeyboard => {
                super::navigation::name(self)
            }
            Self::CreateSimulator
            | Self::RenameSimulator
            | Self::CloneSimulator
            | Self::EraseSimulator
            | Self::DeleteSimulator
            | Self::ListSimulatorModels
            | Self::ListSimulatorRuntimes
            | Self::DescribeSimulator
            | Self::BuildSharedCache
            | Self::WipeEmulatorData
            | Self::EditEmulator
            | Self::DuplicateEmulator => super::simulators::name(self),
            Self::ListEmulatorSnapshots
            | Self::SaveEmulatorSnapshot
            | Self::LoadEmulatorSnapshot
            | Self::DeleteEmulatorSnapshot => super::snapshots::name(self),
            Self::SetDeviceLanguage => super::language::NAME,
            Self::ListAppFiles | Self::ReadAppFile | Self::WriteAppFile => {
                super::app_files::name(self)
            }
            Self::SelectDevice
            | Self::StartMirroring
            | Self::StopMirroring
            | Self::ReconnectMirroring
            | Self::RemoveDeviceFromList
            | Self::UnpairDevice => super::window::name(self),
            Self::GetTetherSettings | Self::SetTetherSetting | Self::ExportDiagnostics => {
                super::tether_app::name(self)
            }
            Self::SetUpDeviceControl | Self::RemoveDeviceControl => {
                super::device_control::name(self)
            }
            Self::ManageBrowserClients => "manage_browser_clients",
            Self::StartBrowserPairing => super::browser::name(),
            Self::ReleaseDevice => "release_device",
            Self::RequestReview
            | Self::ListReviews
            | Self::GetReview
            | Self::ResolveNote
            | Self::SaveReview => super::review::name(self),
        }
    }

    /// Whether the time the Mac's owner allows one command (`ToolHost::command_timeout`) counts for
    /// this tool. Starts have limits of their own, an Xcode build is no command to the device, and
    /// what ends something has to finish.
    pub fn has_time_limit(self) -> bool {
        !matches!(
            self,
            Self::BootDevice
                | Self::RestartDevice
                | Self::EraseDevice
                | Self::ShutdownDevice
                | Self::ReleaseDevice
                | Self::StopRecording
                | Self::BufferStop
                | Self::BuildAndRun
        )
    }

    /// Tools that take turns on a device for input, app changes or settling the UI.
    /// `build_and_run` takes the turn only for installing and launching, and `batch` for
    /// its whole run.
    pub fn is_serialized(self) -> bool {
        matches!(
            self,
            Self::BootDevice
                | Self::ShutdownDevice
                | Self::Settle
                | Self::Tap
                | Self::DoubleTap
                | Self::LongPress
                | Self::Swipe
                | Self::Drag
                | Self::Pinch
                | Self::Gesture
                | Self::FoldTimeline
                | Self::Scroll
                | Self::SetSlider
                | Self::SetPickerValue
                | Self::TypeText
                | Self::Fill
                | Self::PressKey
                | Self::PressButton
                | Self::RotateCrown
                | Self::SystemAction
                | Self::HandleAlert
                | Self::ListWebviews
                | Self::InspectWebviewElement
                | Self::GetWebviewHtml
                | Self::GetWebviewConsole
                | Self::EvaluateWebviewJs
                | Self::LaunchApp
                | Self::TerminateApp
                | Self::InstallApp
                | Self::UninstallApp
                | Self::ClearAppData
                | Self::OpenUrl
                | Self::LookinModifyView
                | Self::NetworkStart
                | Self::NetworkStop
                | Self::NetworkSetConditions
                | Self::BufferStart
                | Self::BufferStop
                | Self::SetDeviceSetting
                | Self::SetLocation
                | Self::ClearLocation
                | Self::PlayRoute
                | Self::UnlockDevice
                | Self::SendPushNotification
                | Self::SetAppPermission
                | Self::SetStatusBar
                | Self::ClearStatusBar
                | Self::ResetKeychain
                | Self::SetCameraFeed
                | Self::SetCaDebug
                | Self::SimulateMemoryWarning
                | Self::IncomingCall
                | Self::SimulateBiometric
                | Self::SetRadio
                | Self::SetTimeZone
                | Self::ImportContacts
                | Self::ClearContacts
                | Self::ClearPhotos
                | Self::ClearNotifications
                | Self::SimulateMedia
                | Self::SplitView
                | Self::IncomingSms
                | Self::AddMedia
                | Self::PasteText
                | Self::CopySelection
                | Self::SetClipboard
                | Self::SetUserDefault
                | Self::DeleteUserDefault
                | Self::Rotate
                | Self::GoBack
                | Self::HideKeyboard
                | Self::ToggleKeyboard
                | Self::RenameSimulator
                | Self::CloneSimulator
                | Self::EraseSimulator
                | Self::DeleteSimulator
                | Self::WipeEmulatorData
                | Self::EditEmulator
                | Self::DuplicateEmulator
                | Self::SaveEmulatorSnapshot
                | Self::LoadEmulatorSnapshot
                | Self::DeleteEmulatorSnapshot
                | Self::SetDeviceLanguage
                | Self::WriteAppFile
                | Self::UnpairDevice
                | Self::SetUpDeviceControl
                | Self::RemoveDeviceControl
        )
    }

    /// Whether the tool puts something large on this Mac's disk, so that it does not begin while the
    /// Mac has less free space than it keeps (`free-disk`). A screenshot, a log or an export of
    /// what was captured already is small, and stopping a recording has to work on a full disk.
    pub fn fills_disk(self) -> bool {
        matches!(
            self,
            Self::InstallApp
                | Self::BuildAndRun
                | Self::StartRecording
                | Self::BufferStart
                | Self::AddMedia
                | Self::DownloadAppData
                | Self::WriteAppFile
                | Self::CreateSimulator
                | Self::CloneSimulator
                | Self::BuildSharedCache
                | Self::DuplicateEmulator
                | Self::SaveEmulatorSnapshot
        )
    }

    pub fn needs_approval(self) -> bool {
        matches!(
            self,
            Self::InstallApp
                | Self::UninstallApp
                | Self::SimulateBiometric
                | Self::SetRadio
                | Self::ClearAppData
                | Self::ListContacts
                | Self::ImportContacts
                | Self::ClearContacts
                | Self::ClearPhotos
                | Self::ListNotifications
                | Self::ClearNotifications
                | Self::SimulateMedia
                | Self::OpenUrl
                | Self::DownloadAppData
                | Self::BuildAndRun
                | Self::LookinModifyView
                | Self::NetworkStart
                | Self::ResetKeychain
                | Self::EraseDevice
                | Self::SetCameraFeed
                | Self::EvaluateWebviewJs
                | Self::EraseSimulator
                | Self::DeleteSimulator
                | Self::BuildSharedCache
                | Self::WipeEmulatorData
                | Self::LoadEmulatorSnapshot
                | Self::DeleteEmulatorSnapshot
                | Self::WriteAppFile
                | Self::SetTetherSetting
                | Self::UnpairDevice
                | Self::SetUpDeviceControl
                | Self::RemoveDeviceControl
                | Self::StartBrowserPairing
                | Self::ManageBrowserClients
                | Self::UnlockDevice
                | Self::PasteText
                | Self::GetClipboard
                | Self::GetPasteboard
        )
    }

    /// Whether the tool erases data that cannot be got back, or does something this Mac cannot
    /// undo (`unpair_device`: only a cable and a tap on Trust on the device bring the pairing
    /// back). The name says the common case. The one place that says so: such a tool is asked
    /// about every time, so a choice to allow it for the session or always is not kept
    /// (`ToolSession`), and the app neither offers "always" for it nor answers it ahead of time
    /// (`ApprovalRequest::erases_data`); `--allow all` leaves it out too.
    ///
    /// A new tool that needs approval is decided here by one question: can its effect be undone
    /// without the person's own backup, or from this Mac? `install_app` replaces an app and keeps its data, and
    /// `download_app_data`, `build_and_run`, `open_url`, `set_camera_feed`, `network_start`,
    /// `lookin_modify_view` and `evaluate_webview_js` change a running thing, not stored data.
    /// `write_app_file` changes stored data, but before it replaces a file it keeps the old one on
    /// this Mac (`Replaced/<device>/<bundle id>/<time>/…` in Tether's Caches folder) and says where,
    /// so the replacement can be undone without a backup of the person's own: it is not in this list.
    pub fn erases_data(self) -> bool {
        matches!(
            self,
            Self::UninstallApp
                | Self::ClearAppData
                | Self::ResetKeychain
                | Self::EraseDevice
                | Self::ClearContacts
                | Self::ClearPhotos
                | Self::ClearNotifications
                | Self::EraseSimulator
                | Self::DeleteSimulator
                | Self::WipeEmulatorData
                | Self::LoadEmulatorSnapshot
                | Self::DeleteEmulatorSnapshot
                | Self::UnpairDevice
        )
    }

    /// How an approval for this tool is remembered; see [`Asking`]. `start_browser_pairing` lets
    /// someone outside this Mac control its devices, so it is never saved and never allowed by
    /// `--allow all`, the session, Don't ask again or the questions being off: only by name in
    /// `--allow`. The same goes for `unlock_device`, which uses or removes the passcode the person
    /// saved; its `status` never asks, and what else it asks about is in `session/unlock.rs`.
    /// `set_up_device_control` installs signed code on the person's phone, so it is
    /// asked every time like a call that erases data. `copies_mac_file` is whether
    /// this call is a `write_app_file` with `source`, which reads a file from this Mac: the core
    /// decides it per call, because the same tool with `content` stays [`Asking::Remembered`].
    /// The one place that says so, next to [`Tool::erases_data`].
    pub fn asking(self, copies_mac_file: bool) -> Asking {
        if self.erases_data()
            || matches!(
                self,
                Self::ImportContacts
                    | Self::SimulateMedia
                    | Self::SimulateBiometric
                    | Self::SetRadio
            )
            || self == Self::PasteText
            || self == Self::SetUpDeviceControl
        {
            Asking::EveryTime
        } else if matches!(
            self,
            Self::StartBrowserPairing | Self::ManageBrowserClients | Self::UnlockDevice
        ) {
            Asking::EveryTimeUnlessNamed
        } else if self == Self::EvaluateWebviewJs || (self == Self::WriteAppFile && copies_mac_file)
        {
            Asking::EveryTimeUnlessStopped
        } else {
            Asking::Remembered
        }
    }

    /// The key an agent and action are remembered by (`ApprovalRequest::action_key`): the tool's
    /// name, except that copying a Mac file with `write_app_file` has a key of its own, so an
    /// "always" for plain `write_app_file` never covers it.
    pub fn action_key(self, copies_mac_file: bool) -> &'static str {
        if self == Self::WriteAppFile && copies_mac_file {
            COPY_MAC_FILE_KEY
        } else {
            self.name()
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::ListDevices => "List devices",
            Self::BootDevice => "Boot device",
            Self::ShutdownDevice => "Shut down device",
            Self::RestartDevice => "Restart device",
            Self::EraseDevice => "Erase device",
            Self::Screenshot => "Screenshot",
            Self::SaveScreenshot => "Save screenshot",
            Self::WatchFrame => "Watch frame",
            Self::DescribeUi => "Describe UI",
            Self::Settle => "Settle",
            Self::AccessibilityAudit => super::accessibility::TITLE,
            Self::GetAlert | Self::HandleAlert => super::alert::title(self),
            Self::ListWebviews
            | Self::InspectWebviewElement
            | Self::GetWebviewHtml
            | Self::GetWebviewConsole
            | Self::EvaluateWebviewJs
            | Self::OpenWebInspector => super::webview::title(self),
            Self::Tap => "Tap",
            Self::DoubleTap => "Double tap",
            Self::LongPress => "Long press",
            Self::Swipe => "Swipe",
            Self::Drag => "Drag",
            Self::Pinch => "Pinch",
            Self::Gesture => "Perform a gesture",
            Self::FoldTimeline => "Play a fold timeline",
            Self::Scroll => "Scroll",
            Self::TypeText => "Type text",
            Self::Fill => "Fill fields",
            Self::PressKey => "Press key",
            Self::PressButton => "Press button",
            Self::RotateCrown => "Turn the Digital Crown",
            Self::SystemAction => "System action",
            Self::AssertUi => "Assert UI state",
            Self::SetSlider => "Set slider",
            Self::SetPickerValue => "Set picker value",
            Self::WaitFor => "Wait for element",
            Self::ListApps => "List apps",
            Self::LaunchApp => "Launch app",
            Self::TerminateApp => "Terminate app",
            Self::InstallApp => "Install app",
            Self::UninstallApp => "Uninstall app",
            Self::ClearAppData => "Clear app data",
            Self::OpenUrl => "Open URL",
            Self::GetForegroundApp => "Get foreground app",
            Self::DownloadAppData => "Download app data",
            Self::StartRecording => "Start recording",
            Self::StopRecording => "Stop recording",
            Self::BufferStart => "Start frame buffer",
            Self::BufferStop => "Stop frame buffer",
            Self::BufferStatus => "Frame buffer status",
            Self::BufferList => "List buffered frames",
            Self::BufferFrame => "Extract buffered frame",
            Self::BufferDump => "Export buffered frames",
            Self::RecordingStatus => "Recording status",
            Self::ListCrashReports => "List crash reports",
            Self::ReadCrashReport => "Read crash report",
            Self::ReadLogs => "Read logs",
            Self::ListSchemes => "List schemes",
            Self::BuildAndRun => "Build and run",
            Self::BuildHistory => "Build history",
            Self::RequestUser => "Ask the user",
            Self::UnlockDevice => super::unlock::TITLE,
            Self::Batch => "Batch",
            Self::RunSteps => "Run steps",
            Self::RunOnDevices => "Run on devices",
            Self::RunGoal => "Run goal",
            Self::LookinStatus => "View inspection status",
            Self::LookinHierarchy => "View hierarchy",
            Self::LookinViewAttributes => "View attributes",
            Self::LookinViewImage => "View image",
            Self::LookinFindViews => "Find views",
            Self::LookinModifyView => "Modify view",
            Self::NetworkStart
            | Self::NetworkStop
            | Self::NetworkStatus
            | Self::NetworkRequests
            | Self::NetworkRequest
            | Self::NetworkClear
            | Self::NetworkExportHar
            | Self::NetworkSetConditions => super::network::title(self),
            Self::GetDeviceSettings
            | Self::SetDeviceSetting
            | Self::SetLocation
            | Self::ClearLocation
            | Self::PlayRoute => super::settings::title(self),
            Self::SendPushNotification
            | Self::SetAppPermission
            | Self::SetStatusBar
            | Self::ClearStatusBar
            | Self::ResetKeychain => super::app_actions::title(self),
            Self::SetCameraFeed => super::camera::TITLE,
            Self::ListAppPermissions
            | Self::SetCaDebug
            | Self::SimulateMemoryWarning
            | Self::AddMedia
            | Self::PasteText
            | Self::GetPasteboard
            | Self::GetCameraFeed
            | Self::ListCameras => super::simulator_controls::title(self),
            Self::CopySelection | Self::GetClipboard | Self::SetClipboard => {
                super::clipboard::title(self)
            }
            Self::SimulateBiometric
            | Self::SetRadio
            | Self::SetTimeZone
            | Self::ListContacts
            | Self::ImportContacts
            | Self::ClearContacts
            | Self::ClearPhotos
            | Self::ListNotifications
            | Self::ClearNotifications
            | Self::SimulateMedia
            | Self::SplitView => super::utilities::metadata(self).1,
            Self::IncomingCall | Self::IncomingSms => super::emulator_events::title(self),
            Self::GetUserDefaults | Self::SetUserDefault | Self::DeleteUserDefault => {
                super::user_defaults::title(self)
            }
            Self::Rotate | Self::GoBack | Self::HideKeyboard | Self::ToggleKeyboard => {
                super::navigation::title(self)
            }
            Self::CreateSimulator
            | Self::RenameSimulator
            | Self::CloneSimulator
            | Self::EraseSimulator
            | Self::DeleteSimulator
            | Self::ListSimulatorModels
            | Self::ListSimulatorRuntimes
            | Self::DescribeSimulator
            | Self::BuildSharedCache
            | Self::WipeEmulatorData
            | Self::EditEmulator
            | Self::DuplicateEmulator => super::simulators::title(self),
            Self::ListEmulatorSnapshots
            | Self::SaveEmulatorSnapshot
            | Self::LoadEmulatorSnapshot
            | Self::DeleteEmulatorSnapshot => super::snapshots::title(self),
            Self::SetDeviceLanguage => super::language::TITLE,
            Self::ListAppFiles | Self::ReadAppFile | Self::WriteAppFile => {
                super::app_files::title(self)
            }
            Self::SelectDevice
            | Self::StartMirroring
            | Self::StopMirroring
            | Self::ReconnectMirroring
            | Self::RemoveDeviceFromList
            | Self::UnpairDevice => super::window::title(self),
            Self::GetTetherSettings | Self::SetTetherSetting | Self::ExportDiagnostics => {
                super::tether_app::title(self)
            }
            Self::SetUpDeviceControl | Self::RemoveDeviceControl => {
                super::device_control::title(self)
            }
            Self::ManageBrowserClients => "Manage browser clients",
            Self::StartBrowserPairing => super::browser::title(),
            Self::ReleaseDevice => "Release device",
            Self::RequestReview
            | Self::ListReviews
            | Self::GetReview
            | Self::ResolveNote
            | Self::SaveReview => super::review::title(self),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::ListDevices => {
                "List the simulators and devices Tether can control, with each one's id, name, kind, platform, OS version and state. A note under the table names the simulators whose runtime has no shared cache (they use several times the memory; build_shared_cache builds it) and those that need a restart to use one. format json returns {\"devices\": [{\"id\", \"name\", \"kind\", \"platform\", \"os\", \"model\", \"state\", \"unavailable_reason\"?, \"slim\"?, \"slim_offered\"?, \"service_tier\"?, \"runtime\"?, \"shared_cache\"?}]}; shared_cache is present, missing or restart_needed, and left out when not known or not a simulator."
            }
            Self::BootDevice => {
                "Boot a simulator or device and return once it is ready to use. An Android emulator resumes from the state it saved when it shut down; with cold_boot it starts without it, which helps when that state is stuck."
            }
            Self::ShutdownDevice => "Shut down a simulator or device.",
            Self::RestartDevice => {
                "Restart a running simulator or Android emulator: shut it down, start it again and return once it is ready to use. Everything running on it closes; installed apps and their data stay. An Android emulator starts without its saved state. Real devices cannot be restarted. A simulator starts again the way it ran (slim or full); slim true or false starts it slim or full instead, where describe_simulator says a slim start is offered."
            }
            Self::EraseDevice => {
                "Erase All Content and Settings on a simulator or Android emulator: every app and all the data on it are removed, which cannot be undone. A running one is shut down, erased and started again; a shut-down one stays shut down. Real devices are refused. The user is asked every time."
            }
            Self::Screenshot => {
                "Take a screenshot of the device; by default one image pixel is one point, so coordinates read from the image can be passed straight to tap."
            }
            Self::WatchFrame => {
                "One frame of a live view of the screen, for a viewer that shows the screen to a person over and over (`tether watch`); to look at the screen yourself, use screenshot. Returns a JSON line with the frame's token and size, the screen's size in points and the device's platform, kind and model, and the PNG only when it differs from the frame named by have. A run of calls on one device is one entry in Tether's activity list, which ends a few seconds after the last call."
            }
            Self::SaveScreenshot => {
                "Save a full-resolution screenshot to a file on this Mac (PNG or JPEG by extension, ~/Pictures/Tether by default) and return its path; use it when the user wants the image kept, not to look at the screen."
            }
            Self::AccessibilityAudit => super::accessibility::description(),
            Self::GetAlert | Self::HandleAlert => super::alert::description(self),
            Self::ListWebviews
            | Self::InspectWebviewElement
            | Self::GetWebviewHtml
            | Self::GetWebviewConsole
            | Self::EvaluateWebviewJs
            | Self::OpenWebInspector => super::webview::description(self),
            Self::DescribeUi => {
                "Read the current screen's accessibility tree with roles, labels, values, identifiers and frames in points. To find a tap target, use refs=true and interactive_only=true. Use the returned ref for the gesture. A ref snapshot also sets the baseline for settle."
            }
            Self::Settle => {
                "Wait for the UI to become quiet and return a diff from the last ref snapshot or settle result on this device. On tap, double_tap and long_press, settle=true does this after the gesture."
            }
            Self::Tap => {
                "Tap a point in display points, or an element by ref, label or identifier. Checks the touch point where supported. Add return_ui for the next screen with fresh refs. Add wait_for only for something already seen on screen, and return_diff for just the change."
            }
            Self::DoubleTap => {
                "Double-tap a point or an element by ref, label or identifier. Checks the touch point where supported."
            }
            Self::LongPress => {
                "Press and hold a point or an element by ref, label or identifier. Checks the touch point where supported."
            }
            Self::Swipe => {
                "Drag one finger from one point to another, in display points, or along a path of points as one unbroken stroke (to draw a curve)."
            }
            Self::Drag => {
                "Press, hold, move and release one finger, for drag and drop and reordering: from one element to another using from and to, between points, or along a path."
            }
            Self::Pinch => {
                "Pinch with two fingers around a point (the screen centre by default): scale above 1 zooms in, below 1 zooms out."
            }
            Self::Gesture => {
                "Rotate, pan, tap or swipe with two fingers in upright display points. For swipe give from_x, from_y, to_x and to_y for the centre. Use transform to zoom, rotate and pan together, or path to play timed samples with one or two fingers."
            }
            Self::FoldTimeline => {
                "Request a sequence of timed hinge angles on a foldable with an adjustable hinge. Each request waits for the previous fold to finish. Returns the final posture and active display when available."
            }
            Self::Scroll => {
                "Scroll the screen or a container (inside); direction is where the content moves into view, so \"down\" reveals content further down. With until, drag without momentum until the target is visible: straight to it when the tree already places it beyond the edge (in either direction), otherwise a page at a time with overlap, stopping with an error that names the end when the content stops moving."
            }
            Self::TypeText => {
                "Type text into the field that currently has keyboard focus, and optionally press Return afterwards. With clear, replace its contents (Android emulators require Android 13 or newer); empty text with clear just empties the field."
            }
            Self::Fill => {
                "Fill several text fields in one call (the way to fill a form): each field is found by label, identifier or ref, tapped, cleared and typed into; optionally press Return after the last one. A ref still names its field after the keyboard moves the form."
            }
            Self::PressKey => {
                "Press a sequence of keys and shortcuts, or one hardware-keyboard key, with optional modifiers. Use ime_action without modifiers for the focused field's keyboard action, such as Next, Search or Done, on an Android 11+ emulator or a visible iPhone or iPad simulator keyboard. This can submit a form."
            }
            Self::PressButton => {
                "Press a hardware button such as home, lock, volume up or down, siri or the app switcher; with hold_ms, hold it that long before releasing. To mute an iPhone or iPad simulator, use set_device_setting with volume 0 rather than volume down. On Apple Watch, home presses the Digital Crown, app_switcher double-presses it, side opens Control Center (hold about 2000 ms for the power-off sheet) and action is the Action button of Apple Watch Ultra."
            }
            Self::RotateCrown => {
                "Turn an Apple Watch's Digital Crown by amount crown units over duration_ms; positive moves a list toward its end, negative back. 100 units scroll watchOS Settings about three rows and 27 move a SwiftUI crown value at medium sensitivity by about 0.7; a faster turn goes further, as on a real watch. Fails on a device without a Digital Crown."
            }
            Self::SystemAction => {
                "Open Control Center, Notification Center or Spotlight, shake the device, flip the ring/silent switch, or touch an Android emulator's fingerprint sensor (which only does something when the device has a screen lock and an enrolled fingerprint)."
            }
            Self::AssertUi => {
                "Check an exact selector on the current accessibility tree. All supplied fields must match one node. Defaults to visible. Use exists for offscreen nodes too."
            }
            Self::SetPickerValue => {
                "Set a vertical iOS Simulator picker wheel by ref or selector. Verifies each change against the live wheel. For a time picker use the hour, minute and AM/PM refs separately and check the resulting time before saving."
            }
            Self::SetSlider => {
                "Move a horizontal slider to a percentage (0–100) by ref or selector and verify the new accessibility value."
            }
            Self::WaitFor => {
                "Wait until one element matches all supplied fields (label, identifier, value, role, state), or disappears when gone is true, and fail on timeout; value is what a field or control holds (a text field's text, a switch's state) and role is the kind of element, such as Button. Wait only for something already seen or documented. return_ui adds the screen that met the condition, or the latest one when time runs out, with fresh refs."
            }
            Self::ListApps => {
                "List the apps installed on the device with their names and bundle ids, and mark the ones running now. running_only lists just the apps running now, system apps included, on devices that can tell which apps run."
            }
            Self::LaunchApp => {
                "Launch an app by bundle id or by its name as the home screen shows it (case does not matter; when several apps share the name they are listed so you can pick a bundle_id), optionally with launch arguments, with environment variables for the launched process (simulators only), in another language or region for that launch only (language and locale; they leave the device alone, so use them to try one app, and use set_device_language to change the whole device), and after quitting a running copy."
            }
            Self::TerminateApp => "Quit a running app by bundle id.",
            Self::InstallApp => {
                "Install an app from a path on this Mac onto the device, after the user approves: a .app bundle or .ipa on iPhones, iPads, simulators and other Apple devices, an .apk on Android emulators and devices (then launch_app with its package name). A file of the wrong kind for the device is refused before asking."
            }
            Self::UninstallApp => {
                "Remove an app and its data from the device by bundle id, after the user approves."
            }
            Self::ClearAppData => {
                "Stop one user-installed app and permanently clear its private data without uninstalling it. Requires the exact running simulator or emulator ID and approval every time. Simulator Keychain and shared containers are not cleared."
            }
            Self::OpenUrl => {
                "Open a URL on the device, such as a web page, a deep link or a universal link, after the user approves."
            }
            Self::GetForegroundApp => "Report which app is in the foreground.",
            Self::DownloadAppData => {
                "Copy an app's data container from the device to a folder on this Mac as an .xcappdata package, after the user approves, and return its path."
            }
            Self::StartRecording => {
                "Start recording the device screen to a movie on this Mac; call stop_recording to finish it."
            }
            Self::BufferStart => {
                "Start sampling the device display into a bounded rolling frame buffer."
            }
            Self::BufferStop => "Stop sampling and release retained frames.",
            Self::BufferStatus => "Report rolling frame buffer activity, usage and options.",
            Self::BufferList => "List retained samples, JPEGs and correlated inputs.",
            Self::BufferFrame => "Extract a retained JPEG by frame ID or age.",
            Self::BufferDump => "Export retained JPEGs and a timeline manifest.",
            Self::RecordingStatus => "Report whether the device is recording.",
            Self::StopRecording => {
                "Finish the device's screen recording and return where the movie is."
            }
            Self::ListCrashReports => {
                "List crash reports, hangs and other diagnostic reports on the device, newest first; use it after an app quits unexpectedly or freezes. A report can take up to a minute to be written after a crash: wait_seconds keeps looking until one newer than the call appears, or the time is up."
            }
            Self::ReadCrashReport => {
                "Read one crash report as a summary: process, exception, termination reason and the crashed thread's stack, with the raw report optionally. Give the id from list_crash_reports, or latest: true for the newest crash report (of one app with app; wait_seconds keeps looking for one written after the call, as right after a crash)."
            }
            Self::ReadLogs => {
                "Read recent lines of the device's system log, filtered by process, subsystem, text and level; use it to see why an app misbehaves."
            }
            Self::ListSchemes => {
                "List the schemes of an Xcode project or workspace, or the modules of an Android Gradle project on this Mac."
            }
            Self::BuildHistory => super::build_history::description(),
            Self::BuildAndRun => {
                "Build an Xcode project (with xcodebuild) or an Android Gradle project (with gradlew) for the device, then install and launch the app, after the user approves; on failure it returns the compiler errors."
            }
            Self::RequestUser => {
                "Ask the person at this Mac to do something only a person can (Face ID, a passcode, a purchase, a captcha, a sign-in whose account you were not given) and wait until they say it is done or decline. For a locked iPhone or iPad use unlock_device. Never include a passcode."
            }
            Self::UnlockDevice => super::unlock::DESCRIPTION,
            Self::Batch => {
                "Run known steps in order on one device. Give a step wait_for only for a transition you have seen, and return_ui on the batch for the final screen. A step with when runs only if its element condition holds on a live read (otherwise it is skipped and the batch goes on); a step with repeat_until runs again, at most max_times, until its condition holds, and stops if a run leaves the screen unchanged. Stops at the first failed step."
            }
            Self::RunSteps => {
                "Run text commands, one per line, on one device, each as a call of its tool: tap <target>, fill <target> \"<text>\", type \"<text>\", back, hide_keyboard, scroll <down|up|left|right> [until <target>], wait <target> [value \"<text>\"] [gone], alert <accept|dismiss|\"label\">, launch \"<bundle id or name>\". A target is #identifier, @eN or a \"label\". Write the commands for the screen you see: the run stops when a command other than back or launch leaves that page, or when the next tap or fill finds its element missing or disabled, and a failed command stops it. wait <target> names something the next page shows: it also runs after a command that left the page, and the commands after it run on the page it ends on. Wait only for what you have seen on this device, because a wait that times out fails the run; the result shows every value, so no wait is needed to check one. Use wait … gone only for something known to disappear, such as a spinner. Returns a line per command, the text of pages it passed, and the screen with refs."
            }
            Self::RunOnDevices => {
                "Run text commands on 2 to 8 booted devices at the same time, and get each one's result and screen with refs in one answer. Use it whenever the person names several devices or platforms, or all of them (\"log in on iOS and Android\", \"try this on every simulator\"), instead of doing one device after the other. The commands are those of run_steps, with the same approvals and page checks on each device. Give commands once for every device, and a device its own commands where its app id, labels or identifiers differ, as they often do between iOS and Android. A ref belongs to one device's screen, so it goes only in that device's own commands. To see the screens first, launch the app with it: launch \"<bundle id or name>\". A device that stops or fails does not end the others. Go on from the screen each one returns, and never repeat commands that ran."
            }
            Self::RunGoal => {
                "Give a small model a goal on one device. It uses run_steps commands and returns a status (done, handoff, step_limit, failed, declined, taken or model_error), the answer, commands and final screen with refs. After done you also get text for replay with run_steps. With app, launches it first. Each command has the same approvals, activity and page checks as run_steps. Use it for unfamiliar screens. Use run_steps for known actions. Include the account, values to type and what to report. The model runs in your own command-line program on your subscription, so the text of each screen goes to its vendor. The goal has ten minutes from taking the device turn. On timeout there is no screen. Check what ran before continuing and never repeat uncertain input."
            }
            Self::LookinStatus => {
                "Report which running apps on the device expose LookinServer (a debugging framework apps embed in Debug builds), with each one's LookinServer version and whether it is in the foreground; the lookin_ tools inspect those apps' UIKit views."
            }
            Self::LookinHierarchy => {
                "Read an app's live UIKit view hierarchy through LookinServer as indented text: one view per line with its id (#), class, text, accessibility identifier, screen frame, view controller and ivar name; use it to see how a screen is built."
            }
            Self::LookinViewAttributes => {
                "Read every attribute LookinServer reports for one view by id (frame, colours, alpha, fonts, constraints, text and more), and which of them lookin_modify_view can change."
            }
            Self::LookinViewImage => {
                "Render one view by id as LookinServer draws it, with or without its subviews, or the app's whole screen when no id is given; returns a PNG. With ids, renders several views in one call."
            }
            Self::LookinFindViews => {
                "Find views in an app's live hierarchy by class, text, accessibility identifier or label, view controller, hidden state or zero size; returns matching views with ids."
            }
            Self::LookinModifyView => {
                "Change one attribute of a view by id in the running app, such as hidden, alpha, frame, text, colours or corner radius, after the user approves; the change is live and is not saved to code."
            }
            Self::NetworkStart
            | Self::NetworkStop
            | Self::NetworkStatus
            | Self::NetworkRequests
            | Self::NetworkRequest
            | Self::NetworkClear
            | Self::NetworkExportHar
            | Self::NetworkSetConditions => super::network::description(self),
            Self::GetDeviceSettings
            | Self::SetDeviceSetting
            | Self::SetLocation
            | Self::ClearLocation
            | Self::PlayRoute => super::settings::description(self),
            Self::SendPushNotification
            | Self::SetAppPermission
            | Self::SetStatusBar
            | Self::ClearStatusBar
            | Self::ResetKeychain => super::app_actions::description(self),
            Self::SetCameraFeed => super::camera::DESCRIPTION,
            Self::ListAppPermissions
            | Self::SetCaDebug
            | Self::SimulateMemoryWarning
            | Self::AddMedia
            | Self::PasteText
            | Self::GetPasteboard
            | Self::GetCameraFeed
            | Self::ListCameras => super::simulator_controls::description(self),
            Self::CopySelection | Self::GetClipboard | Self::SetClipboard => {
                super::clipboard::description(self)
            }
            Self::SimulateBiometric
            | Self::SetRadio
            | Self::SetTimeZone
            | Self::ListContacts
            | Self::ImportContacts
            | Self::ClearContacts
            | Self::ClearPhotos
            | Self::ListNotifications
            | Self::ClearNotifications
            | Self::SimulateMedia
            | Self::SplitView => super::utilities::metadata(self).2,
            Self::IncomingCall | Self::IncomingSms => super::emulator_events::description(self),
            Self::GetUserDefaults | Self::SetUserDefault | Self::DeleteUserDefault => {
                super::user_defaults::description(self)
            }
            Self::Rotate | Self::GoBack | Self::HideKeyboard | Self::ToggleKeyboard => {
                super::navigation::description(self)
            }
            Self::CreateSimulator
            | Self::RenameSimulator
            | Self::CloneSimulator
            | Self::EraseSimulator
            | Self::DeleteSimulator
            | Self::ListSimulatorModels
            | Self::ListSimulatorRuntimes
            | Self::DescribeSimulator
            | Self::BuildSharedCache
            | Self::WipeEmulatorData
            | Self::EditEmulator
            | Self::DuplicateEmulator => super::simulators::description(self),
            Self::ListEmulatorSnapshots
            | Self::SaveEmulatorSnapshot
            | Self::LoadEmulatorSnapshot
            | Self::DeleteEmulatorSnapshot => super::snapshots::description(self),
            Self::SetDeviceLanguage => super::language::DESCRIPTION,
            Self::ListAppFiles | Self::ReadAppFile | Self::WriteAppFile => {
                super::app_files::description(self)
            }
            Self::SelectDevice
            | Self::StartMirroring
            | Self::StopMirroring
            | Self::ReconnectMirroring
            | Self::RemoveDeviceFromList
            | Self::UnpairDevice => super::window::description(self),
            Self::GetTetherSettings | Self::SetTetherSetting | Self::ExportDiagnostics => {
                super::tether_app::description(self)
            }
            Self::SetUpDeviceControl | Self::RemoveDeviceControl => {
                super::device_control::description(self)
            }
            Self::ManageBrowserClients => {
                "List connected browsers on tether serve, revoke one client by id or all browser pairings, or rotate the private pairing link without disconnecting current clients. Only rotate or disconnect when explicitly requested."
            }
            Self::StartBrowserPairing => super::browser::description(),
            Self::ReleaseDevice => {
                "End the agents' session on a device. The next session waits for cleanup. On this Mac each device is kept for one holder at a time: your calls on a free device keep it for the agents until you release it or stop calling for a few minutes, and a person who wants it meanwhile can only watch or take control from you. Call this when your work on the device is finished. A simulator your calls started is shut down; one that was already running is left running. A recording, network capture or rolling frame buffer you left running on the device stops then (the movie stays on the Mac), as it does when a person takes the device over or your calls stop for a few minutes. That includes one whose start you cancelled, and a network capture your network_start found already on."
            }
            Self::RequestReview
            | Self::ListReviews
            | Self::GetReview
            | Self::ResolveNote
            | Self::SaveReview => super::review::description(self),
        }
    }

    pub fn annotations(self) -> Annotations {
        let read_only = matches!(
            self,
            Self::ListDevices
                | Self::Screenshot
                | Self::WatchFrame
                | Self::DescribeUi
                | Self::Settle
                | Self::AccessibilityAudit
                | Self::GetAlert
                | Self::ListWebviews
                | Self::InspectWebviewElement
                | Self::GetWebviewHtml
                | Self::GetWebviewConsole
                | Self::WaitFor
                | Self::AssertUi
                | Self::ListApps
                | Self::GetForegroundApp
                | Self::RecordingStatus
                | Self::ListCrashReports
                | Self::ReadCrashReport
                | Self::ReadLogs
                | Self::ListSchemes
                | Self::ListSimulatorModels
                | Self::ListSimulatorRuntimes
                | Self::DescribeSimulator
                | Self::BuildHistory
                | Self::LookinStatus
                | Self::LookinHierarchy
                | Self::LookinViewAttributes
                | Self::LookinViewImage
                | Self::LookinFindViews
                | Self::BufferStatus
                | Self::BufferList
                | Self::BufferFrame
                | Self::BufferDump
                | Self::NetworkStatus
                | Self::NetworkRequests
                | Self::NetworkRequest
                | Self::GetDeviceSettings
                | Self::ListContacts
                | Self::ListNotifications
                | Self::GetTetherSettings
                | Self::ListAppPermissions
                | Self::GetCameraFeed
                | Self::GetClipboard
                | Self::ListCameras
                | Self::GetUserDefaults
                | Self::ListAppFiles
                | Self::ReadAppFile
                | Self::ListEmulatorSnapshots
                | Self::GetPasteboard
                | Self::ListReviews
                | Self::GetReview
        );
        if read_only {
            return Annotations {
                title: self.title(),
                read_only: true,
                destructive: None,
                idempotent: None,
                open_world: false,
            };
        }
        Annotations {
            title: self.title(),
            read_only: false,
            destructive: Some(matches!(
                self,
                Self::UninstallApp
                    | Self::ClearAppData
                    | Self::ShutdownDevice
                    | Self::RestartDevice
                    | Self::EraseDevice
                    | Self::ClearContacts
                    | Self::ClearPhotos
                    | Self::ClearNotifications
                    | Self::NetworkClear
                    | Self::ResetKeychain
                    | Self::DeleteUserDefault
                    | Self::EvaluateWebviewJs
                    | Self::EraseSimulator
                    | Self::DeleteSimulator
                    | Self::WipeEmulatorData
                    | Self::LoadEmulatorSnapshot
                    | Self::DeleteEmulatorSnapshot
                    | Self::UnpairDevice
                    | Self::ManageBrowserClients
            )),
            idempotent: Some(matches!(
                self,
                Self::BootDevice
                    | Self::ShutdownDevice
                    | Self::ReleaseDevice
                    | Self::TerminateApp
                    | Self::LookinModifyView
                    | Self::NetworkStart
                    | Self::NetworkStop
                    | Self::NetworkSetConditions
                    | Self::NetworkClear
                    | Self::SetDeviceSetting
                    | Self::SetLocation
                    | Self::ClearLocation
                    | Self::SetAppPermission
                    | Self::SetStatusBar
                    | Self::ClearStatusBar
                    | Self::SetUserDefault
                    | Self::DeleteUserDefault
                    | Self::Rotate
                    | Self::HideKeyboard
                    | Self::SetDeviceLanguage
                    | Self::EditEmulator
                    | Self::RenameSimulator
                    | Self::WriteAppFile
                    | Self::OpenWebInspector
                    | Self::SelectDevice
                    | Self::StartMirroring
                    | Self::StopMirroring
                    | Self::RemoveDeviceFromList
                    | Self::SetTetherSetting
                    | Self::SetClipboard
            )),
            // Browser pairing lets someone outside this Mac in, through a page anyone with the link
            // and the code can open.
            open_world: matches!(
                self,
                Self::OpenUrl
                    | Self::EvaluateWebviewJs
                    | Self::StartBrowserPairing
                    | Self::ManageBrowserClients
            ),
        }
    }

    pub(super) fn supports_observation(self) -> bool {
        matches!(
            self,
            Self::Tap
                | Self::DoubleTap
                | Self::LongPress
                | Self::Swipe
                | Self::Drag
                | Self::Pinch
                | Self::Scroll
                | Self::TypeText
                | Self::Fill
                | Self::PressKey
                | Self::PressButton
                | Self::GoBack
                | Self::HideKeyboard
                | Self::LaunchApp
                | Self::SetPickerValue
        )
    }

    /// Whether the call takes `settle` to wait for a quiet screen after the gesture.
    pub(super) fn settles(self) -> bool {
        matches!(self, Self::Tap | Self::DoubleTap | Self::LongPress)
    }

    pub fn input_schema(self) -> Map<String, Value> {
        let device = string(
            "Device id or name from list_devices. Optional when exactly one device is booted.",
        );
        let required_device = string("Device id or name from list_devices.");
        let timeout = || {
            json!({
                "type": "integer",
                "description": "Maximum wait for a quiet UI in milliseconds.",
                "minimum": 1,
                "maximum": super::settle::MAX_TIMEOUT_MS,
                "default": super::settle::DEFAULT_TIMEOUT_MS,
            })
        };
        let mut selector = props(&[
            ("label", string("Accessibility label.")),
            ("identifier", string("Accessibility identifier.")),
            ("role", string("Accessibility role, e.g. Button.")),
            (
                "state",
                choice("Required element state.", super::targeting::STATES),
            ),
        ]);
        let endpoint = json!({
            "description": "Label, #identifier, @eN ref, or a selector object. Combine fields for an exact match.",
            "anyOf": [
                {"type": "string"},
                {"type": "object", "properties": {
                    "label":{"type":"string"}, "identifier":{"type":"string"}, "ref":{"type":"string"},
                    "role":{"type":"string"}, "state":{"type":"string","enum":super::targeting::STATES}, "value":{"type":"string"}
                }, "minProperties":1, "additionalProperties":false}
            ]
        });
        let mut target = props(&[
            (
                "role",
                string("Required role, e.g. Button. Combined fields match exactly."),
            ),
            (
                "state",
                choice("Required element state.", super::targeting::STATES),
            ),
            (
                "ref",
                string(
                    "Element ref such as @e2 from a snapshot or diff. Use instead of x/y, label, or identifier.",
                ),
            ),
            (
                "settle",
                boolean(
                    "Wait for a quiet UI after the gesture and return a diff, or the screen with return_ui. Not with wait_for. Default false.",
                ),
            ),
            (
                "x",
                number("X coordinate in display points, from the left edge. Use together with y."),
            ),
            (
                "y",
                number("Y coordinate in display points, from the top edge. Use together with x."),
            ),
            (
                "label",
                string(
                    "Accessibility label of the element; matched ignoring case, then as a substring.",
                ),
            ),
            (
                "identifier",
                string("Accessibility identifier of the element; matched ignoring case."),
            ),
        ]);
        let lookin_app = string(
            "Bundle id of the app to inspect. Default: the foreground app, or the only app exposing LookinServer.",
        );
        let view_id =
            string("View id from lookin_hierarchy or lookin_find_views, such as \"#42\".");
        let lookin_format = choice(
            "text (default) for reading, or json for a program: one JSON object with the same facts.",
            &["text", "json"],
        );
        let with_device = |mut properties: Map<String, Value>| {
            properties.insert("device".into(), device.clone());
            properties
        };
        let path = json!({
            "type": "array",
            "description": "Points the finger passes through, in order, as one unbroken stroke: 2 to 500 points in display points. Use instead of from_x, from_y, to_x and to_y, for example to draw a curve.",
            "items": {
                "type": "object",
                "properties": {"x": {"type": "number"}, "y": {"type": "number"}},
                "required": ["x", "y"],
            },
            "minItems": 2,
            "maxItems": 500,
        });
        let endpoints = [
            ("from_x", number("Start x in display points.")),
            ("from_y", number("Start y in display points.")),
            ("to_x", number("End x in display points.")),
            ("to_y", number("End y in display points.")),
        ];

        let mut schema = match self {
            Self::ListDevices => object(
                props(&[
                    (
                        "state",
                        choice(
                            "\"booted\" for running devices only, or \"all\" (default).",
                            &["booted", "all"],
                        ),
                    ),
                    (
                        "format",
                        choice("text (default) or json.", &["text", "json"]),
                    ),
                ]),
                &[],
            ),
            Self::BootDevice => object(
                props(&[
                    ("device", required_device),
                    (
                        "cold_boot",
                        boolean(
                            "Android emulators only: start without the state saved when it last shut down, as after a restart. Default false.",
                        ),
                    ),
                ]),
                &["device"],
            ),
            Self::RestartDevice => object(
                props(&[
                    ("device", required_device),
                    (
                        "slim",
                        boolean(
                            "Apple simulators only: true starts it slim, without the background services testing rarely needs; false starts it full. Default: the way it ran.",
                        ),
                    ),
                ]),
                &["device"],
            ),
            Self::ShutdownDevice | Self::EraseDevice => {
                object(props(&[("device", required_device)]), &["device"])
            }
            Self::Screenshot => object(
                with_device(props(&[
                    (
                        "resolution",
                        choice(
                            "\"points\" (default) gives one image pixel per point; \"native\" gives every device pixel.",
                            &["points", "native"],
                        ),
                    ),
                    (
                        "format",
                        choice("\"png\" (default) or \"jpeg\" (smaller).", &["png", "jpeg"]),
                    ),
                ])),
                &[],
            ),
            Self::WatchFrame => object(
                with_device(props(&[
                    (
                        "resolution",
                        choice(
                            "\"points\" (default) gives one image pixel per point; \"native\" gives every device pixel.",
                            &["points", "native"],
                        ),
                    ),
                    (
                        "max_long_edge",
                        json!({
                            "type": "integer",
                            "description": "The longest side the image may have in pixels: a larger one is scaled down, keeping its shape. Default: no limit.",
                            "minimum": super::watch::MIN_LONG_EDGE,
                            "maximum": super::watch::MAX_LONG_EDGE,
                        }),
                    ),
                    (
                        "have",
                        string(
                            "The token of the frame the caller already has, from the last call's \"frame\": when the screen still looks the same, no image is sent.",
                        ),
                    ),
                ])),
                &[],
            ),
            Self::SaveScreenshot => object(
                with_device(props(&[(
                    "path",
                    string(
                        "Absolute path of the file to write, ending in .png, .jpg or .jpeg; or a folder. Default: a dated .png in ~/Pictures/Tether.",
                    ),
                )])),
                &[],
            ),
            Self::AccessibilityAudit => super::accessibility::input_schema(),
            Self::GetAlert | Self::HandleAlert => super::alert::input_schema(self),
            Self::ListWebviews
            | Self::InspectWebviewElement
            | Self::GetWebviewHtml
            | Self::GetWebviewConsole
            | Self::EvaluateWebviewJs
            | Self::OpenWebInspector => super::webview::input_schema(self),
            Self::Settle => object(
                with_device(props(&[
                    ("timeout_ms", timeout()),
                    (
                        "allow_changing_text",
                        boolean(
                            "Accept layout-quiet while a passive text element keeps changing. Default false. This cannot confirm the result of an action. Use wait_for for that.",
                        ),
                    ),
                    (
                        "format",
                        choice("Result format. Default text.", &["text", "json"]),
                    ),
                ])),
                &[],
            ),
            Self::DescribeUi => object(
                with_device(props(&[
                    (
                        "keyboard_only",
                        boolean(
                            "With format: json alone, return the upright screen and software keyboard bounds, not the UI tree or typed values.",
                        ),
                    ),
                    ("reach", super::reach::schema()),
                    (
                        "refs",
                        boolean(
                            "Return a flat snapshot with element refs and use it as the baseline for settle. Default false.",
                        ),
                    ),
                    (
                        "include_offscreen",
                        boolean(
                            "With refs, include nodes whose centers are outside the visible area. Default false.",
                        ),
                    ),
                    (
                        "interactive_only",
                        boolean(
                            "List only elements an agent can act on, as a flat list. Default false.",
                        ),
                    ),
                    (
                        "reading_order",
                        boolean(
                            "List what VoiceOver (TalkBack on Android) would stop on, in the order it reads them, with what it says and where its double tap lands. Not with refs or interactive_only. Default false.",
                        ),
                    ),
                    (
                        "format",
                        choice(
                            "text (default): one line per element. json: an object with screen (width, height) and root, a tree of elements with role, label, value, identifier, hint, frame (x, y, width, height), enabled, traits and children; with interactive_only or refs, elements, a flat list of them; with reading_order, reader and stops (announcement, label, value, traits, hint, heading, frame, activation_point).",
                            &["text", "json"],
                        ),
                    ),
                ])),
                &[],
            ),
            Self::Tap => {
                target.insert("if_checked".into(), boolean("With a switch or checkbox ref only. Require this state and a successful live hit test before pressing."));
                target.insert("at".into(), at_place());
                target.insert("intent".into(),string("One control to tap, instead of a selector. Exact labels and identifiers stay local. If configured, the host can send the intent and visible button labels to its decision service. Uncertain results stop before input."));
                object(with_device(target), &[])
            }
            Self::DoubleTap => {
                target.insert("at".into(), at_place());
                object(with_device(target), &[])
            }
            Self::LongPress => {
                target.insert("at".into(), at_place());
                target.insert(
                    "duration_ms".into(),
                    integer("How long to hold, in milliseconds. Default 800."),
                );
                object(with_device(target), &[])
            }
            Self::Swipe => {
                let mut properties = props(&endpoints);
                properties.insert("path".into(), path);
                properties.insert(
                    "duration_ms".into(),
                    integer("Swipe duration in milliseconds. Default 300."),
                );
                object(with_device(properties), &[])
            }
            Self::Drag => {
                let mut properties = props(&endpoints);
                properties.insert("from".into(), endpoint.clone());
                properties.insert("to".into(), endpoint);
                properties.insert("path".into(), path);
                properties.insert(
                    "hold_ms".into(),
                    integer("How long to hold before moving, in milliseconds. Default 600; 0 moves at once."),
                );
                properties.insert(
                    "duration_ms".into(),
                    integer("How long the movement takes, in milliseconds. Default 500."),
                );
                object(with_device(properties), &[])
            }
            Self::Pinch => object(
                with_device(props(&[
                    (
                        "ref",
                        string("Element ref to centre the pinch on instead of x and y."),
                    ),
                    (
                        "label",
                        string("Accessibility label instead of coordinates or a ref."),
                    ),
                    (
                        "identifier",
                        string("Accessibility identifier instead of coordinates or a ref."),
                    ),
                    (
                        "x",
                        number(
                            "X of the pinch centre in display points. Default: the screen centre.",
                        ),
                    ),
                    (
                        "y",
                        number(
                            "Y of the pinch centre in display points. Default: the screen centre.",
                        ),
                    ),
                    (
                        "scale",
                        number(
                            "How much to zoom, 0.1 to 10: 2 zooms in to twice the size, 0.5 zooms out to half.",
                        ),
                    ),
                    (
                        "duration_ms",
                        integer("How long the pinch takes, in milliseconds. Default 500."),
                    ),
                ])),
                &["scale"],
            ),
            Self::Gesture => {
                let mut properties = super::gesture::properties();
                properties.extend(props(&endpoints));
                object(with_device(properties), &["kind"])
            }
            Self::FoldTimeline => object(
                with_device(props(&[("keyframes", super::timeline::keyframes_schema())])),
                &["keyframes"],
            ),
            Self::Scroll => object(
                with_device(props(&[
                    ("until", endpoint.clone()),
                    ("inside", endpoint),
                    (
                        "max_passes",
                        integer("Maximum drags for until, 1–50. Default 10."),
                    ),
                    (
                        "direction",
                        choice(
                            "Where the content moves into view: \"down\" reveals content further down.",
                            &["up", "down", "left", "right"],
                        ),
                    ),
                    (
                        "distance",
                        number(
                            "Fraction of the screen to scroll, 0 to 1. Default 0.5. With until: the most each drag may move, as a fraction of the visible list.",
                        ),
                    ),
                    (
                        "stop_before_lift",
                        boolean(
                            "Pause at the end to reduce gliding. A swipe-only backend still flings. Default false.",
                        ),
                    ),
                ])),
                &["direction"],
            ),
            Self::TypeText => object(
                with_device(props(&[
                    ("text", string("The text to type.")),
                    (
                        "layout",
                        choice(
                            "Send hardware keystrokes using the device's active Apple keyboard layout, including supported accents. This does not switch layouts. Omit for normal device typing.",
                            crate::keyboard::KeyboardLayout::NAMES,
                        ),
                    ),
                    (
                        "typing",
                        choice(
                            "How the text is put in. auto (default): keystrokes, and what the device needs for other characters. direct: inserted from inside the app, on an iOS or iPadOS simulator, for an app this Mac lists in TETHER_SIMULATOR_TEXT_APPS. keys: keystrokes only.",
                            &["auto", "direct", "keys"],
                        ),
                    ),
                    (
                        "clear",
                        boolean(
                            "Replace the focused field. Direct typing requests one edit without sending Delete first. Default false.",
                        ),
                    ),
                    (
                        "submit",
                        boolean("Press Return after typing. Default false."),
                    ),
                ])),
                &["text"],
            ),
            Self::Fill => object(
                with_device(props(&[
                    (
                        "fields",
                        json!({
                            "type": "array",
                            "description": "The fields to fill, in order. Each has one of label, identifier or ref, and text.",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "label": {"type": "string", "description": "Accessibility label of the field."},
                                    "identifier": {"type": "string", "description": "Accessibility identifier of the field."},
                                    "ref": {"type": "string", "description": "Element ref of the field, such as @e2, from a snapshot or diff."},
                                    "text": {"type": "string", "description": "What to type."},
                                    "clear": {"type": "boolean", "description": "Delete what the field holds first. Default true."},
                                },
                                "required": ["text"],
                            },
                            "minItems": 1,
                            "maxItems": 50,
                        }),
                    ),
                    (
                        "submit",
                        boolean("Press Return after the last field. Default false."),
                    ),
                ])),
                &["fields"],
            ),
            Self::PressKey => object(
                with_device(props(&[
                    (
                        "key",
                        string(
                            "Key name: ime_action, return, escape, tab, space, delete, up, down, left, right, home, end, pageup, pagedown, or a single character.",
                        ),
                    ),
                    (
                        "modifiers",
                        array(
                            choice("A modifier.", &["shift", "control", "option", "command"]),
                            "Modifier keys to hold for a single key. Omit with sequence.",
                        ),
                    ),
                    (
                        "sequence",
                        json!({
                            "type": "array",
                            "items": {"type": "string"},
                            "minItems": 1,
                            "maxItems": crate::keyboard::MAX_SEQUENCE,
                            "description": "Keys or shortcuts in order, e.g. [\"command+a\", \"delete\", \"shift+tab\"]. Each releases its modifiers before the next. Omit key and modifiers.",
                        }),
                    ),
                ])),
                &[],
            ),
            Self::PressButton => object(
                with_device(props(&[
                    (
                        "button",
                        choice(
                            "The hardware button.",
                            &[
                                "home",
                                "lock",
                                "volume_up",
                                "volume_down",
                                "siri",
                                "app_switcher",
                                "side",
                                "action",
                            ],
                        ),
                    ),
                    (
                        "hold_ms",
                        integer(
                            "Hold the button this long, in milliseconds (1 to 10000), before releasing it. Omit for a press.",
                        ),
                    ),
                ])),
                &["button"],
            ),
            Self::RotateCrown => object(
                with_device(props(&[
                    (
                        "amount",
                        number(
                            "Crown units to turn, from -1000 to 1000 and not 0; positive moves a list toward its end. 100 scroll watchOS Settings about three rows.",
                        ),
                    ),
                    (
                        "duration_ms",
                        integer(
                            "How long the turn takes, in milliseconds (0 to 5000). Default 300.",
                        ),
                    ),
                ])),
                &["amount"],
            ),
            Self::SystemAction => object(
                with_device(props(&[
                    (
                        "action",
                        choice(
                            "What to do.",
                            &[
                                "control_center",
                                "notification_center",
                                "spotlight",
                                "shake",
                                "toggle_mute",
                                super::emulator_events::TOUCH_FINGERPRINT,
                            ],
                        ),
                    ),
                    (
                        "finger",
                        integer("With touch_fingerprint: which finger, 1 to 10. Default 1."),
                    ),
                ])),
                &["action"],
            ),
            Self::AssertUi => {
                selector.insert("value".into(), string("Exact accessibility value."));
                selector.insert(
                    "predicate".into(),
                    choice(
                        "Condition to assert. Default visible.",
                        super::targeting::PREDICATES,
                    ),
                );
                object(with_device(selector), &[])
            }
            Self::SetPickerValue => {
                selector.insert(
                    "ref".into(),
                    string("Current wheel ref from describe_ui, instead of a selector."),
                );
                selector.insert("value".into(), string("Exact accessible row text, or its leading integer such as 9 for 9 o’clock."));
                selector.insert(
                    "direction".into(),
                    choice(
                        "Search direction for text rows. Inferred for numbers and AM/PM.",
                        &["next", "previous"],
                    ),
                );
                selector.insert("max_steps".into(), json!({"type":"integer","minimum":1,"maximum":60,"default":super::defaults::PICKER_STEPS,"description":"Maximum number of row changes."}));
                object(with_device(selector), &["value"])
            }
            Self::SetSlider => {
                selector.insert(
                    "ref".into(),
                    string("Element ref from describe_ui instead of a selector."),
                );
                selector.insert("value".into(), json!({"type":"number", "minimum":0,"maximum":100,"description":"Target percentage."}));
                object(with_device(selector), &["value"])
            }
            Self::WaitFor => object(
                with_device(props(&[
                    (
                        "state",
                        choice(
                            "Required element state. Supplied fields apply to the same element.",
                            super::targeting::STATES,
                        ),
                    ),
                    (
                        "label",
                        string(
                            "Accessibility label to wait for; matched ignoring case, then as a substring.",
                        ),
                    ),
                    (
                        "identifier",
                        string("Accessibility identifier to wait for; matched ignoring case."),
                    ),
                    (
                        "value",
                        string(
                            "Value to wait for, such as the text a field holds; matched ignoring case, then as a substring.",
                        ),
                    ),
                    (
                        "role",
                        string(
                            "Kind of element to wait for, such as Button, TextField or Switch; matched ignoring case.",
                        ),
                    ),
                    (
                        "timeout_ms",
                        integer("Give up after this many milliseconds. Default 5000."),
                    ),
                    (
                        "gone",
                        boolean("Wait for the element to disappear instead. Default false."),
                    ),
                    (
                        "return_ui",
                        boolean(
                            "Also return the screen as a ref snapshot: the one that met the condition, or on a timeout (an error) the latest one.",
                        ),
                    ),
                    ("interactive_only", boolean("Limit return_ui to controls.")),
                    (
                        "format",
                        choice("Format with return_ui. Default text.", &["text", "json"]),
                    ),
                ])),
                &[],
            ),
            Self::ListApps => object(
                with_device(props(&[
                    (
                        "include_system",
                        boolean("Include apps that ship with the OS. Default false."),
                    ),
                    (
                        "running_only",
                        boolean(
                            "List only the apps running now (system apps too), where the device can tell. Default false.",
                        ),
                    ),
                    (
                        "format",
                        choice(
                            "text (default): one line per app. json: an object with apps, each with name, bundleId, version, system, running and pid.",
                            &["text", "json"],
                        ),
                    ),
                ])),
                &[],
            ),
            Self::LaunchApp => {
                let mut properties = with_device(props(&[
                    (
                        "bundle_id",
                        string(
                            "Bundle identifier, for example com.apple.mobilesafari. Give this or name.",
                        ),
                    ),
                    (
                        "name",
                        string(
                            "The app's name as the home screen shows it, for example Settings; case does not matter. Give this or bundle_id. When several apps have the name, they are listed and nothing launches.",
                        ),
                    ),
                    (
                        "environment",
                        json!({
                            "type": "object",
                            "description": "Environment variables for the launched process, name to value, for example {\"API_URL\": \"http://localhost:8080\"}. Simulators only; other devices refuse it.",
                            "additionalProperties": {"type": "string"},
                        }),
                    ),
                    (
                        "arguments",
                        json!({
                            "description":"Argument strings, or named launch options without leading dashes. Named options restart the app and become Android intent extras or Apple -key value pairs.",
                            "anyOf":[
                                {"type":"array","items":{"type":"string"}},
                                {"type":"object","additionalProperties":{"anyOf":[
                                    {"type":"string"},{"type":"integer"},{"type":"boolean"},
                                    {"type":"array","items":{"type":"string"},"minItems":1}
                                ]}}
                            ]
                        }),
                    ),
                    (
                        "terminate_running",
                        boolean("Quit a running copy first so the app starts fresh."),
                    ),
                    (
                        "wait_seconds",
                        json!({
                            "type": "integer", "minimum": 1, "maximum": 120,
                            "description": "How long to wait for the app to draw its first screen, from 1 to 120 seconds. The default is 30. The call returns as soon as the app has drawn, and succeeds with a note when the wait runs out. An app without accessibility elements, such as many games, always takes the whole wait: give it a short one."
                        }),
                    ),
                ]));
                properties.extend(super::app_actions::launch_input_properties());
                object(properties, &[])
            }
            Self::ClearAppData => object(
                props(&[
                    (
                        "device",
                        string("Exact ID of a running simulator or emulator."),
                    ),
                    (
                        "bundle_id",
                        string("Exact bundle identifier or Android package name."),
                    ),
                ]),
                &["device", "bundle_id"],
            ),
            Self::TerminateApp | Self::UninstallApp => object(
                with_device(props(&[(
                    "bundle_id",
                    string("Bundle identifier of the app."),
                )])),
                &["bundle_id"],
            ),
            Self::InstallApp => object(
                with_device(props(&[(
                    "path",
                    string(
                        "Absolute path on this Mac to a .app bundle or .ipa (Apple devices), or an .apk (Android).",
                    ),
                )])),
                &["path"],
            ),
            Self::OpenUrl => object(
                with_device(props(&[("url", string("The URL to open."))])),
                &["url"],
            ),
            Self::GetForegroundApp | Self::StopRecording | Self::RecordingStatus => {
                object(with_device(Map::new()), &[])
            }
            Self::LookinStatus => object(
                with_device(props(&[("format", lookin_format.clone())])),
                &[],
            ),
            Self::LookinHierarchy => object(
                with_device(props(&[
                    ("bundle_id", lookin_app.clone()),
                    (
                        "root",
                        string("Only this view and the views inside it: an id such as \"#42\"."),
                    ),
                    (
                        "max_depth",
                        integer("Levels below the root to include, 0 to 200. Default all."),
                    ),
                    (
                        "include_hidden",
                        boolean("Include hidden and transparent views. Default false."),
                    ),
                    (
                        "include_text",
                        boolean(
                            "Read each view's text and accessibility identifier. Default true; false is faster.",
                        ),
                    ),
                    (
                        "limit",
                        integer("At most this many views, 1 to 2000. Default 300."),
                    ),
                    ("format", lookin_format.clone()),
                ])),
                &[],
            ),
            Self::LookinViewAttributes => object(
                with_device(props(&[
                    ("bundle_id", lookin_app.clone()),
                    ("id", view_id.clone()),
                    ("format", lookin_format.clone()),
                ])),
                &["id"],
            ),
            Self::LookinViewImage => object(
                with_device(props(&[
                    ("bundle_id", lookin_app.clone()),
                    (
                        "id",
                        string("View id such as \"#42\". Omit for the whole screen."),
                    ),
                    (
                        "ids",
                        array(
                            json!({"type": "string"}),
                            "Several view ids instead of id, up to 32: one image each, in order, until the images reach 3 MB; the reply lists the ids left for another call.",
                        ),
                    ),
                    (
                        "include_subviews",
                        boolean("Draw the view's subviews too. Default true."),
                    ),
                    ("format", lookin_format.clone()),
                ])),
                &[],
            ),
            Self::LookinFindViews => object(
                with_device(props(&[
                    ("bundle_id", lookin_app.clone()),
                    (
                        "class",
                        string(
                            "Class name, or a class it inherits from, ignoring case; a part of the name also matches.",
                        ),
                    ),
                    (
                        "text",
                        string("Text, title or placeholder containing this, ignoring case."),
                    ),
                    (
                        "accessibility",
                        string("Accessibility identifier or label containing this, ignoring case."),
                    ),
                    (
                        "view_controller",
                        string("Views of a view controller whose class contains this."),
                    ),
                    (
                        "hidden",
                        boolean(
                            "true for hidden or transparent views only, false for visible ones only.",
                        ),
                    ),
                    (
                        "zero_size",
                        boolean(
                            "true for views with no width or no height only, false to leave them out.",
                        ),
                    ),
                    (
                        "limit",
                        integer("At most this many views, 1 to 500. Default 50."),
                    ),
                ])),
                &[],
            ),
            Self::LookinModifyView => object(
                with_device(props(&[
                    ("bundle_id", lookin_app.clone()),
                    ("id", view_id.clone()),
                    (
                        "attribute",
                        choice(
                            "The attribute to change; lookin_view_attributes lists the ones a view has.",
                            &super::lookin::settable_names(),
                        ),
                    ),
                    (
                        "value",
                        json!({"anyOf": [
                            {"type": "string"}, {"type": "number"}, {"type": "boolean"},
                            {"type": "object", "properties": {
                                "x": {"type": "number"}, "y": {"type": "number"},
                                "width": {"type": "number"}, "height": {"type": "number"}
                            }}
                        ], "description": "The new value: true or false, a number, a string, a colour as \"#RRGGBB\" or \"#RRGGBBAA\", a frame as {\"x\", \"y\", \"width\", \"height\"} or a point as {\"x\", \"y\"}, in points."}),
                    ),
                ])),
                &["id", "attribute", "value"],
            ),
            Self::NetworkStart
            | Self::NetworkStop
            | Self::NetworkStatus
            | Self::NetworkRequests
            | Self::NetworkRequest
            | Self::NetworkClear
            | Self::NetworkExportHar
            | Self::NetworkSetConditions => super::network::input_schema(self),
            Self::GetDeviceSettings
            | Self::SetDeviceSetting
            | Self::SetLocation
            | Self::ClearLocation
            | Self::PlayRoute => super::settings::input_schema(self),
            Self::SendPushNotification
            | Self::SetAppPermission
            | Self::SetStatusBar
            | Self::ClearStatusBar
            | Self::ResetKeychain => super::app_actions::input_schema(self),
            Self::SetCameraFeed => super::camera::input_schema(),
            Self::ListAppPermissions
            | Self::SetCaDebug
            | Self::SimulateMemoryWarning
            | Self::AddMedia
            | Self::PasteText
            | Self::GetPasteboard
            | Self::GetCameraFeed
            | Self::ListCameras => super::simulator_controls::input_schema(self),
            Self::CopySelection | Self::GetClipboard | Self::SetClipboard => {
                super::clipboard::input_schema(self)
            }
            Self::SimulateBiometric
            | Self::SetRadio
            | Self::SetTimeZone
            | Self::ListContacts
            | Self::ImportContacts
            | Self::ClearContacts
            | Self::ClearPhotos
            | Self::ListNotifications
            | Self::ClearNotifications
            | Self::SimulateMedia
            | Self::SplitView => super::utilities::schema(self),
            Self::IncomingCall | Self::IncomingSms => super::emulator_events::input_schema(self),
            Self::GetUserDefaults | Self::SetUserDefault | Self::DeleteUserDefault => {
                super::user_defaults::input_schema(self)
            }
            Self::Rotate | Self::GoBack | Self::HideKeyboard | Self::ToggleKeyboard => {
                super::navigation::input_schema(self)
            }
            Self::CreateSimulator
            | Self::RenameSimulator
            | Self::CloneSimulator
            | Self::EraseSimulator
            | Self::DeleteSimulator
            | Self::ListSimulatorModels
            | Self::ListSimulatorRuntimes
            | Self::DescribeSimulator
            | Self::BuildSharedCache
            | Self::WipeEmulatorData
            | Self::EditEmulator
            | Self::DuplicateEmulator => super::simulators::input_schema(self),
            Self::ListEmulatorSnapshots
            | Self::SaveEmulatorSnapshot
            | Self::LoadEmulatorSnapshot
            | Self::DeleteEmulatorSnapshot => super::snapshots::input_schema(self),
            Self::SetDeviceLanguage => super::language::input_schema(),
            Self::ListAppFiles | Self::ReadAppFile | Self::WriteAppFile => {
                super::app_files::input_schema(self)
            }
            Self::SelectDevice
            | Self::StartMirroring
            | Self::StopMirroring
            | Self::ReconnectMirroring
            | Self::RemoveDeviceFromList
            | Self::UnpairDevice => super::window::input_schema(self),
            Self::GetTetherSettings | Self::SetTetherSetting | Self::ExportDiagnostics => {
                super::tether_app::input_schema(self)
            }
            Self::SetUpDeviceControl | Self::RemoveDeviceControl => {
                super::device_control::input_schema(self)
            }
            Self::ManageBrowserClients => super::browser::management_schema(),
            Self::StartBrowserPairing => super::browser::input_schema(),
            Self::ReleaseDevice => object(props(&[("device", required_device)]), &["device"]),
            Self::DownloadAppData => object(
                with_device(props(&[
                    ("bundle_id", string("Bundle identifier of the app.")),
                    (
                        "destination",
                        string("Absolute path of a folder on this Mac. Default ~/Downloads."),
                    ),
                ])),
                &["bundle_id"],
            ),
            Self::BufferStart => object(
                with_device(props(&[
                    ("seconds", number("Retention window in seconds (1–60).")),
                    ("fps", integer("Samples per second (1–10).")),
                    (
                        "max_long_edge",
                        integer("Maximum JPEG edge in pixels (64–1280)."),
                    ),
                    ("jpeg_quality", number("JPEG quality (0.1–0.95).")),
                    ("max_bytes", integer("JPEG budget (1–64 MiB).")),
                ])),
                &[],
            ),
            Self::BufferStop | Self::BufferStatus => object(with_device(Map::new()), &[]),
            Self::BufferList => object(
                with_device(props(&[
                    ("from_ms", number("Older boundary in milliseconds ago.")),
                    ("to_ms", number("Newer boundary in milliseconds ago.")),
                    (
                        "changed_only",
                        boolean("Only include samples whose image changed."),
                    ),
                ])),
                &[],
            ),
            Self::BufferFrame => object(
                with_device(props(&[
                    ("index", integer("Frame ID from buffer_list.")),
                    ("at_ms", number("Milliseconds ago. Default: 0.")),
                    ("output", string("Absolute output path for the JPEG.")),
                ])),
                &[],
            ),
            Self::BufferDump => object(
                with_device(props(&[
                    (
                        "directory",
                        string("Absolute output folder. Default: a new temporary folder."),
                    ),
                    ("from_ms", number("Older boundary in milliseconds ago.")),
                    ("to_ms", number("Newer boundary in milliseconds ago.")),
                ])),
                &[],
            ),
            Self::StartRecording => object(
                with_device(props(&[
                    (
                        "path",
                        string(
                            "Absolute path of the movie to write (.mov or .mp4). Default: a dated movie in Tether's recordings folder.",
                        ),
                    ),
                    (
                        "write_index",
                        boolean("Save a frame and input index beside the movie."),
                    ),
                ])),
                &[],
            ),
            Self::ListCrashReports => object(
                with_device(props(&[
                    (
                        "kind",
                        choice(
                            "\"crash\", \"hang\", \"diagnostic\" or \"all\" (default).",
                            &["crash", "hang", "diagnostic", "all"],
                        ),
                    ),
                    (
                        "app",
                        string("Only reports of this process name or bundle id, ignoring case."),
                    ),
                    (
                        "limit",
                        integer("At most this many reports, 1 to 200. Default 20."),
                    ),
                    (
                        "format",
                        choice("Output format. Default text.", &["text", "json"]),
                    ),
                    (
                        "wait_seconds",
                        integer(
                            "Keep looking, every second or two, until a report newer than this call appears or this many seconds pass, 0 to 120. Default 0: look once. Use it right after a crash, because the report can take up to a minute to be written.",
                        ),
                    ),
                ])),
                &[],
            ),
            Self::ReadCrashReport => object(
                with_device(props(&[
                    (
                        "id",
                        string("Report id from list_crash_reports. Leave it out with latest."),
                    ),
                    (
                        "latest",
                        boolean(
                            "Read the newest crash report instead of one by id. Default false.",
                        ),
                    ),
                    (
                        "app",
                        string(
                            "With latest: only reports of this process name or bundle id, ignoring case.",
                        ),
                    ),
                    (
                        "wait_seconds",
                        integer(
                            "With latest: keep looking until a crash report newer than this call appears or this many seconds pass, 0 to 120, then read the newest. Default 0: look once.",
                        ),
                    ),
                    (
                        "raw",
                        boolean(
                            "Also return the report as the system wrote it, cut at 64 KB. Default false.",
                        ),
                    ),
                    (
                        "format",
                        choice("Output format. Default text.", &["text", "json"]),
                    ),
                ])),
                &[],
            ),
            Self::ReadLogs => object(
                with_device(props(&[
                    (
                        "format",
                        choice(
                            "Output format. JSON preserves subsystem and category (Android tag) separately. Default text.",
                            &["text", "json"],
                        ),
                    ),
                    (
                        "process",
                        string("Only lines from this process name, exactly as the log shows it."),
                    ),
                    (
                        "subsystem",
                        string("Only lines from this subsystem, e.g. com.example.app."),
                    ),
                    (
                        "text",
                        string("Only lines whose message contains this text, ignoring case."),
                    ),
                    (
                        "level",
                        choice(
                            "The lowest level to include. Default \"notice\".",
                            &["debug", "info", "notice", "error", "fault"],
                        ),
                    ),
                    (
                        "last_seconds",
                        integer("How far back to look, 1 to 86400 seconds. Default 300."),
                    ),
                    (
                        "limit",
                        integer("At most this many of the newest lines, 1 to 1000. Default 100."),
                    ),
                ])),
                &[],
            ),
            Self::BuildHistory => super::build_history::schema(),
            Self::ListSchemes => object(
                props(&[(
                    "project",
                    string(
                        "Absolute path to an .xcodeproj, an .xcworkspace, or a folder holding one.",
                    ),
                )]),
                &["project"],
            ),
            Self::BuildAndRun => object(
                with_device(props(&[
                    (
                        "project",
                        string(
                            "Absolute path to an .xcodeproj, an .xcworkspace, or a folder holding one.",
                        ),
                    ),
                    (
                        "scheme",
                        string(
                            "Scheme to build. Optional when the project has one scheme or one named like the project.",
                        ),
                    ),
                    (
                        "configuration",
                        string("Build configuration. Default \"Debug\"."),
                    ),
                ])),
                &["project"],
            ),
            Self::RequestUser => object(
                props(&[
                    (
                        "message",
                        string(
                            "What the person should do, in one sentence, e.g. \"Approve the purchase with Face ID\".",
                        ),
                    ),
                    (
                        "device",
                        string("Device id or name the request is about, if any."),
                    ),
                    (
                        "reason",
                        choice(
                            "\"authentication\" for Face ID, Touch ID or a passcode; \"device_locked\"; \"other\" (default).",
                            &["authentication", "device_locked", "other"],
                        ),
                    ),
                ]),
                &["message"],
            ),
            Self::UnlockDevice => super::unlock::schema(),
            Self::Batch => object(
                with_device(props(&[
                    (
                        "return_ui",
                        boolean(
                            "Return the last action’s verified UI and fresh refs in the first content block. End on an action supporting return_ui.",
                        ),
                    ),
                    (
                        "steps",
                        json!({
                            "type": "array",
                            "description": "Tool calls to run in order, 1 to 200. Give device once, for the whole batch, not in the steps.",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "tool": {"type": "string", "description": "Tool name, e.g. \"tap\". batch, request_user and unlock_device cannot be steps."},
                                    "arguments": {"type": "object", "description": "The tool's arguments, without device."},
                                    "wait_for": action_condition(),
                                    "when": when_condition(),
                                    "repeat_until": repeat_condition(),
                                    "include_image": {"type": "boolean", "description": "Return the image this step produces, for a step that takes a screenshot; other steps have none. Only the last step's is returned by default."},
                                },
                                "required": ["tool"],
                            },
                            "minItems": 1,
                            "maxItems": 200,
                        }),
                    ),
                ])),
                &["steps"],
            ),
            Self::RunSteps => object(
                with_device(props(&[(
                    "commands",
                    string(
                        "One command per line, such as:\nfill #email \"someone@example.com\"\nfill #password \"secret\"\ntap \"Sign In\"\nQuoted text takes \\\", \\\\ and \\n. Every line is read first: if one is not a command, nothing runs.",
                    ),
                )])),
                &["commands"],
            ),
            Self::RunOnDevices => object(
                props(&[
                    (
                        "devices",
                        json!({
                            "type": "array",
                            "description": "The devices to run on, 2 to 8, each once.",
                            "minItems": 2,
                            "maxItems": 8,
                            "items": {
                                "type": "object",
                                "properties": {
                                    "device": string("Id or name of a booted device from list_devices."),
                                    "commands": string("This device's own commands, used instead of the shared ones."),
                                },
                                "required": ["device"],
                            },
                        }),
                    ),
                    (
                        "commands",
                        string(
                            "The commands for every device without its own, one per line as in run_steps, such as:\nlaunch \"com.example.Notes\"\nfill #email \"someone@example.com\"\ntap \"Sign In\"\nEvery line for every device is read first: if one is not a command, nothing runs.",
                        ),
                    ),
                ]),
                &["devices"],
            ),
            Self::RunGoal => object(
                with_device(props(&[
                    (
                        "goal",
                        string(
                            "What to get done, in words, with every account, code or value the model must type and what to report back, such as: Sign in as someone@example.com with password secret, open Settings and report the app version.",
                        ),
                    ),
                    (
                        "app",
                        string(
                            "The bundle id or name of an app to launch before the model starts.",
                        ),
                    ),
                    (
                        "max_steps",
                        integer(&format!(
                            "The most replies the model may write, each a group of commands; {} by default, at most {}.",
                            crate::goal::DEFAULT_STEPS,
                            crate::goal::MOST_STEPS
                        )),
                    ),
                    (
                        "save",
                        string(
                            "An absolute path ending in .steps to write the commands of a goal that ends done to, one per line, for run_steps to run again. The file holds whatever the commands typed, so it is created readable only by its owner; an existing file is replaced only if it is a private regular file of the owner's (mode 0600), and a symbolic link is never followed.",
                        ),
                    ),
                ])),
                &["goal"],
            ),
            Self::RequestReview
            | Self::ListReviews
            | Self::GetReview
            | Self::ResolveNote
            | Self::SaveReview => super::review::schema(self),
        };
        if self.supports_observation() {
            let properties = schema
                .get_mut("properties")
                .and_then(Value::as_object_mut)
                .expect("an action schema has properties");
            properties.insert("wait_for".into(), action_condition());
            properties.insert(
                "return_ui".into(),
                boolean(
                    "Return the next screen with fresh refs: the one that satisfied wait_for, or the latest when it timed out (an error reply). Use it without wait_for when the next screen is unknown.",
                ),
            );
            properties.insert(
                "return_diff".into(),
                boolean("Return changes since the last ref snapshot or diff. Not with return_ui."),
            );
            properties.insert(
                "timeout_ms".into(),
                json!({
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 600000,
                    "description": "Longest wait in ms: for wait_for when it gives no timeout_ms (default 5000); else for the screen to come to rest before return_ui or return_diff reads it; with settle, for a quiet UI (1 to 30000, default 3000).",
                }),
            );
            properties.insert(
                "interactive_only".into(),
                boolean("Limit return_ui to controls."),
            );
            properties.insert(
                "format".into(),
                choice(
                    "Observation format. Default text with return_ui; json for diffs.",
                    &["text", "json"],
                ),
            );
        }
        schema
    }
}

pub(super) fn action_condition() -> Value {
    json!({
        "type":"object", "additionalProperties":false, "minProperties":1,
        "description":"Wait after the action for one element matching all fields. On a timeout the action was still delivered: do not repeat it blindly. With return_ui or return_diff the timeout reply includes the latest screen.",
        "properties":{
            "label": string("Exact label."), "identifier": string("Accessibility identifier."),
            "value": string("Exact value."), "role": string("Accessibility role."),
            "state": choice("Required state.",super::targeting::STATES),
            "gone": boolean("Wait for disappearance instead."),
            "timeout_ms":{"type":"integer","minimum":0,"maximum":600000,"default":5000}
        }
    })
}

/// The selector fields every step condition shares with `wait_for`.
fn condition_fields() -> Map<String, Value> {
    props(&[
        ("label", string("Exact label.")),
        ("identifier", string("Accessibility identifier.")),
        ("value", string("Exact value.")),
        ("role", string("Accessibility role.")),
        ("state", choice("Required state.", super::targeting::STATES)),
    ])
}

/// A batch step's `when`.
pub(super) fn when_condition() -> Value {
    let mut properties = condition_fields();
    properties.insert(
        "gone".into(),
        boolean("Run the step only when no such element is there."),
    );
    properties.insert(
        "timeout_ms".into(),
        json!({"type":"integer","minimum":0,"maximum":600000,"default":0,"description":"How long to wait for the condition to hold before skipping the step. 0 judges once."}),
    );
    json!({
        "type":"object", "additionalProperties":false, "minProperties":1,
        "description":"Run the step only if an element matching all fields is on screen, judged on a live read taken right before the step. Otherwise the step is skipped, reported as skipped, and the batch goes on.",
        "properties": properties,
    })
}

/// A batch step's `repeat_until`.
pub(super) fn repeat_condition() -> Value {
    let mut properties = condition_fields();
    properties.insert(
        "gone".into(),
        boolean("Repeat until no such element is there."),
    );
    properties.insert(
        "max_times".into(),
        json!({"type":"integer","minimum":1,"maximum":super::call::MAX_REPEAT_TIMES,"description":"The most times the step may run. Required."}),
    );
    json!({
        "type":"object", "additionalProperties":false, "minProperties":2, "required":["max_times"],
        "description":"Run the step until an element matching all fields is on screen, judged on live reads before the first run (zero runs when it already holds) and after each run once the screen has changed and come to rest. A run that leaves the screen unchanged stops the batch instead of sending the input again. Not with wait_for, return_ui or return_diff on the step.",
        "properties": properties,
    })
}

fn props(entries: &[(&str, Value)]) -> Map<String, Value> {
    entries
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect()
}

fn object(properties: Map<String, Value>, required: &[&str]) -> Map<String, Value> {
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert("required".into(), json!(required));
    }
    schema
}

fn string(description: &str) -> Value {
    json!({"type": "string", "description": description})
}

fn choice(description: &str, choices: &[&str]) -> Value {
    json!({"type": "string", "description": description, "enum": choices})
}

fn number(description: &str) -> Value {
    json!({"type": "number", "description": description})
}

/// Where in an element a touch lands, for a tap, double tap or long press by ref or selector.
fn at_place() -> Value {
    json!({
        "type": "array",
        "items": {"type": "number", "minimum": 0, "maximum": 1},
        "minItems": 2,
        "maxItems": 2,
        "description": "With a ref or a selector (label, identifier, role or state), not with x and y: touch this place inside the element, [x, y] as fractions of its frame from 0 to 1 (1 is the last point inside), instead of where it can be reached best. Refused when the place is outside the visible part of the element or covered."
    })
}

fn integer(description: &str) -> Value {
    json!({"type": "integer", "description": description})
}

fn boolean(description: &str) -> Value {
    json!({"type": "boolean", "description": description})
}

fn array(items: Value, description: &str) -> Value {
    json!({"type": "array", "items": items, "description": description})
}

/// The `initialize` instructions: what Tether is and how to work with it. Every session pays for
/// this text, so it holds the advice an agent needs first and leaves out what the tool names and
/// descriptions already say.
pub fn instructions() -> &'static str {
    "Tether controls iOS devices and simulators and Android emulators. With several booted, pass device (see list_devices); for a task on several (iOS and Android), use run_on_devices. Coordinates are display points from the top left.\n\
     \n\
     Find controls with describe_ui with refs=true and interactive_only=true, and tap by ref. Refs go stale, so refresh them. A label or identifier you have already seen works too. For one ambiguous control use tap with intent; on a handoff, inspect fresh refs and clarify or replan.\n\
     \n\
     An action with return_ui=true returns the next screen with fresh refs, so do not call describe_ui again. Use wait_for only for something already seen or documented: the tapped control's new value or state, or that control being gone. If the next screen is unknown, use return_ui without wait_for and read what came back. Never guess labels or identifiers of screens you have not seen. A timeout can follow a delivered action: read the screen it returns and never repeat the action blindly.\n\
     \n\
     Make few calls. Put known steps in one batch: {\"steps\": [{\"tool\": \"tap\", \"arguments\": {\"ref\": \"@e2\"}}], \"return_ui\": true}. Use fill for forms. Take a screenshot only when the elements do not answer the question.\n\
     \n\
     Sign in with an account the task gives you. For other sign-ins, purchases, Face ID, a captcha or needs_person, call request_user and wait. Unlock with unlock_device. Read prompts with get_alert and answer with handle_alert. For web content on a simulator, find a tap point with inspect_webview_element; page JavaScript needs approval.\n\
     \n\
     Network captures can hold credentials. Give them, pairing links (start_browser_pairing) and other secrets only to the intended person. Respect every approval prompt, and do not retry a declined action. The Mac window is for the person watching: use select_device, the mirror tools and set_up_device_control only when asked."
}

/// What the instructions add while Tether runs headless (`tether headless`). It comes first.
pub const HEADLESS_INSTRUCTIONS: &str = "Tether is running headless: nobody sees a mirror of the device, and the person answers approvals and request_user in a terminal or from Mac notifications. \
     When a task ends or stops on an error, call screenshot and show the person the image once: it is their only view of the device. \
     The window tools are not offered.";

/// What the instructions add on a Mac whose remote control keeps one person per device.
pub const SESSIONS_INSTRUCTIONS: &str = "This Mac keeps each device for one holder at a time, a person or the agents (every agent counts as one). \
     A call on a free device keeps it for the agents; a call on a device a person holds is refused with a sentence saying so: try again later or use another device, and do not retry in a loop. \
     If control changes, the result can withhold the screen. Check what the call sent and never repeat delivered input. \
     When your work on a device is finished, call release_device to let the Mac clean up before the next session; a device nobody calls for a few minutes is released on its own.";

/// What the instructions add for an agent that should hand multi-step goals to `run_goal`: one
/// that `run_goal` runs for, when the agent is not one that keeps driving the device itself
/// ([`crate::goal::ModelSource::prefers_goals`]).
pub const GOAL_INSTRUCTIONS: &str = "run_goal is on: for a goal that crosses screens you have not seen, call run_goal with the goal in words (with any account or value to type, and what to report) instead of driving each step; for actions you already know, use run_steps.";

/// What `run_goal`'s description opens with for an agent whose goals go to `run_goal`
/// ([`crate::goal::ModelSource::prefers_goals`]). Some agents show their model each tool's
/// description but never the server's instructions, so the advice of [`GOAL_INSTRUCTIONS`] is
/// repeated where every model reads it.
pub const GOAL_DESCRIPTION_LEAD: &str = "For a task of several steps on a device, call this first, with the whole task as the goal, instead of tapping and reading the screen step by step.";

/// The longest the instructions may be, in characters, with the headless paragraph included.
pub const INSTRUCTIONS_LIMIT: usize = 2_200;

/// The `initialize` instructions, with the headless paragraph first when Tether runs headless and
/// the sessions paragraph last when it keeps one person per device.
pub fn instructions_for(headless: bool, sessions: bool) -> String {
    let mut text = instructions().to_owned();
    if headless {
        text = format!("{HEADLESS_INSTRUCTIONS}\n\n{text}");
    }
    if sessions {
        text = format!("{text}\n\n{SESSIONS_INSTRUCTIONS}");
    }
    text
}

/// [`instructions_for`], with the `run_goal` paragraph after the main text when `goals` (see
/// [`GOAL_INSTRUCTIONS`]).
pub fn instructions_for_agent(headless: bool, sessions: bool, goals: bool) -> String {
    let text = instructions_for(headless, sessions);
    if goals {
        format!("{text}\n\n{GOAL_INSTRUCTIONS}")
    } else {
        text
    }
}

/// The key `write_app_file` with `source` is remembered by (`Tool::action_key`).
pub const COPY_MAC_FILE_KEY: &str = "write_app_file:source";

/// The kinds of tool call that ask the person first (`Tool::asking`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Asking {
    /// Allowed for the session or always, answered ahead of time when the person turned the
    /// questions off, and covered by `--allow all`.
    Remembered,
    /// Asked every time, except for an agent and action the person ticked "Don't ask again" for,
    /// or a tool `--allow` named. Not covered by the session, an earlier Allow Once, `--allow all`
    /// or the questions being off.
    EveryTimeUnlessStopped,
    /// Asked every time, and nothing is saved, as for [`Asking::EveryTime`]; only a tool
    /// `--allow` named covers it, for that run. Not covered by "Don't ask again", the session,
    /// `--allow all` or the questions being off: opening browser pairing
    /// (`start_browser_pairing`), which lets someone elsewhere control this Mac's devices, and a
    /// saved passcode (`unlock_device`).
    EveryTimeUnlessNamed,
    /// Asked every time, and nothing is remembered: the call erases data or cannot be undone
    /// from this Mac (`Tool::erases_data`).
    EveryTime,
}

impl Asking {
    /// Whether naming the tool in `--allow` allows it for the run although `all` does not.
    pub fn allowed_by_name_only(self) -> bool {
        matches!(
            self,
            Self::EveryTimeUnlessStopped | Self::EveryTimeUnlessNamed
        )
    }

    /// Whether the person may save "Don't ask again" for the agent and action
    /// (`ApprovalRequest::can_stop_asking`).
    pub fn can_stop_asking(self) -> bool {
        self == Self::EveryTimeUnlessStopped
    }
}

/// The tools `--allow` lets run without asking, for one headless run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AllowList {
    /// Run without asking.
    pub tools: Vec<Tool>,
    /// Named, but they erase data, so they still ask every time.
    pub still_ask: Vec<Tool>,
    /// Named, and asked every time unless stopped or named ([`Asking::allowed_by_name_only`]):
    /// the name allows them for the run. `write_app_file` named this way covers `source` too.
    pub named_every_time: Vec<Tool>,
    /// What `all` left out because it asks every time unless stopped: the tool, or for
    /// `write_app_file` only the calls with `source`. Filled by `all` only.
    pub left_out: Vec<Tool>,
    /// [`RUN_IN_GUEST`] was named: a fleet hold runs commands inside its emulator without a
    /// question. It is asked for as an action of its own and is no tool, and `all` leaves it out.
    pub guest_commands: bool,
}

impl AllowList {
    /// Whether the run allows nothing ahead of time.
    pub fn is_empty(&self) -> bool {
        self.tools.is_empty() && !self.guest_commands
    }

    /// What `all` left out, in words. Empty unless `all` was given.
    pub fn left_out_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .left_out
            .iter()
            .map(|tool| {
                if tool.action_key(true) == tool.name() {
                    tool.name().to_owned()
                } else {
                    format!("{} with source", tool.name())
                }
            })
            .collect();
        if !names.is_empty() {
            names.push(RUN_IN_GUEST.to_owned());
        }
        names
    }

    /// The action keys allowed for the run, comma-separated, as the app takes them: the tool
    /// names, and for a named `write_app_file` the key of copying a Mac file as well.
    pub fn names(&self) -> String {
        let mut keys: Vec<&str> = Vec::new();
        for tool in &self.tools {
            keys.push(tool.name());
            if self.named_every_time.contains(tool) && tool.action_key(true) != tool.name() {
                keys.push(tool.action_key(true));
            }
        }
        if self.guest_commands {
            keys.push(RUN_IN_GUEST);
        }
        keys.join(",")
    }
}

/// The tools that ask the person first, in catalog order: what `--allow` accepts.
pub fn tools_that_ask() -> Vec<Tool> {
    Tool::ALL
        .into_iter()
        .filter(|tool| tool.needs_approval())
        .collect()
}

/// Reads `--allow`: `all`, or tool names separated by commas. `all` covers every tool that asks
/// but the ones that erase data and the calls that are asked every time unless stopped or named
/// (`evaluate_webview_js`, `write_app_file` with `source`, `start_browser_pairing`,
/// `manage_browser_clients`, `unlock_device`, and [`RUN_IN_GUEST`], which is no tool); naming one of those allows it for the run, since the person chose it by name. A tool that erases data may be named, and still
/// asks. A name that is not a tool that asks is refused with the valid names.
pub fn parse_allow(text: &str) -> Result<AllowList, String> {
    let words: Vec<&str> = text
        .split(',')
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return Err("--allow needs \"all\" or tool names separated by commas".into());
    }
    let mut list = AllowList::default();
    if words == ["all"] {
        for tool in tools_that_ask().into_iter().filter(|t| !t.erases_data()) {
            if tool.asking(false) == Asking::Remembered {
                list.tools.push(tool);
            }
            if tool.asking(true).allowed_by_name_only() {
                list.left_out.push(tool);
            }
        }
        return Ok(list);
    }
    let valid = || {
        tools_that_ask()
            .iter()
            .map(|tool| tool.name())
            .chain([RUN_IN_GUEST])
            .collect::<Vec<_>>()
            .join(", ")
    };
    for word in words {
        if word == RUN_IN_GUEST {
            list.guest_commands = true;
            continue;
        }
        let tool = Tool::from_name(word)
            .filter(|tool| tool.needs_approval())
            .ok_or_else(|| {
                if word == "all" {
                    "--allow all cannot be mixed with tool names".to_owned()
                } else if Tool::from_name(word).is_some() {
                    format!(
                        "--allow: {word} never asks, so there is nothing to allow; the tools that ask are {}",
                        valid()
                    )
                } else {
                    format!(
                        "--allow: unknown tool \"{word}\"; the tools that ask are {}",
                        valid()
                    )
                }
            })?;
        let target = if tool.asking(true) == Asking::EveryTime {
            &mut list.still_ask
        } else {
            &mut list.tools
        };
        if !target.contains(&tool) {
            target.push(tool);
        }
        if !tool.erases_data()
            && tool.asking(true).allowed_by_name_only()
            && !list.named_every_time.contains(&tool)
        {
            list.named_every_time.push(tool);
        }
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_get_ref_and_post_action_guidance() {
        let guide = instructions();
        assert!(guide.contains("describe_ui with refs=true"));
        assert!(guide.contains("tap by ref"));
        assert!(guide.contains("wait_for"));
        assert!(Tool::DescribeUi.description().contains("refs=true"));
    }

    #[test]
    fn the_instructions_stay_short_and_keep_the_advice_that_matters() {
        let headless = instructions_for(true, false);
        assert!(
            headless.chars().count() <= INSTRUCTIONS_LIMIT,
            "{} characters",
            headless.chars().count()
        );
        assert!(instructions().chars().count() < headless.chars().count());
        for needle in [
            "describe_ui with refs=true",
            "return_ui",
            "never repeat the action blindly",
            "Sign in with an account the task gives you",
            "request_user",
            "do not retry a declined action",
            "only to the intended person",
            "Never guess labels or identifiers",
            "screenshot",
        ] {
            assert!(headless.contains(needle), "{needle}");
        }
        assert!(!instructions().contains("Verify taps with wait_for"));
    }

    #[test]
    fn headless_instructions_add_the_screenshot_advice_only_while_headless() {
        assert_eq!(instructions_for(false, false), instructions());
        let headless = instructions_for(true, false);
        assert!(headless.starts_with(HEADLESS_INSTRUCTIONS));
        assert!(headless.ends_with(instructions()));
        assert!(headless.contains("running headless"));
        assert!(headless.contains("call screenshot and show the person"));
        assert!(!instructions().contains("headless"));
    }

    #[test]
    fn allow_all_covers_the_tools_that_ask_but_not_the_ones_that_erase_data() {
        let list = parse_allow("all").unwrap();
        assert!(list.tools.contains(&Tool::InstallApp));
        assert!(list.tools.contains(&Tool::OpenUrl));
        for tool in &list.tools {
            assert!(tool.needs_approval() && !tool.erases_data(), "{tool:?}");
        }
        for erasing in [
            Tool::UninstallApp,
            Tool::ClearAppData,
            Tool::ResetKeychain,
            Tool::EraseSimulator,
            Tool::DeleteSimulator,
            Tool::WipeEmulatorData,
            Tool::EraseDevice,
            Tool::LoadEmulatorSnapshot,
            Tool::DeleteEmulatorSnapshot,
            Tool::UnpairDevice,
        ] {
            assert!(!list.tools.contains(&erasing));
        }
        assert!(list.still_ask.is_empty());
        // The tools asked every time unless stopped are left out; `write_app_file` stays for its
        // `content`, and only its `source` is left out.
        assert!(!list.tools.contains(&Tool::EvaluateWebviewJs));
        assert!(list.tools.contains(&Tool::WriteAppFile));
        assert_eq!(
            list.left_out,
            [
                Tool::EvaluateWebviewJs,
                Tool::UnlockDevice,
                Tool::WriteAppFile,
                Tool::StartBrowserPairing,
                Tool::ManageBrowserClients
            ]
        );
        assert!(!list.tools.contains(&Tool::StartBrowserPairing));
        assert!(list.named_every_time.is_empty());
        assert_eq!(
            list.tools.len(),
            tools_that_ask()
                .iter()
                .filter(|t| t.asking(false) == Asking::Remembered)
                .count()
        );
        let names = list.names();
        assert!(names.split(',').any(|name| name == "write_app_file"));
        assert!(!names.contains("evaluate_webview_js"));
        assert!(!names.contains(COPY_MAC_FILE_KEY));
    }

    #[test]
    fn the_three_kinds_of_asking() {
        // Remembered: allowed for the session or always.
        assert_eq!(Tool::InstallApp.asking(false), Asking::Remembered);
        assert_eq!(Tool::OpenUrl.asking(false), Asking::Remembered);
        // Asked every time, with Don't ask again.
        assert_eq!(
            Tool::EvaluateWebviewJs.asking(false),
            Asking::EveryTimeUnlessStopped
        );
        assert_eq!(
            Tool::EvaluateWebviewJs.asking(true),
            Asking::EveryTimeUnlessStopped
        );
        // `write_app_file` is in that group only with `source`.
        assert_eq!(Tool::WriteAppFile.asking(false), Asking::Remembered);
        assert_eq!(
            Tool::WriteAppFile.asking(true),
            Asking::EveryTimeUnlessStopped
        );
        // Asked every time, nothing remembered.
        for tool in Tool::ALL.into_iter().filter(|t| t.erases_data()) {
            assert_eq!(tool.asking(false), Asking::EveryTime, "{tool:?}");
            assert_eq!(tool.asking(true), Asking::EveryTime, "{tool:?}");
        }
        // Opening browser pairing lets someone elsewhere in: asked every time, never saved, and
        // only `--allow` by name covers it.
        assert_eq!(
            Tool::StartBrowserPairing.asking(false),
            Asking::EveryTimeUnlessNamed
        );
        // So does using or removing a saved passcode.
        assert_eq!(
            Tool::UnlockDevice.asking(false),
            Asking::EveryTimeUnlessNamed
        );
        assert!(!Asking::EveryTimeUnlessNamed.can_stop_asking());
        assert!(Asking::EveryTimeUnlessNamed.allowed_by_name_only());
        assert!(Asking::EveryTimeUnlessStopped.can_stop_asking());
        assert!(!Asking::EveryTime.can_stop_asking() && !Asking::EveryTime.allowed_by_name_only());
        // "Don't ask again" is offered for these two and no others.
        let stoppable: Vec<Tool> = Tool::ALL
            .into_iter()
            .filter(|t| t.asking(true).can_stop_asking())
            .collect();
        assert_eq!(stoppable, [Tool::EvaluateWebviewJs, Tool::WriteAppFile]);
        let by_name: Vec<Tool> = Tool::ALL
            .into_iter()
            .filter(|t| t.asking(true).allowed_by_name_only())
            .collect();
        assert_eq!(
            by_name,
            [
                Tool::EvaluateWebviewJs,
                Tool::UnlockDevice,
                Tool::WriteAppFile,
                Tool::StartBrowserPairing,
                Tool::ManageBrowserClients
            ]
        );
    }

    #[test]
    fn the_key_of_copying_a_mac_file_differs_from_plain_write_app_file() {
        assert_eq!(Tool::WriteAppFile.action_key(false), "write_app_file");
        assert_eq!(Tool::WriteAppFile.action_key(true), COPY_MAC_FILE_KEY);
        assert_ne!(
            Tool::WriteAppFile.action_key(true),
            Tool::WriteAppFile.action_key(false)
        );
        assert_eq!(
            Tool::EvaluateWebviewJs.action_key(false),
            "evaluate_webview_js"
        );
        for tool in Tool::ALL.into_iter().filter(|t| *t != Tool::WriteAppFile) {
            assert_eq!(tool.action_key(true), tool.name(), "{tool:?}");
        }
    }

    #[test]
    fn naming_a_tool_asked_every_time_allows_it_for_the_run() {
        let list = parse_allow("evaluate_webview_js,write_app_file,open_url").unwrap();
        assert_eq!(
            list.tools,
            [Tool::EvaluateWebviewJs, Tool::WriteAppFile, Tool::OpenUrl]
        );
        assert_eq!(
            list.named_every_time,
            [Tool::EvaluateWebviewJs, Tool::WriteAppFile]
        );
        assert!(list.left_out.is_empty() && list.still_ask.is_empty());
        // `write_app_file` named this way covers `source` too.
        assert_eq!(
            list.names(),
            "evaluate_webview_js,write_app_file,write_app_file:source,open_url"
        );
        // Named next to an erasing tool, which is still dropped.
        let mixed = parse_allow("evaluate_webview_js,uninstall_app").unwrap();
        assert_eq!(mixed.tools, [Tool::EvaluateWebviewJs]);
        assert_eq!(mixed.still_ask, [Tool::UninstallApp]);
        assert_eq!(mixed.names(), "evaluate_webview_js");
    }

    #[test]
    fn commands_inside_an_emulator_are_allowed_by_name_only() {
        assert_eq!(Tool::from_name(RUN_IN_GUEST), None);
        let all = parse_allow("all").unwrap();
        assert!(!all.guest_commands && !all.names().contains(RUN_IN_GUEST));
        assert_eq!(all.left_out_names().last().unwrap(), RUN_IN_GUEST);
        let named = parse_allow("run_in_guest").unwrap();
        assert!(named.guest_commands && !named.is_empty() && named.tools.is_empty());
        assert_eq!(named.names(), "run_in_guest");
        assert!(named.left_out_names().is_empty());
        let both = parse_allow("run_in_guest,open_url,run_in_guest").unwrap();
        assert_eq!(both.names(), "open_url,run_in_guest");
        assert!(parse_allow("fly").unwrap_err().ends_with(", run_in_guest"));
        assert!(AllowList::default().is_empty());
    }

    #[test]
    fn allow_names_are_checked_against_the_catalog() {
        let list = parse_allow(" open_url, install_app,open_url ,uninstall_app").unwrap();
        assert_eq!(list.tools, [Tool::OpenUrl, Tool::InstallApp]);
        assert_eq!(list.still_ask, [Tool::UninstallApp]);
        assert_eq!(list.names(), "open_url,install_app");

        let unknown = parse_allow("open_url,fly").unwrap_err();
        assert!(unknown.contains("unknown tool \"fly\""), "{unknown}");
        assert!(
            unknown.contains("install_app, uninstall_app, clear_app_data, open_url"),
            "{unknown}"
        );
        let never = parse_allow("tap").unwrap_err();
        assert!(never.contains("tap never asks"), "{never}");
        assert!(
            parse_allow("all,open_url")
                .unwrap_err()
                .contains("cannot be mixed")
        );
        assert!(parse_allow(" , ").is_err());
    }

    #[test]
    fn names_round_trip_and_are_unique() {
        let mut names: Vec<&str> = Tool::ALL.iter().map(|t| t.name()).collect();
        for tool in Tool::ALL {
            assert_eq!(Tool::from_name(tool.name()), Some(tool));
        }
        names.sort();
        names.dedup();
        assert_eq!(names.len(), Tool::ALL.len());
        assert_eq!(Tool::from_name("nope"), None);
    }

    #[test]
    fn the_original_twenty_keep_their_wording() {
        let originals = [
            "list_devices",
            "boot_device",
            "shutdown_device",
            "screenshot",
            "describe_ui",
            "tap",
            "long_press",
            "swipe",
            "scroll",
            "type_text",
            "press_key",
            "press_button",
            "wait_for",
            "list_apps",
            "launch_app",
            "terminate_app",
            "install_app",
            "uninstall_app",
            "open_url",
            "get_foreground_app",
        ];
        for name in originals {
            assert!(Tool::from_name(name).is_some(), "{name}");
        }
        assert_eq!(
            Tool::Tap.description(),
            "Tap a point in display points, or an element by ref, label or identifier. Checks the touch point where supported. Add return_ui for the next screen with fresh refs. Add wait_for only for something already seen on screen, and return_diff for just the change."
        );
        let tap = Tool::Tap.input_schema();
        assert_eq!(
            tap["properties"]["label"]["description"],
            "Accessibility label of the element; matched ignoring case, then as a substring."
        );
        assert!(tap.get("required").is_none());
        assert_eq!(
            Tool::Scroll.input_schema()["required"],
            json!(["direction"])
        );
    }

    #[test]
    fn every_schema_is_an_object_whose_required_keys_exist() {
        for tool in Tool::ALL {
            let schema = tool.input_schema();
            assert_eq!(schema["type"], "object", "{}", tool.name());
            let properties = schema["properties"].as_object().unwrap();
            for key in schema
                .get("required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                assert!(
                    properties.contains_key(key.as_str().unwrap()),
                    "{} {key}",
                    tool.name()
                );
            }
            assert!(!tool.description().is_empty());
        }
    }

    /// Model providers read a definition more strictly than MCP asks: some refuse a list that does
    /// not say what it holds, a value without a type, `oneOf`, or a description over 1,024
    /// characters, and one refused definition fails the whole request.
    #[test]
    fn every_definition_is_one_other_model_providers_accept() {
        fn check(schema: &Value, at: &str) {
            let schema = schema.as_object().unwrap_or_else(|| panic!("{at}"));
            assert!(!schema.contains_key("oneOf"), "{at}: use anyOf");
            let options = schema.get("anyOf").and_then(Value::as_array);
            assert!(
                schema.contains_key("type") || options.is_some(),
                "{at} has no type"
            );
            if schema.get("type") == Some(&json!("array")) {
                let items = schema
                    .get("items")
                    .unwrap_or_else(|| panic!("{at} does not say what it holds"));
                check(items, &format!("{at}[]"));
            }
            if let Some(Value::Object(properties)) = schema.get("properties") {
                for (name, property) in properties {
                    check(property, &format!("{at}.{name}"));
                }
            }
            if let Some(values @ Value::Object(_)) = schema.get("additionalProperties") {
                check(values, &format!("{at}.*"));
            }
            // Beside a type, the options only say which fields must be there.
            if !schema.contains_key("type") {
                for option in options.into_iter().flatten() {
                    check(option, &format!("{at}|"));
                }
            }
        }
        for tool in Tool::ALL {
            let name = tool.name();
            check(&Value::Object(tool.input_schema()), name);
            let length = tool.description().chars().count();
            assert!(length <= 1024, "{name}: {length} characters");
        }
        // run_goal's description is lengthened for the agents advised to use it.
        let advised =
            GOAL_DESCRIPTION_LEAD.chars().count() + 1 + Tool::RunGoal.description().chars().count();
        assert!(
            advised <= 1024,
            "run_goal with its lead: {advised} characters"
        );
    }

    #[test]
    fn annotations_follow_the_swift_rules() {
        let list = Tool::ListDevices.annotations();
        assert!(list.read_only && list.destructive.is_none() && !list.open_world);
        let uninstall = Tool::UninstallApp.annotations();
        assert_eq!(
            (uninstall.destructive, uninstall.idempotent),
            (Some(true), Some(false))
        );
        assert!(Tool::OpenUrl.annotations().open_world);
        assert_eq!(Tool::BootDevice.annotations().idempotent, Some(true));
    }

    #[test]
    fn the_app_action_tools_are_annotated_and_asked_about_like_their_neighbours() {
        let tools = [
            Tool::SendPushNotification,
            Tool::SetAppPermission,
            Tool::SetStatusBar,
            Tool::ClearStatusBar,
            Tool::ResetKeychain,
        ];
        for tool in tools {
            assert!(tool.is_serialized(), "{}", tool.name());
            assert!(!tool.annotations().read_only && !tool.annotations().open_world);
            assert!(tool.description().len() > 40, "{}", tool.name());
            assert!(tool.input_schema()["properties"]["device"].is_object());
            // Only the keychain reset asks first, like uninstall_app.
            assert_eq!(
                tool.needs_approval(),
                tool == Tool::ResetKeychain,
                "{}",
                tool.name()
            );
        }
        let flags = |tool: Tool| {
            let annotations = tool.annotations();
            (annotations.destructive, annotations.idempotent)
        };
        assert_eq!(
            flags(Tool::SendPushNotification),
            (Some(false), Some(false))
        );
        assert_eq!(flags(Tool::SetAppPermission), (Some(false), Some(true)));
        assert_eq!(flags(Tool::SetStatusBar), (Some(false), Some(true)));
        assert_eq!(flags(Tool::ClearStatusBar), (Some(false), Some(true)));
        assert_eq!(flags(Tool::ResetKeychain), (Some(true), Some(false)));
        // launch_app is as before: not asked about, not destructive.
        assert!(!Tool::LaunchApp.needs_approval());
        assert_eq!(flags(Tool::LaunchApp), (Some(false), Some(false)));
    }

    #[test]
    fn the_app_action_schemas_list_the_names_the_platform_tools_use() {
        let names = |schema: &Map<String, Value>, key: &str| -> Vec<String> {
            schema["properties"][key]["enum"]
                .as_array()
                .unwrap_or_else(|| panic!("{key} has no enum"))
                .iter()
                .map(|v| v.as_str().unwrap().to_owned())
                .collect()
        };
        let permission = Tool::SetAppPermission.input_schema();
        assert_eq!(permission["required"], json!(["action", "service"]));
        assert_eq!(names(&permission, "action"), ["grant", "revoke", "reset"]);
        assert_eq!(
            names(&permission, "service"),
            [
                "all",
                "calendar",
                "contacts-limited",
                "contacts",
                "location",
                "location-always",
                "photos-add",
                "photos",
                "media-library",
                "microphone",
                "motion",
                "reminders",
                "siri",
                "camera",
                "notifications",
                "notifications-critical",
                "photos-limited",
                "speech",
                "face-id",
                "user-tracking",
                "home-kit",
            ]
        );
        let status_bar = Tool::SetStatusBar.input_schema();
        assert!(status_bar.get("required").is_none());
        assert_eq!(
            names(&status_bar, "wifi_mode"),
            ["searching", "failed", "active"]
        );
        assert_eq!(status_bar["properties"]["wifi_bars"]["maximum"], 3);
        assert_eq!(status_bar["properties"]["cellular_bars"]["maximum"], 4);
        assert_eq!(status_bar["properties"]["battery_level"]["maximum"], 100);
        assert_eq!(status_bar["properties"]["clean"]["type"], "boolean");
        assert_eq!(
            Tool::SendPushNotification.input_schema()["required"],
            json!(["payload"])
        );
        for needle in [
            "Simulators also support camera, notifications",
            "may quit the app",
        ] {
            assert!(
                Tool::SetAppPermission.description().contains(needle),
                "{needle}"
            );
        }
        for needle in ["passwords and tokens", "trusting again", "approves"] {
            assert!(
                Tool::ResetKeychain.description().contains(needle),
                "{needle}"
            );
        }
    }

    #[test]
    fn the_preference_tools_say_what_they_touch_and_need_no_approval() {
        let read = Tool::GetUserDefaults.annotations();
        assert!(read.read_only);
        let set = Tool::SetUserDefault.annotations();
        assert!(!set.read_only);
        assert_eq!(set.idempotent, Some(true));
        let delete = Tool::DeleteUserDefault.annotations();
        assert_eq!(delete.destructive, Some(true));
        for tool in [
            Tool::GetUserDefaults,
            Tool::SetUserDefault,
            Tool::DeleteUserDefault,
        ] {
            assert!(!tool.needs_approval(), "{}", tool.name());
        }
        assert!(Tool::SetUserDefault.is_serialized());
        assert!(Tool::DeleteUserDefault.is_serialized());
        assert!(!Tool::GetUserDefaults.is_serialized());
        assert_eq!(
            Tool::SetUserDefault.input_schema()["required"],
            json!(["bundle_id", "key", "value"])
        );
        for needle in ["relaunch", "app group"] {
            assert!(
                Tool::GetUserDefaults.description().contains(needle)
                    || Tool::SetUserDefault.description().contains(needle),
                "{needle}"
            );
        }
    }
}
