//! Records and enums that cross the boundary, and their conversions to and from `tether-core`.
//!
//! Every name starts with `Ffi` so the generated Swift never collides with `TetherCore`'s types
//! in the module that adapts one to the other.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use tether_core::model::{self, DeviceError};
use tether_core::orientation::DeviceOrientation;

// MARK: Devices

#[derive(uniffi::Enum)]
pub enum FfiTapDecision {
    Choose { index: u32 },
    Ask,
    Wait,
    Plan,
    Disabled,
    Unavailable,
    RateLimited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDeviceKind {
    Simulator,
    Emulator,
    Physical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDevicePlatform {
    Ios,
    IpadOs,
    WatchOs,
    TvOs,
    VisionOs,
    Android,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDeviceState {
    Shutdown,
    Booting,
    Booted,
    ShuttingDown,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDevice {
    pub id: String,
    pub name: String,
    pub kind: FfiDeviceKind,
    pub platform: FfiDevicePlatform,
    pub os_version: String,
    pub model_name: String,
    pub model_identifier: Option<String>,
    pub state: FfiDeviceState,
    pub backend_id: String,
    pub unavailability_reason: Option<String>,
    /// Apple simulators: running slim.
    pub is_slim: bool,
    /// Apple simulators: the host offers a slim start for this one's runtime.
    pub can_start_slim: bool,
    /// Apple simulators: the fleet service tier it was started with, while it runs.
    pub service_tier: Option<String>,
    /// Apple simulators: with a service tier, the features it kept on.
    pub kept_features: Vec<String>,
    /// Apple simulators: whether its runtime has a shared cache; `None` when not known.
    pub shared_cache: Option<FfiSharedCacheStatus>,
    /// Apple simulators: its runtime's identifier.
    pub runtime_id: Option<String>,
    /// Apple simulators: a build of its runtime's shared cache is running on this Mac.
    pub shared_cache_building: bool,
}

/// `SharedCacheStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSharedCacheStatus {
    Present,
    Missing,
    RestartNeeded,
}

impl From<FfiSharedCacheStatus> for model::SharedCacheStatus {
    fn from(status: FfiSharedCacheStatus) -> Self {
        match status {
            FfiSharedCacheStatus::Present => Self::Present,
            FfiSharedCacheStatus::Missing => Self::Missing,
            FfiSharedCacheStatus::RestartNeeded => Self::RestartNeeded,
        }
    }
}

/// One installed simulator runtime image and its shared cache: `SimulatorRuntimeCache`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSimulatorRuntimeCache {
    pub id: String,
    pub name: String,
    pub platform: FfiDevicePlatform,
    pub version: String,
    pub build: String,
    pub status: Option<FfiSharedCacheStatus>,
    pub building: bool,
}

impl From<FfiSimulatorRuntimeCache> for model::SimulatorRuntimeCache {
    fn from(runtime: FfiSimulatorRuntimeCache) -> Self {
        Self {
            id: runtime.id,
            name: runtime.name,
            platform: runtime.platform.into(),
            version: runtime.version,
            build: runtime.build,
            status: runtime.status.map(Into::into),
            building: runtime.building,
        }
    }
}

impl From<FfiDevicePlatform> for model::DevicePlatform {
    fn from(platform: FfiDevicePlatform) -> Self {
        match platform {
            FfiDevicePlatform::Ios => Self::Ios,
            FfiDevicePlatform::IpadOs => Self::IpadOs,
            FfiDevicePlatform::WatchOs => Self::WatchOs,
            FfiDevicePlatform::TvOs => Self::TvOs,
            FfiDevicePlatform::VisionOs => Self::VisionOs,
            FfiDevicePlatform::Android => Self::Android,
        }
    }
}

impl From<FfiDevice> for model::DeviceDescriptor {
    fn from(d: FfiDevice) -> Self {
        Self {
            id: d.id,
            name: d.name,
            kind: match d.kind {
                FfiDeviceKind::Simulator => model::DeviceKind::Simulator,
                FfiDeviceKind::Emulator => model::DeviceKind::Emulator,
                FfiDeviceKind::Physical => model::DeviceKind::Physical,
            },
            platform: d.platform.into(),
            os_version: d.os_version,
            model_name: d.model_name,
            model_identifier: d.model_identifier,
            state: match d.state {
                FfiDeviceState::Shutdown => model::DeviceState::Shutdown,
                FfiDeviceState::Booting => model::DeviceState::Booting,
                FfiDeviceState::Booted => model::DeviceState::Booted,
                FfiDeviceState::ShuttingDown => model::DeviceState::ShuttingDown,
                FfiDeviceState::Unavailable => model::DeviceState::Unavailable,
            },
            backend_id: d.backend_id,
            unavailability_reason: d.unavailability_reason,
            simulator: model::SimulatorDetails {
                is_slim: d.is_slim,
                can_start_slim: d.can_start_slim,
                service_tier: d.service_tier,
                kept_features: d.kept_features,
                shared_cache: d.shared_cache.map(Into::into),
                runtime: d.runtime_id,
                building: d.shared_cache_building,
            },
        }
    }
}

/// What a device call can fail with. Mirrors `TetherCore.DeviceError`, plus `Cancelled` for a
/// Swift task that ended with `CancellationError`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiDeviceError {
    #[error("No device matches \"{query}\".")]
    DeviceNotFound { query: String },
    #[error("\"{query}\" matches more than one device.")]
    AmbiguousDevice { query: String, matches: Vec<String> },
    #[error("No device selected.")]
    NoDeviceSelected { booted: Vec<String> },
    #[error("{name} is not booted.")]
    NotBooted { name: String },
    #[error("This device does not support {operation}.")]
    Unsupported { operation: String },
    #[error("{reason}")]
    BackendUnavailable { reason: String },
    #[error("Timed out waiting for {operation}.")]
    TimedOut { operation: String },
    #[error("{message}")]
    OperationFailed { message: String },
    #[error("Cancelled.")]
    Cancelled,
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiDeviceError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::OperationFailed {
            message: format!("The device host failed unexpectedly: {}", error.reason),
        }
    }
}

impl From<FfiDeviceError> for DeviceError {
    fn from(e: FfiDeviceError) -> Self {
        match e {
            FfiDeviceError::DeviceNotFound { query } => Self::DeviceNotFound(query),
            FfiDeviceError::AmbiguousDevice { query, matches } => {
                Self::AmbiguousDevice { query, matches }
            }
            FfiDeviceError::NoDeviceSelected { booted } => Self::NoDeviceSelected { booted },
            FfiDeviceError::NotBooted { name } => Self::NotBooted(name),
            FfiDeviceError::Unsupported { operation } => Self::Unsupported(operation),
            FfiDeviceError::BackendUnavailable { reason } => Self::BackendUnavailable(reason),
            FfiDeviceError::TimedOut { operation } => Self::TimedOut(operation),
            FfiDeviceError::OperationFailed { message } => Self::OperationFailed(message),
            FfiDeviceError::Cancelled => Self::Cancelled,
        }
    }
}

// MARK: Geometry and display

#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiPoint {
    pub x: f64,
    pub y: f64,
}

impl From<model::Point> for FfiPoint {
    fn from(p: model::Point) -> Self {
        Self { x: p.x, y: p.y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct FfiKeyboardLayout {
    pub width: f64,
    pub height: f64,
    pub keyboard: Option<FfiRect>,
    pub action: Option<FfiRect>,
}

#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiDisplayInfo {
    pub pixel_width: f64,
    pub pixel_height: f64,
    /// Pixels per point.
    pub scale: f64,
}

impl From<FfiDisplayInfo> for model::DisplayInfo {
    fn from(d: FfiDisplayInfo) -> Self {
        Self {
            pixel_width: d.pixel_width,
            pixel_height: d.pixel_height,
            scale: d.scale,
        }
    }
}

/// `TetherCore.DevicePosture`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDevicePosture {
    Closed,
    HalfOpen,
    Open,
    Unknown,
}

impl From<FfiDevicePosture> for model::DevicePosture {
    fn from(p: FfiDevicePosture) -> Self {
        match p {
            FfiDevicePosture::Closed => Self::Closed,
            FfiDevicePosture::HalfOpen => Self::HalfOpen,
            FfiDevicePosture::Open => Self::Open,
            FfiDevicePosture::Unknown => Self::Unknown,
        }
    }
}

/// `TetherCore.ActiveDisplay`: the display a foldable shows now.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiActiveDisplay {
    pub id: i64,
    pub name: String,
    pub info: FfiDisplayInfo,
}

/// `TetherCore.PostureState`, with the display shown now.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiPostureState {
    pub posture: FfiDevicePosture,
    pub settable: Vec<FfiDevicePosture>,
    pub unsupported_reason: Option<String>,
    pub display: Option<FfiActiveDisplay>,
    /// Degrees from 0 (closed) to 180 (flat), when known.
    pub hinge_angle: Option<f64>,
    /// Whether any angle from 0 to 180 can be set.
    pub angle_settable: bool,
}

impl From<FfiPostureState> for model::PostureState {
    fn from(state: FfiPostureState) -> Self {
        Self {
            posture: state.posture.into(),
            settable: state.settable.into_iter().map(Into::into).collect(),
            unsupported_reason: state.unsupported_reason,
            display: state.display.map(|display| model::ActiveDisplay {
                id: display.id,
                name: display.name,
                info: display.info.into(),
            }),
            hinge_angle: state.hinge_angle,
            angle_settable: state.angle_settable,
        }
    }
}

/// `TetherCore.FoldRequest`: a posture, or a hinge angle in degrees.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Enum)]
pub enum FfiFoldRequest {
    Posture { posture: FfiDevicePosture },
    HingeAngle { degrees: f64 },
}

impl From<model::FoldRequest> for FfiFoldRequest {
    fn from(request: model::FoldRequest) -> Self {
        match request {
            model::FoldRequest::Posture(posture) => Self::Posture {
                posture: posture.into(),
            },
            model::FoldRequest::HingeAngle(degrees) => Self::HingeAngle { degrees },
        }
    }
}

impl From<model::DevicePosture> for FfiDevicePosture {
    fn from(p: model::DevicePosture) -> Self {
        match p {
            model::DevicePosture::Closed => Self::Closed,
            model::DevicePosture::HalfOpen => Self::HalfOpen,
            model::DevicePosture::Open => Self::Open,
            model::DevicePosture::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOrientation {
    Portrait,
    LandscapeLeft,
    PortraitUpsideDown,
    LandscapeRight,
}

impl From<FfiOrientation> for DeviceOrientation {
    fn from(o: FfiOrientation) -> Self {
        match o {
            FfiOrientation::Portrait => Self::Portrait,
            FfiOrientation::LandscapeLeft => Self::LandscapeLeft,
            FfiOrientation::PortraitUpsideDown => Self::PortraitUpsideDown,
            FfiOrientation::LandscapeRight => Self::LandscapeRight,
        }
    }
}

impl From<DeviceOrientation> for FfiOrientation {
    fn from(o: DeviceOrientation) -> Self {
        match o {
            DeviceOrientation::Portrait => Self::Portrait,
            DeviceOrientation::LandscapeLeft => Self::LandscapeLeft,
            DeviceOrientation::PortraitUpsideDown => Self::PortraitUpsideDown,
            DeviceOrientation::LandscapeRight => Self::LandscapeRight,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, uniffi::Enum)]
pub enum FfiImageFormat {
    Png,
    /// `quality` runs from 0 (smallest) to 1 (best).
    Jpeg {
        quality: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiImageResolution {
    Native,
    Points,
}

/// Take a screenshot, turn it `quarter_turns` quarter turns clockwise, then encode it.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiScreenshotRequest {
    pub format: FfiImageFormat,
    pub resolution: FfiImageResolution,
    pub quarter_turns: u8,
    /// The longest side the image may have, in pixels, after `resolution` is applied; a larger
    /// one is scaled down to it, keeping its shape. `None`: no limit.
    pub max_long_edge: Option<u32>,
}

impl From<model::ScreenshotRequest> for FfiScreenshotRequest {
    fn from(r: model::ScreenshotRequest) -> Self {
        Self {
            format: match r.format {
                model::ImageFormat::Png => FfiImageFormat::Png,
                model::ImageFormat::Jpeg { quality } => FfiImageFormat::Jpeg { quality },
            },
            resolution: match r.resolution {
                model::ImageResolution::Native => FfiImageResolution::Native,
                model::ImageResolution::Points => FfiImageResolution::Points,
            },
            quarter_turns: r.quarter_turns % 4,
            max_long_edge: r.max_long_edge,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiScreenshot {
    pub data: Vec<u8>,
    /// Size of the encoded image.
    pub image_width: u32,
    pub image_height: u32,
    /// The screen in points as the image shows it (after the turn).
    pub point_width: f64,
    pub point_height: f64,
    /// Pixels per point at native resolution.
    pub scale: f64,
}

impl FfiScreenshot {
    pub fn into_core(self, format: model::ImageFormat) -> model::EncodedScreenshot {
        model::EncodedScreenshot {
            data: self.data,
            format,
            image_width: self.image_width,
            image_height: self.image_height,
            point_size: model::Size::new(self.point_width, self.point_height),
            scale: self.scale,
        }
    }
}

// MARK: Input

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTouchPhase {
    Began,
    Moved,
    Ended,
    Cancelled,
}

impl From<model::TouchPhase> for FfiTouchPhase {
    fn from(p: model::TouchPhase) -> Self {
        match p {
            model::TouchPhase::Began => Self::Began,
            model::TouchPhase::Moved => Self::Moved,
            model::TouchPhase::Ended => Self::Ended,
            model::TouchPhase::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiTouch {
    pub finger: u8,
    pub phase: FfiTouchPhase,
    pub location: FfiPoint,
}

impl From<&model::TouchPoint> for FfiTouch {
    fn from(t: &model::TouchPoint) -> Self {
        Self {
            finger: t.finger,
            phase: t.phase.into(),
            location: t.location.into(),
        }
    }
}

/// `TetherCore.TypingRoute`, for explicit keyboard and in-app edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTypingRoute {
    Direct,
    Keys,
    DirectReplace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiKeyPhase {
    Down,
    Up,
}

impl From<model::KeyPhase> for FfiKeyPhase {
    fn from(p: model::KeyPhase) -> Self {
        match p {
            model::KeyPhase::Down => Self::Down,
            model::KeyPhase::Up => Self::Up,
        }
    }
}

/// A HID usage (page 7) with modifier bits: shift 1, control 2, option 4, command 8.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiKeystroke {
    pub key: u16,
    pub modifiers: u8,
}

impl From<model::Keystroke> for FfiKeystroke {
    fn from(k: model::Keystroke) -> Self {
        Self {
            key: k.key.0,
            modifiers: k.modifiers.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiHardwareButton {
    Home,
    Lock,
    VolumeUp,
    VolumeDown,
    Siri,
    AppSwitcher,
    /// Apple Watch side button.
    Side,
    /// Apple Watch Ultra Action button.
    Action,
}

impl From<model::HardwareButton> for FfiHardwareButton {
    fn from(b: model::HardwareButton) -> Self {
        match b {
            model::HardwareButton::Home => Self::Home,
            model::HardwareButton::Lock => Self::Lock,
            model::HardwareButton::VolumeUp => Self::VolumeUp,
            model::HardwareButton::VolumeDown => Self::VolumeDown,
            model::HardwareButton::Siri => Self::Siri,
            model::HardwareButton::AppSwitcher => Self::AppSwitcher,
            model::HardwareButton::Side => Self::Side,
            model::HardwareButton::Action => Self::Action,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSystemAction {
    ControlCenter,
    NotificationCenter,
    Spotlight,
    Shake,
    ToggleMute,
}

impl From<model::SystemAction> for FfiSystemAction {
    fn from(a: model::SystemAction) -> Self {
        match a {
            model::SystemAction::ControlCenter => Self::ControlCenter,
            model::SystemAction::NotificationCenter => Self::NotificationCenter,
            model::SystemAction::Spotlight => Self::Spotlight,
            model::SystemAction::Shake => Self::Shake,
            model::SystemAction::ToggleMute => Self::ToggleMute,
        }
    }
}

/// Mirrors `model::EmulatorEvent`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiEmulatorEvent {
    IncomingCall { number: String },
    EndCall { number: String },
    IncomingSms { number: String, text: String },
    FingerprintTouch { finger: u8 },
}

impl From<&model::EmulatorEvent> for FfiEmulatorEvent {
    fn from(event: &model::EmulatorEvent) -> Self {
        match event.clone() {
            model::EmulatorEvent::IncomingCall { number } => Self::IncomingCall { number },
            model::EmulatorEvent::EndCall { number } => Self::EndCall { number },
            model::EmulatorEvent::IncomingSms { number, text } => {
                Self::IncomingSms { number, text }
            }
            model::EmulatorEvent::FingerprintTouch { finger } => Self::FingerprintTouch { finger },
        }
    }
}

/// Validated device services dispatched to an optional platform implementation.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDeviceUtility {
    Setting {
        action: String,
        value: Option<String>,
        bundle_id: Option<String>,
    },
    SplitView {
        action: String,
    },
    Media {
        back: Option<String>,
        front: Option<String>,
        audio: Option<String>,
        bundle_id: Option<String>,
        stop: bool,
    },
}

impl From<&model::DeviceUtility> for FfiDeviceUtility {
    fn from(request: &model::DeviceUtility) -> Self {
        match request.clone() {
            model::DeviceUtility::Setting {
                action,
                value,
                bundle_id,
            } => Self::Setting {
                action,
                value,
                bundle_id,
            },
            model::DeviceUtility::Media {
                back,
                front,
                audio,
                bundle_id,
                stop,
            } => Self::Media {
                back,
                front,
                audio,
                bundle_id,
                stop,
            },
            model::DeviceUtility::SplitView { action } => Self::SplitView { action },
        }
    }
}

// MARK: UI tree

/// One accessibility element. The tree crosses the boundary flattened depth-first (parents
/// before children); `parent` is the index of the parent node, `None` for the root.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiUiNode {
    pub parent: Option<u32>,
    pub role: String,
    pub label: Option<String>,
    pub value: Option<String>,
    pub identifier: Option<String>,
    pub hint: Option<String>,
    /// In the display's native space, in points.
    pub frame: FfiRect,
    pub is_enabled: bool,
    pub traits: Vec<String>,
}

/// Rebuilds the tree. Malformed input (no root, a parent after its child) keeps what it can.
pub fn ui_tree_from_nodes(nodes: Vec<FfiUiNode>) -> Result<model::UiElement, DeviceError> {
    let mut elements: Vec<(Option<usize>, model::UiElement)> = Vec::with_capacity(nodes.len());
    for (index, node) in nodes.into_iter().enumerate() {
        let parent = node.parent.map(|p| p as usize).filter(|&p| p < index);
        let element = model::UiElement {
            role: node.role,
            label: node.label,
            value: node.value,
            identifier: node.identifier,
            hint: node.hint,
            frame: model::Rect::new(
                node.frame.x,
                node.frame.y,
                node.frame.width,
                node.frame.height,
            ),
            is_enabled: node.is_enabled,
            traits: node.traits,
            children: Vec::new(),
        };
        elements.push((parent, element));
    }
    if elements.is_empty() {
        return Err(DeviceError::OperationFailed(
            "The device returned an empty UI tree.".into(),
        ));
    }
    // Children come after their parents, so attaching from the back builds every subtree before
    // it moves into its parent. Reversing keeps the siblings in order.
    while elements.len() > 1 {
        let (parent, element) = elements.pop().expect("more than one element");
        match parent {
            Some(parent) => elements[parent].1.children.insert(0, element),
            None => elements[0].1.children.insert(0, element),
        }
    }
    Ok(elements.pop().expect("one element").1)
}

// MARK: Apps

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiApp {
    pub bundle_id: String,
    pub name: String,
    pub version: Option<String>,
    pub is_system_app: bool,
    pub is_developer_app: bool,
    pub is_removable: bool,
    pub process_id: Option<i32>,
}

impl From<FfiApp> for model::AppInfo {
    fn from(a: FfiApp) -> Self {
        Self {
            bundle_id: a.bundle_id,
            name: a.name,
            version: a.version,
            is_system_app: a.is_system_app,
            is_developer_app: a.is_developer_app,
            is_removable: a.is_removable,
            process_id: a.process_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLaunchOptions {
    pub arguments: Vec<String>,
    pub android_extras: Vec<String>,
    pub environment: HashMap<String, String>,
    pub terminate_running: bool,
}

impl From<&model::AppLaunchOptions> for FfiLaunchOptions {
    fn from(o: &model::AppLaunchOptions) -> Self {
        Self {
            arguments: o.arguments.clone(),
            android_extras: o.android_extras.clone(),
            environment: o.environment.iter().cloned().collect(),
            terminate_running: o.terminate_running,
        }
    }
}

// MARK: Diagnostics

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiReportKind {
    Crash,
    Hang,
    Diagnostic,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiReport {
    pub id: String,
    pub kind: FfiReportKind,
    pub name: String,
    pub process_name: String,
    pub bundle_id: Option<String>,
    /// A file modification time or parser fallback cannot prove session membership.
    pub date_is_estimated: bool,
    pub date: SystemTime,
}

impl From<FfiReport> for model::DiagnosticReport {
    fn from(r: FfiReport) -> Self {
        Self {
            id: r.id,
            kind: match r.kind {
                FfiReportKind::Crash => model::ReportKind::Crash,
                FfiReportKind::Hang => model::ReportKind::Hang,
                FfiReportKind::Diagnostic => model::ReportKind::Diagnostic,
            },
            name: r.name,
            process_name: r.process_name,
            bundle_id: r.bundle_id,
            date: r.date,
            date_is_estimated: r.date_is_estimated,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLogLevel {
    Debug,
    Info,
    Notice,
    Error,
    Fault,
}

impl From<model::LogLevel> for FfiLogLevel {
    fn from(l: model::LogLevel) -> Self {
        match l {
            model::LogLevel::Debug => Self::Debug,
            model::LogLevel::Info => Self::Info,
            model::LogLevel::Notice => Self::Notice,
            model::LogLevel::Error => Self::Error,
            model::LogLevel::Fault => Self::Fault,
        }
    }
}

impl From<FfiLogLevel> for model::LogLevel {
    fn from(l: FfiLogLevel) -> Self {
        match l {
            FfiLogLevel::Debug => Self::Debug,
            FfiLogLevel::Info => Self::Info,
            FfiLogLevel::Notice => Self::Notice,
            FfiLogLevel::Error => Self::Error,
            FfiLogLevel::Fault => Self::Fault,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLogFilter {
    pub process: Option<String>,
    pub subsystem: Option<String>,
    pub message_contains: Option<String>,
    pub minimum_level: FfiLogLevel,
}

impl From<&model::LogFilter> for FfiLogFilter {
    fn from(f: &model::LogFilter) -> Self {
        Self {
            process: f.process.clone(),
            subsystem: f.subsystem.clone(),
            message_contains: f.message_contains.clone(),
            minimum_level: f.minimum_level.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLogEntry {
    /// A file modification time or parser fallback cannot prove session membership.
    pub date_is_estimated: bool,
    pub date: SystemTime,
    pub level: FfiLogLevel,
    pub process: String,
    pub process_id: Option<i32>,
    pub subsystem: Option<String>,
    pub category: Option<String>,
    pub message: String,
}

impl From<FfiLogEntry> for model::LogEntry {
    fn from(e: FfiLogEntry) -> Self {
        Self {
            date: e.date,
            date_is_estimated: e.date_is_estimated,
            level: e.level.into(),
            process: e.process,
            process_id: e.process_id,
            subsystem: e.subsystem,
            category: e.category,
            message: e.message,
        }
    }
}

// MARK: Recording

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRecording {
    pub device_id: String,
    pub path: String,
    pub started_at: SystemTime,
}

impl From<FfiRecording> for model::Recording {
    fn from(r: FfiRecording) -> Self {
        Self {
            device_id: r.device_id,
            path: r.path,
            started_at: r.started_at,
        }
    }
}

/// A host service that failed. The message is a sentence for the agent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiHostError {
    #[error("{message}")]
    Failed { message: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiHostError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed {
            message: format!("The host failed unexpectedly: {}", error.reason),
        }
    }
}

pub fn path_string(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

pub fn optional_path(path: Option<String>) -> Option<PathBuf> {
    path.filter(|p| !p.is_empty()).map(PathBuf::from)
}

pub fn millis(duration: Duration) -> u64 {
    duration.as_millis().min(u128::from(u64::MAX)) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(parent: Option<u32>, role: &str) -> FfiUiNode {
        FfiUiNode {
            parent,
            role: role.into(),
            label: None,
            value: None,
            identifier: None,
            hint: None,
            frame: FfiRect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            is_enabled: true,
            traits: vec![],
        }
    }

    #[test]
    fn rebuilds_a_flattened_tree_in_order() {
        // root ─ a ─ a1
        //      │   └ a2
        //      └ b
        let nodes = vec![
            node(None, "root"),
            node(Some(0), "a"),
            node(Some(1), "a1"),
            node(Some(1), "a2"),
            node(Some(0), "b"),
        ];
        let tree = ui_tree_from_nodes(nodes).unwrap();
        assert_eq!(tree.role, "root");
        let roles: Vec<&str> = tree.children.iter().map(|c| c.role.as_str()).collect();
        assert_eq!(roles, ["a", "b"]);
        let roles: Vec<&str> = tree.children[0]
            .children
            .iter()
            .map(|c| c.role.as_str())
            .collect();
        assert_eq!(roles, ["a1", "a2"]);
        assert!(ui_tree_from_nodes(vec![]).is_err());
    }

    #[test]
    fn device_errors_keep_their_meaning() {
        let error: DeviceError = FfiDeviceError::Unsupported {
            operation: "pinch".into(),
        }
        .into();
        assert_eq!(error.to_string(), "This device does not support pinch.");
        let error: DeviceError = FfiDeviceError::Cancelled.into();
        assert_eq!(error, DeviceError::Cancelled);
    }
}
