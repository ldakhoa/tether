//! A validated `tools/call` request.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value};

use super::ToolFailure;
use super::alert::AlertCall;
use super::app_actions::{AppActionsCall, parse_launch_overrides};
use super::app_files::AppFilesCall;
use super::args::{Args, expand_tilde};
use super::browser::BrowserCall;
use super::camera::CameraCall;
use super::catalog::Tool;
use super::defaults;
use super::language::LanguageCall;
use super::lookin::LookinCall;
use super::navigation::NavigationCall;
use super::network::NetworkCall;
use super::review::ReviewCall;
use super::settings::SettingsCall;
pub use super::settle::SettleOptions;
use super::settle::{DEFAULT_TIMEOUT_MS, MAX_TIMEOUT_MS};
use super::simulators::SimulatorsCall;
use super::tether_app::TetherCall;
use super::user_defaults::UserDefaultsCall;
use super::window::WindowCall;
use crate::app_actions::LaunchOverrides;
use crate::device::TypingRoute;
use crate::host::HandoffReason;
use crate::keyboard::{self, HardwareText, KeyboardLayout};
use crate::model::*;
use crate::ui::{ElementQuery, format};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollDirection {
    Up,
    Down,
    Left,
    Right,
}

impl ScrollDirection {
    pub fn stroke(self, width: f64, height: f64, distance: f64) -> (Point, Point) {
        let center = Point::new(width / 2.0, height / 2.0);
        let (horizontal, vertical) = match self {
            Self::Down => (0.0, center.y * distance),
            Self::Up => (0.0, -center.y * distance),
            Self::Right => (center.x * distance, 0.0),
            Self::Left => (-center.x * distance, 0.0),
        };
        (
            Point::new(center.x + horizontal, center.y + vertical),
            Point::new(center.x - horizontal, center.y - vertical),
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TapRequest {
    Direct(TapTarget),
    /// A single tap by ref, after verifying the switch still has the expected state.
    Checked {
        reference: String,
        expected: bool,
    },
    Intent(String),
}

/// What a tap, double tap or long press aims at.
#[derive(Debug, Clone, PartialEq)]
pub enum TapTarget {
    Point(Point),
    Element(ElementQuery),
    Ref(String),
    /// A ref, touched at a place inside it: fractions from 0 to 1 of its frame.
    RefAt(String, [f64; 2]),
    /// A selector, touched at a place inside the element it finds.
    ElementAt(ElementQuery, [f64; 2]),
}

impl TapTarget {
    pub(super) fn describe(&self) -> String {
        match self {
            Self::Point(point) => format::point(*point),
            Self::Element(query) => query.short(),
            Self::Ref(reference) => reference.clone(),
            Self::RefAt(reference, [x, y]) => format!("{reference} at ({x}, {y})"),
            Self::ElementAt(query, [x, y]) => format!("{} at ({x}, {y})", query.short()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WaitCondition {
    pub query: ElementQuery,
    pub timeout_ms: u64,
    pub gone: bool,
}

impl WaitCondition {
    fn parse(args: &Args, exact: bool) -> Result<Self, ToolFailure> {
        let query = super::targeting::query(args, true, exact)?.ok_or_else(|| {
            ToolFailure::Invalid("wait_for: give a label, identifier, value, role or state.".into())
        })?;
        Ok(Self {
            query,
            timeout_ms: args
                .int("timeout_ms", 0, 600_000)?
                .unwrap_or(defaults::WAIT_MS as i64) as u64,
            gone: args.bool("gone")?.unwrap_or(false),
        })
    }
}

/// The screen a call hands back with its answer: a ref snapshot, as `return_ui` asks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenRequest {
    pub interactive_only: bool,
    /// Text (the default) or JSON.
    pub json: bool,
}

/// Read on demand after one delivered action. A matched tree can also be the result.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionObservation {
    pub wait: Option<WaitCondition>,
    pub snapshot: bool,
    pub diff: bool,
    pub interactive_only: bool,
    /// A returned screen is text unless the call says json; anything else is JSON unless it
    /// says text.
    pub json: bool,
    /// For a call without `wait_for` or `settle`: the longest time to wait for the screen to
    /// come to rest before reading it (the top-level `timeout_ms`). `None` is the default.
    pub rest_ms: Option<u64>,
    /// `settle` with `return_ui`: the gesture settles first and returns the snapshot of the
    /// quiet screen itself, so no further read follows it.
    pub settle: bool,
    /// A batch with `return_ui` sets this on a step whose `wait_for` did not ask for the
    /// screen: when the wait runs out, the step fails with the current screen, shown this way.
    pub screen_on_timeout: Option<ScreenRequest>,
}

impl ActionObservation {
    fn parse(tool: Tool, args: &Args) -> Result<Option<Box<Self>>, ToolFailure> {
        if !tool.supports_observation() {
            return Ok(None);
        }
        let name = args.tool;
        let snapshot = args.bool("return_ui")?.unwrap_or(false);
        let diff = args.bool("return_diff")?.unwrap_or(false);
        let interactive_only = args.bool("interactive_only")?.unwrap_or(false);
        if interactive_only && !snapshot {
            return Err(ToolFailure::Invalid(format!(
                "{name}: interactive_only requires return_ui."
            )));
        }
        if !snapshot && !diff && !args.has("wait_for") {
            return Ok(None);
        }
        if snapshot && diff {
            return Err(ToolFailure::Invalid(format!(
                "{name}: remove return_diff. return_ui already returns the whole screen with fresh refs."
            )));
        }
        let settle = args.bool("settle")?.unwrap_or(false);
        if settle {
            if !tool.settles() {
                return Err(ToolFailure::Invalid(format!(
                    "{name}: remove settle. Only tap, double_tap and long_press settle; return_ui and return_diff already wait for the screen to come to rest."
                )));
            }
            if args.has("wait_for") {
                return Err(ToolFailure::Invalid(format!(
                    "{name}: remove settle. wait_for waits for the element, and return_ui or return_diff then return the screen."
                )));
            }
            if !snapshot {
                // `settle` alone, or with `return_diff`, already returns a diff.
                return Ok(None);
            }
        }
        // Settling reads its own timeout_ms along with the gesture.
        let outer = if settle {
            None
        } else {
            args.int("timeout_ms", 0, 600_000)?.map(|ms| ms as u64)
        };
        let mut wait = None;
        if let Some(value) = args.value("wait_for") {
            let fields = value
                .as_object()
                .ok_or_else(|| args.invalid("wait_for", "an object"))?;
            let field = format!("{name}.wait_for");
            let inner = Args::new(&field, fields);
            inner.require_known_fields(&super::catalog::action_condition()["properties"])?;
            let mut condition = WaitCondition::parse(&inner, true)?;
            if let Some(outer) = outer {
                if !inner.has("timeout_ms") {
                    condition.timeout_ms = outer;
                } else if condition.timeout_ms != outer {
                    return Err(ToolFailure::Invalid(format!(
                        "{name}: timeout_ms ({outer}) and wait_for.timeout_ms ({}) disagree. Remove the top-level timeout_ms and keep the one inside wait_for.",
                        condition.timeout_ms
                    )));
                }
            }
            wait = Some(condition);
        }
        Ok(Some(Box::new(Self {
            rest_ms: outer.filter(|_| wait.is_none()),
            wait,
            snapshot,
            diff,
            interactive_only,
            json: match args.choice("format", &["text", "json"])? {
                Some(format) => format == "json",
                None => !snapshot,
            },
            settle,
            screen_on_timeout: None,
        })))
    }
}

/// Where a swipe or drag goes: a straight line, or a path of points as one stroke.
#[derive(Debug, Clone, PartialEq)]
pub enum Motion {
    Line(Point, Point),
    Path(Vec<Point>),
}

impl Motion {
    pub fn start(&self) -> Point {
        match self {
            Self::Line(from, _) => *from,
            Self::Path(points) => points[0],
        }
    }

    pub fn end(&self) -> Point {
        match self {
            Self::Line(_, to) => *to,
            Self::Path(points) => *points.last().unwrap_or(&Point::default()),
        }
    }

    fn describe(&self) -> String {
        match self {
            Self::Line(from, to) => format!("{} → {}", format::point(*from), format::point(*to)),
            Self::Path(points) => format!("along {} points", points.len()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FillField {
    /// An element query or a ref; never a point.
    pub target: TapTarget,
    pub text: String,
    pub clear: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BatchStep {
    pub parsed: ParsedCall,
    pub include_image: bool,
    /// Run the step only when this holds on a live read taken right before it. `timeout_ms` is
    /// how long to wait for it to hold; 0 judges once.
    pub when: Option<WaitCondition>,
    /// Run the step again until this holds, judged on live reads (`timeout_ms` unused).
    pub repeat_until: Option<RepeatUntil>,
    /// For the last step of a batch with `return_ui`: how the returned screen is shown.
    pub ui: ScreenRequest,
}

/// `repeat_until` on a batch step: the condition and the most times the step may run.
#[derive(Debug, Clone, PartialEq)]
pub struct RepeatUntil {
    pub condition: WaitCondition,
    pub max_times: u8,
}

/// The most times `repeat_until` may run one step.
pub const MAX_REPEAT_TIMES: i64 = 20;

/// Parses a step's `when` or `repeat_until` object: the selector fields of `wait_for`, `gone`, and
/// for `when` an optional `timeout_ms` (default 0, judge once), for `repeat_until` a required
/// `max_times`.
fn step_condition(
    step: &Args,
    key: &str,
) -> Result<Option<(WaitCondition, Option<u8>)>, ToolFailure> {
    let Some(value) = step.value(key) else {
        return Ok(None);
    };
    let fields = value
        .as_object()
        .ok_or_else(|| step.invalid(key, "an object"))?;
    let repeat = key == "repeat_until";
    let known = if repeat {
        super::catalog::repeat_condition()
    } else {
        super::catalog::when_condition()
    };
    let field = format!("{}.{key}", step.tool);
    let inner = Args::new(&field, fields);
    inner.require_known_fields(&known["properties"])?;
    let query = super::targeting::query(&inner, true, true)?.ok_or_else(|| {
        ToolFailure::Invalid(format!(
            "{key}: give a label, identifier, value, role or state."
        ))
    })?;
    let max_times = if repeat {
        Some(
            inner
                .int("max_times", 1, MAX_REPEAT_TIMES)?
                .ok_or_else(|| {
                    ToolFailure::Invalid(format!(
                        "repeat_until needs max_times, from 1 to {MAX_REPEAT_TIMES}."
                    ))
                })? as u8,
        )
    } else {
        None
    };
    Ok(Some((
        WaitCondition {
            query,
            timeout_ms: if repeat {
                0
            } else {
                inner.int("timeout_ms", 0, 600_000)?.unwrap_or(0) as u64
            },
            gone: inner.bool("gone")?.unwrap_or(false),
        },
        max_times,
    )))
}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolCall {
    ListDevices {
        booted_only: bool,
        /// `format` json: one object per device, with what Tether knows of how a simulator runs.
        json: bool,
    },
    BootDevice {
        /// Start an Android emulator without its saved state.
        cold: bool,
    },
    ShutdownDevice,
    RestartDevice {
        /// Apple simulators: start it slim (`true`) or full (`false`); `None` keeps how it ran.
        slim: Option<bool>,
    },
    EraseDevice,
    /// `release_device`: the agents are done with the device.
    ReleaseDevice,
    Screenshot {
        resolution: ImageResolution,
        jpeg: bool,
    },
    SaveScreenshot {
        path: Option<PathBuf>,
    },
    /// `watch_frame`: one frame of a live view.
    WatchFrame(super::watch::WatchFrameCall),
    DescribeUi {
        reach: Option<Vec<tether_reach::Target>>,
        keyboard_only: bool,
        interactive_only: bool,
        refs: bool,
        include_offscreen: bool,
        /// What VoiceOver or TalkBack would read, in order, instead of the tree.
        reading_order: bool,
        /// `format: "json"`: structured output instead of lines.
        json: bool,
    },
    Settle(SettleOptions),
    Tap {
        target: TapRequest,
        settle: Option<SettleOptions>,
    },
    DoubleTap {
        target: TapTarget,
        settle: Option<SettleOptions>,
    },
    LongPress {
        target: TapTarget,
        duration_ms: u64,
        settle: Option<SettleOptions>,
    },
    Swipe {
        motion: Motion,
        duration_ms: u64,
    },
    DragElements {
        from: TapTarget,
        to: TapTarget,
        hold_ms: u64,
        duration_ms: u64,
    },
    AssertUi {
        query: ElementQuery,
        predicate: String,
    },
    SetPickerValue {
        target: TapTarget,
        value: String,
        next: Option<bool>,
        max_steps: u8,
    },
    SetSlider {
        target: TapTarget,
        value: f64,
    },
    Drag {
        motion: Motion,
        hold_ms: u64,
        duration_ms: u64,
    },
    Pinch {
        center: Option<TapTarget>,
        scale: f64,
        duration_ms: u64,
    },
    Gesture(super::gesture::Gesture),
    FoldTimeline(super::timeline::FoldTimeline),
    Scroll {
        direction: ScrollDirection,
        distance: f64,
        stop_before_lift: bool,
        search: Option<Box<super::targeting::ScrollSearch>>,
    },
    TypeText {
        text: String,
        hardware: Option<HardwareText>,
        submit: bool,
        /// Empty the focused field first, the way `fill` empties a field.
        clear: bool,
        typing: TypingRoute,
    },
    Fill {
        fields: Vec<FillField>,
        submit: bool,
    },
    ImeAction,
    PressKey {
        stroke: Keystroke,
        name: String,
        modifiers: Vec<String>,
    },
    KeySequence {
        strokes: Vec<Keystroke>,
    },
    PressButton {
        button: HardwareButton,
        name: &'static str,
        /// Hold the button this long before releasing it; `None` is a press.
        hold_ms: Option<u64>,
    },
    RotateCrown {
        /// Crown units; positive moves a list toward its end.
        amount: f64,
        duration_ms: u64,
    },
    SystemAction {
        action: SystemAction,
    },
    WaitFor {
        query: ElementQuery,
        timeout_ms: u64,
        gone: bool,
        /// `return_ui`: the screen that met the condition, or the latest one when time ran out.
        screen: Option<ScreenRequest>,
    },
    ListApps {
        include_system: bool,
        running_only: bool,
        /// `format: "json"`: structured output instead of lines.
        json: bool,
    },
    LaunchApp {
        /// Exactly one of `bundle_id` and `name` is given.
        bundle_id: Option<String>,
        /// The app's display name, to be matched against the installed apps.
        name: Option<String>,
        arguments: Vec<String>,
        android_extras: Vec<String>,
        /// Environment variables of the launched process (simulators only).
        environment: Vec<(String, String)>,
        terminate_running: bool,
        /// The language, region and time zone for this launch.
        overrides: LaunchOverrides,
        /// How long to wait for the app to draw its first screen, when the call sets it.
        wait: Option<Duration>,
    },
    TerminateApp {
        bundle_id: String,
    },
    InstallApp {
        path: String,
    },
    UninstallApp {
        bundle_id: String,
    },
    ClearAppData {
        bundle_id: String,
    },
    OpenUrl {
        url: String,
    },
    GetForegroundApp,
    DownloadAppData {
        bundle_id: String,
        destination: Option<PathBuf>,
    },
    StartRecording {
        path: Option<PathBuf>,
        write_index: bool,
    },
    StopRecording,
    RecordingStatus,
    ListCrashReports {
        kind: Option<ReportKind>,
        app: Option<String>,
        limit: usize,
        json: bool,
        /// How long to keep looking for a report written after the call started; 0 looks once.
        wait_seconds: u64,
    },
    ReadCrashReport {
        report: ReportChoice,
        raw: bool,
        json: bool,
    },
    ReadLogs {
        filter: LogFilter,
        last_seconds: u64,
        limit: u32,
        json: bool,
    },
    ListSchemes {
        project: PathBuf,
    },
    BuildAndRun {
        project: PathBuf,
        scheme: Option<String>,
        configuration: String,
    },
    RequestUser {
        message: String,
        reason: HandoffReason,
    },
    Unlock(super::unlock::UnlockCall),
    Batch {
        steps: Vec<BatchStep>,
        return_ui: bool,
    },
    /// `run_steps`: text commands, read and checked before any runs.
    RunSteps {
        lines: Vec<super::step_text::Line>,
    },
    /// `run_on_devices`: text commands for several devices, read and checked before any runs.
    RunOnDevices {
        runs: Vec<DeviceRun>,
    },
    /// `run_goal`: a goal for a model to drive the device toward (`crate::goal`).
    RunGoal {
        goal: String,
        app: Option<String>,
        max_steps: usize,
        /// The file to write the commands that ran to, for `run_steps` to run again.
        save: Option<PathBuf>,
    },
    /// The `lookin_*` tools.
    Lookin(LookinCall),
    /// The `network_*` tools.
    Network(NetworkCall),
    Buffer(super::buffer::BufferCall),
    /// `get_device_settings`, `set_device_setting` and the location tools.
    Settings(SettingsCall),
    /// The push, permission, status bar and keychain tools.
    AppActions(AppActionsCall),
    /// `set_camera_feed`.
    Camera(CameraCall),
    SimulatorControls(super::simulator_controls::Call),
    /// `copy_selection`, `get_clipboard` and `set_clipboard`.
    Clipboard(super::clipboard::Call),
    EmulatorEvents(super::emulator_events::Call),
    Utility(super::utilities::Call),
    /// `get_user_defaults`, `set_user_default` and `delete_user_default`.
    UserDefaults(UserDefaultsCall),
    /// `set_device_language`.
    Language(LanguageCall),
    /// `list_app_files`, `read_app_file` and `write_app_file`.
    AppFiles(AppFilesCall),
    /// `build_history`.
    BuildHistory(super::build_history::BuildHistoryCall),
    /// `accessibility_audit`.
    Accessibility(super::accessibility::AccessibilityCall),
    /// `get_alert` and `handle_alert`.
    Alert(AlertCall),
    /// `rotate`, `go_back`, `hide_keyboard` and `toggle_keyboard`.
    Navigation(NavigationCall),
    /// Managing Apple simulators and Android emulators.
    Simulators(SimulatorsCall),
    /// The emulator snapshot tools.
    Snapshots(super::snapshots::SnapshotsCall),
    /// What Tether's window shows or trusts: `select_device`, the mirroring tools,
    /// `remove_device_from_list`, `unpair_device`.
    Window(WindowCall),
    /// Tether's own settings and diagnostics: `get_tether_settings`, `set_tether_setting` and
    /// `export_diagnostics`.
    Tether(TetherCall),
    /// `set_up_device_control` and `remove_device_control`.
    Control(super::device_control::ControlCall),
    /// `start_browser_pairing`: remote control in a web browser.
    Browser(BrowserCall),
    ManageBrowser(crate::browser_host::BrowserManagement),
    /// `list_webviews`, `inspect_webview_element`, `get_webview_html`, `get_webview_console` and
    /// `evaluate_webview_js`.
    Web(super::webview::WebCall),
    /// `request_review`, `list_reviews`, `get_review`, `resolve_note` and `save_review`.
    Review(ReviewCall),
}

pub const BUTTON_NAMES: [(&str, HardwareButton); 8] = [
    ("action", HardwareButton::Action),
    ("app_switcher", HardwareButton::AppSwitcher),
    ("home", HardwareButton::Home),
    ("lock", HardwareButton::Lock),
    ("side", HardwareButton::Side),
    ("siri", HardwareButton::Siri),
    ("volume_down", HardwareButton::VolumeDown),
    ("volume_up", HardwareButton::VolumeUp),
];

/// The longest `press_button` hold: long enough for a watch's power-off sheet (about 2 s) and
/// an emergency call countdown, short enough that a mistaken call ends soon.
pub const MAX_BUTTON_HOLD_MS: u64 = 10_000;

/// Which report `read_crash_report` reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportChoice {
    /// The one with this id, from `list_crash_reports`.
    Id(String),
    /// The newest crash report, optionally of one app (a process name or bundle id), after
    /// waiting up to `wait_seconds` for one newer than the call.
    Latest {
        app: Option<String>,
        wait_seconds: u64,
    },
}

impl ReportChoice {
    fn parse(args: &Args) -> Result<Self, ToolFailure> {
        let latest = args.bool("latest")?.unwrap_or(false);
        let id = args.non_empty("id")?;
        let invalid = |text: &str| ToolFailure::Invalid(format!("read_crash_report: {text}"));
        match (id, latest) {
            (Some(_), true) => Err(invalid("give \"id\" or \"latest\": true, not both.")),
            (Some(id), false) => {
                if args.has("app") || args.has("wait_seconds") {
                    return Err(invalid(
                        "\"app\" and \"wait_seconds\" go with \"latest\": true; an id already names one report.",
                    ));
                }
                Ok(Self::Id(id))
            }
            (None, true) => Ok(Self::Latest {
                app: args.non_empty("app")?,
                wait_seconds: args
                    .int("wait_seconds", 0, MAX_REPORT_WAIT_SECONDS as i64)?
                    .unwrap_or(0) as u64,
            }),
            (None, false) => Err(invalid(
                "give \"id\" (from list_crash_reports), or \"latest\": true for the newest crash report.",
            )),
        }
    }
}

/// The longest `list_crash_reports` waits for a report to be written.
pub const MAX_REPORT_WAIT_SECONDS: u64 = 120;

/// The largest `rotate_crown` turn in one call. 100 units scroll watchOS Settings about three
/// rows, so this is a long list; a bigger turn is better split so the agent can look between.
pub const MAX_CROWN_AMOUNT: f64 = 1_000.0;

/// How long a `rotate_crown` turn takes when the agent does not say: a brisk flick of the crown.
pub const DEFAULT_CROWN_DURATION_MS: u64 = 300;

/// A call and the device it names, as the agent sent them.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedCall {
    pub tool: Tool,
    pub call: ToolCall,
    pub observation: Option<Box<ActionObservation>>,
    /// Keep an explicit JSON request even when the call asks for no screen. The holder can
    /// withhold a result before the tool has had a chance to render it.
    pub requested_json: bool,
    /// The `device` argument; `None` means "the only booted device".
    pub device: Option<String>,
}

pub fn exact_app_id(value: &str) -> bool {
    value.len() <= 255
        && value.contains('.')
        && value.split('.').all(|part| {
            part.as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
        })
}

/// One device of a `run_on_devices` call, and the commands it gets.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceRun {
    /// The device's id or name, as the agent sent it.
    pub device: String,
    pub commands: String,
    pub lines: Vec<super::step_text::Line>,
}

/// The commands of `text`, without the two that only end a goal.
fn step_lines(tool: &str, text: &str) -> Result<Vec<super::step_text::Line>, ToolFailure> {
    use super::step_text::Command;
    let lines = super::step_text::parse(tool, text)?;
    if let Some(line) = lines
        .iter()
        .find(|line| matches!(line.command, Command::Done(_) | Command::Handoff(_)))
    {
        return Err(ToolFailure::Invalid(format!(
            "{tool}: line {} ({}) ends a goal, which only run_goal does: leave it out, and answer in your own reply. Nothing was done.",
            line.number, line.command
        )));
    }
    Ok(lines)
}

fn types_text(lines: &[super::step_text::Line]) -> bool {
    use super::step_text::Command;
    lines
        .iter()
        .any(|line| matches!(line.command, Command::Fill(..) | Command::Type(_)))
}

/// The runs of a `run_on_devices` call. Every device's commands are read here, so a mistake in
/// one refuses the whole call before any device is touched.
fn device_runs(args: &Args<'_>) -> Result<Vec<DeviceRun>, ToolFailure> {
    const TOOL: &str = "run_on_devices";
    let shared = args.string("commands")?;
    let Some(items) = args.object_array("devices")? else {
        return Err(args.required_error("devices"));
    };
    if !(2..=8).contains(&items.len()) {
        return Err(args.invalid(
            "devices",
            "an array of 2 to 8 devices (for one, use run_steps)",
        ));
    }
    let mut runs = Vec::new();
    for item in items {
        let item = Args::new(TOOL, item.as_object().expect("checked by object_array"));
        let device = item.required_string("device")?;
        let own = item.string("commands")?;
        let Some(commands) = own.as_ref().or(shared.as_ref()) else {
            return Err(ToolFailure::Invalid(format!(
                "{TOOL}: \"{device}\" has no commands. Give it its own, or give commands for every device. Nothing was done."
            )));
        };
        let lines = step_lines(&format!("{TOOL} (\"{device}\")"), commands)?;
        if own.is_none()
            && let Some(line) = lines.iter().find(|line| line.command.names_a_ref())
        {
            return Err(ToolFailure::Invalid(format!(
                "{TOOL}: line {} ({}) of the shared commands uses a ref, which belongs to one device's screen. Use an identifier or label, or put it in that device's own commands. Nothing was done.",
                line.number,
                line.command.without_typed_text()
            )));
        }
        runs.push(DeviceRun {
            device,
            commands: commands.clone(),
            lines,
        });
    }
    Ok(runs)
}

/// What a step of a batch may hold.
const STEP_KEYS: [&str; 6] = [
    "tool",
    "arguments",
    "wait_for",
    "when",
    "repeat_until",
    "include_image",
];
const STEP_SHAPE: &str = r#"A step looks like {"tool": "tap", "arguments": {"ref": "@e2"}}."#;

/// Refuses an argument that is not one of the tool's but is spelled like one: `bundleId` or
/// `BUNDLE_ID` for `bundle_id`, `deviceId`, `device_id` or `udid` for `device`, `id` for
/// `identifier`. Unknown arguments are otherwise ignored, and ignoring one of these would act on the
/// wrong device, app or element.
fn misspelled_argument(tool: Tool, values: &Map<String, Value>) -> Result<(), ToolFailure> {
    fn squashed(key: &str) -> String {
        key.chars()
            .filter(|c| !matches!(c, '_' | '-' | ' '))
            .flat_map(char::to_lowercase)
            .collect()
    }
    if values.is_empty() {
        return Ok(());
    }
    let schema = tool.input_schema();
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Ok(());
    };
    for key in values.keys().filter(|key| !properties.contains_key(*key)) {
        let near = squashed(key);
        let meant = properties
            .keys()
            .find(|name| squashed(name) == near)
            .or_else(|| {
                let name = match near.as_str() {
                    "deviceid" | "udid" => "device",
                    "id" => "identifier",
                    _ => return None,
                };
                properties.get_key_value(name).map(|(name, _)| name)
            });
        if let Some(meant) = meant {
            return Err(ToolFailure::Invalid(format!(
                "{}: unknown argument {key:?}; the argument is \"{meant}\". Nothing was done.",
                tool.name()
            )));
        }
    }
    Ok(())
}

impl ParsedCall {
    pub fn parse(
        tool: Tool,
        values: &Map<String, Value>,
        home: &Path,
    ) -> Result<Self, ToolFailure> {
        let args = Args::new(tool.name(), values);
        if tool == Tool::UnlockDevice {
            // First, because the next check repeats the name of an argument it does not know.
            super::unlock::refuse_other_arguments(values)?;
        }
        misspelled_argument(tool, values)?;
        if let Some(guard) = values.get("if_checked")
            && (tool != Tool::Tap || !guard.is_boolean())
        {
            return Err(args.invalid("if_checked", "a boolean guard for tap"));
        }
        if tool == Tool::ClearAppData
            && let Some(device) = args.string("device")?
            && device.trim() != device
        {
            return Err(ToolFailure::Invalid("Use the exact device ID.".into()));
        }
        if tool == Tool::ClearAppData
            && values
                .keys()
                .any(|key| !matches!(key.as_str(), "device" | "bundle_id"))
        {
            return Err(ToolFailure::Invalid(
                "clear_app_data only accepts device and bundle_id.".into(),
            ));
        }
        let device = args
            .string("device")?
            .map(|d| d.trim_matches(' ').to_owned())
            .filter(|d| !d.is_empty());
        let call = ToolCall::parse(tool, &args, home)?;
        let observation = ActionObservation::parse(tool, &args)?;
        Ok(Self {
            tool,
            call,
            observation,
            requested_json: args
                .value("format")
                .and_then(Value::as_str)
                .is_some_and(|format| format.eq_ignore_ascii_case("json")),
            device,
        })
    }

    /// Whether the call runs against a device. `request_user` uses one only when given.
    pub fn needs_device(&self) -> bool {
        match self.call {
            ToolCall::ListDevices { .. }
            | ToolCall::ListSchemes { .. }
            // Each device's run is a call of its own, which names it.
            | ToolCall::RunOnDevices { .. }
            | ToolCall::BuildHistory(_)
            | ToolCall::Tether(_)
            | ToolCall::Browser(_)
            | ToolCall::ManageBrowser(_)
            | ToolCall::Simulators(SimulatorsCall::Create { .. })
            | ToolCall::Simulators(SimulatorsCall::ListModels { .. })
            | ToolCall::Simulators(SimulatorsCall::ListRuntimes { .. }) => false,
            // A build names a runtime or a device: only a device makes it a device call.
            ToolCall::Simulators(SimulatorsCall::BuildSharedCache { runtime: Some(_) }) => false,
            ToolCall::RequestUser { .. } => self.device.is_some(),
            ToolCall::Review(
                ReviewCall::List { .. }
                | ReviewCall::Get { .. }
                | ReviewCall::ResolveNote {
                    capture_after: false,
                    ..
                }
                | ReviewCall::Save {
                    review_id: Some(_), ..
                },
            ) => self.device.is_some(),
            ToolCall::Review(ReviewCall::Save {
                request_id: Some(_),
                outcome:
                    crate::review::ReviewOutcome::Approved | crate::review::ReviewOutcome::Declined,
                ref notes,
                ..
            }) if notes.is_empty() => self.device.is_some(),
            _ => true,
        }
    }
}

fn launch_arguments(args: &Args) -> Result<(Vec<String>, Vec<String>), ToolFailure> {
    let Some(Value::Object(fields)) = args.value("arguments") else {
        return Ok((
            args.string_array("arguments")?.unwrap_or_default(),
            Vec::new(),
        ));
    };
    let invalid = || {
        args.invalid("arguments", "named strings, integers, booleans or nonempty string lists, with keys without leading dashes")
    };
    let mut arguments = Vec::new();
    let mut extras = Vec::new();
    let mut size = 0;
    for (key, value) in fields {
        if key.is_empty()
            || key.starts_with('-')
            || key.len() > 256
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        {
            return Err(invalid());
        }
        let (flag, extra, apple) = match value {
            Value::String(text) if !text.contains('\0') => ("--es", text.clone(), text.clone()),
            Value::Bool(_) => ("--ez", value.to_string(), value.to_string()),
            Value::Number(number) => {
                let integer = number.as_i64().ok_or_else(invalid)?;
                let flag = if i32::try_from(integer).is_ok() {
                    "--ei"
                } else {
                    "--el"
                };
                (flag, integer.to_string(), integer.to_string())
            }
            Value::Array(items) if !items.is_empty() => {
                let mut android = Vec::new();
                let mut apple = Vec::new();
                for item in items {
                    let text = item
                        .as_str()
                        .filter(|text| {
                            !text.contains('\0') && !text.is_empty() && !text.ends_with('\\')
                        })
                        .ok_or_else(invalid)?;
                    android.push(text.replace(',', "\\,"));
                    apple.push(
                        if text
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
                        {
                            text.to_owned()
                        } else {
                            item.to_string()
                        },
                    );
                }
                ("--esa", android.join(","), format!("({})", apple.join(",")))
            }
            _ => return Err(invalid()),
        };
        size += key.len() + extra.len().max(apple.len()) + 16;
        if size > 64 * 1024 {
            return Err(invalid());
        }
        arguments.extend([format!("-{key}"), apple]);
        extras.extend([flag.into(), key.clone(), extra]);
    }
    Ok((arguments, extras))
}

/// `launch_app`'s `environment`: names to values. Numbers and booleans are written out, since
/// models send `{"PORT": 8080}`; an empty name, or one with `=` or a NUL, is not a variable.
fn parse_environment(args: &Args) -> Result<Vec<(String, String)>, ToolFailure> {
    let expected = "an object of variable names to text values";
    let Some(value) = args.value("environment") else {
        return Ok(Vec::new());
    };
    let Value::Object(map) = value else {
        return Err(args.invalid("environment", expected));
    };
    let mut variables = Vec::new();
    for (name, value) in map {
        if name.is_empty() || name.contains(['=', '\0']) {
            return Err(ToolFailure::Invalid(format!(
                "launch_app: \"environment\" has the variable name \"{name}\", which is not a valid name."
            )));
        }
        let text = match value {
            Value::String(text) => text.clone(),
            Value::Number(number) => number.to_string(),
            Value::Bool(flag) => flag.to_string(),
            _ => return Err(args.invalid("environment", expected)),
        };
        if text.contains('\0') {
            return Err(args.invalid("environment", expected));
        }
        variables.push((name.clone(), text));
    }
    Ok(variables)
}

impl ToolCall {
    fn parse(tool: Tool, args: &Args, home: &Path) -> Result<Self, ToolFailure> {
        let name = tool.name();
        let invalid = |message: String| ToolFailure::Invalid(message);
        let path_arg = |key: &str| -> Result<Option<PathBuf>, ToolFailure> {
            let Some(text) = args.non_empty(key)? else {
                return Ok(None);
            };
            let expanded = expand_tilde(&text, home);
            if !expanded.starts_with('/') {
                return Err(invalid(format!(
                    "{name}: \"{key}\" must be an absolute path on this Mac."
                )));
            }
            Ok(Some(PathBuf::from(expanded)))
        };
        let target = || -> Result<TapTarget, ToolFailure> {
            let x = args.number("x")?;
            let y = args.number("y")?;
            let query = super::targeting::query(args, false, false)?;
            let reference = args.non_empty("ref")?;
            let mut named: Vec<String> = Vec::new();
            if x.is_some() || y.is_some() {
                named.push(
                    ["x", "y"]
                        .into_iter()
                        .filter(|key| args.has(key))
                        .collect::<Vec<_>>()
                        .join("/"),
                );
            }
            if query.is_some() {
                let given: Vec<&str> = ["label", "identifier", "role", "state"]
                    .into_iter()
                    .filter(|key| args.has(key))
                    .collect();
                named.push(given.join("/"));
            }
            if reference.is_some() {
                named.push("ref".into());
            }
            match named.len() {
                1 => {}
                0 => {
                    return Err(invalid(format!(
                        "{name}: give coordinates (x and y), a selector (label, identifier, role or state), or a ref."
                    )));
                }
                _ => {
                    // Taking either would be a guess: they may point at different controls.
                    let (last, rest) = named.split_last().expect("two or more");
                    return Err(invalid(format!(
                        "{name}: {} and {last} each name a target, and they may point at different places, so nothing was sent. Give one: remove {}.",
                        rest.join(", "),
                        named.join(", or remove ")
                    )));
                }
            }
            if args.has("at") && !matches!(tool, Tool::Tap | Tool::DoubleTap | Tool::LongPress) {
                return Err(invalid(format!(
                    "{name}: at is for tap, double_tap and long_press."
                )));
            }
            let place = match args.value("at") {
                Some(at) => Some(
                    at.as_array()
                        .filter(|pair| pair.len() == 2)
                        .and_then(|pair| Some([pair[0].as_f64()?, pair[1].as_f64()?]))
                        .filter(|pair| pair.iter().all(|part| (0.0..=1.0).contains(part)))
                        .ok_or_else(|| {
                            args.invalid("at", "[x, y], fractions of the element from 0 to 1")
                        })?,
                ),
                None => None,
            };
            if let Some(query) = query {
                return Ok(match place {
                    Some(place) => TapTarget::ElementAt(query, place),
                    None => TapTarget::Element(query),
                });
            }
            if let Some(place) = place {
                return match reference {
                    Some(reference) => Ok(TapTarget::RefAt(reference, place)),
                    None => Err(invalid(format!(
                        "{name}: at is a place inside an element, so it needs a label, identifier, role, state or ref."
                    ))),
                };
            }
            if let Some(reference) = reference {
                return Ok(TapTarget::Ref(reference));
            }
            match (x, y) {
                (Some(x), Some(y)) => Ok(TapTarget::Point(Point::new(x, y))),
                _ => Err(invalid(format!("{name}: x and y must be given together."))),
            }
        };
        let settle_options = |default_json| -> Result<SettleOptions, ToolFailure> {
            Ok(SettleOptions {
                allow_changing_text: false,
                timeout_ms: args
                    .int("timeout_ms", 1, MAX_TIMEOUT_MS)?
                    .map_or(DEFAULT_TIMEOUT_MS, |ms| ms as u64),
                json: args
                    .choice("format", &["text", "json"])?
                    .map_or(default_json, |format| format == "json"),
            })
        };
        let after_gesture = || -> Result<Option<SettleOptions>, ToolFailure> {
            // A top-level timeout_ms is settle's only when settling; see ActionObservation.
            if !args.bool("settle")?.unwrap_or(false) {
                args.choice("format", &["text", "json"])?;
                return Ok(None);
            }
            // With `return_ui` the settled screen is returned, which is text like any other.
            settle_options(!args.bool("return_ui")?.unwrap_or(false)).map(Some)
        };
        let motion = || -> Result<Motion, ToolFailure> {
            let endpoints = ["from_x", "from_y", "to_x", "to_y"];
            if let Some(path) = args.points("path", 2, 500)? {
                if endpoints.iter().any(|key| args.has(key)) {
                    return Err(invalid(format!(
                        "{name}: give either path or from_x, from_y, to_x and to_y, not both."
                    )));
                }
                return Ok(Motion::Path(path));
            }
            Ok(Motion::Line(
                Point::new(
                    args.required_number("from_x")?,
                    args.required_number("from_y")?,
                ),
                Point::new(args.required_number("to_x")?, args.required_number("to_y")?),
            ))
        };
        let ms = |key: &str, default: u64| -> Result<u64, ToolFailure> {
            Ok(args
                .int(key, 1, 60_000)?
                .map(|v| v as u64)
                .unwrap_or(default))
        };

        Ok(match tool {
            Tool::ListDevices => Self::ListDevices {
                booted_only: args.choice("state", &["booted", "all"])? == Some("booted"),
                json: args.choice("format", &["text", "json"])? == Some("json"),
            },
            Tool::BootDevice => {
                args.required_string("device")?;
                Self::BootDevice {
                    cold: args.bool("cold_boot")?.unwrap_or(false),
                }
            }
            Tool::ShutdownDevice => {
                args.required_string("device")?;
                Self::ShutdownDevice
            }
            Tool::RestartDevice => {
                args.required_string("device")?;
                Self::RestartDevice {
                    slim: args.bool("slim")?,
                }
            }
            Tool::EraseDevice => {
                args.required_string("device")?;
                Self::EraseDevice
            }
            Tool::ReleaseDevice => {
                args.required_string("device")?;
                Self::ReleaseDevice
            }
            Tool::Screenshot => Self::Screenshot {
                resolution: if args.choice("resolution", &["points", "native"])? == Some("native") {
                    ImageResolution::Native
                } else {
                    ImageResolution::Points
                },
                jpeg: args.choice("format", &["png", "jpeg"])? == Some("jpeg"),
            },
            Tool::SaveScreenshot => {
                let path = path_arg("path")?;
                if let Some(path) = &path
                    && let Some(ext) = path.extension().and_then(|e| e.to_str())
                    && !["png", "jpg", "jpeg"].contains(&ext.to_lowercase().as_str())
                {
                    return Err(invalid(
                        "save_screenshot: \"path\" must end in .png, .jpg or .jpeg, or be a folder.".into(),
                    ));
                }
                Self::SaveScreenshot { path }
            }
            Tool::WatchFrame => Self::WatchFrame(super::watch::WatchFrameCall::parse(args)?),
            Tool::DescribeUi => {
                let keyboard_only = args.bool("keyboard_only")?.unwrap_or(false);
                let json = args.choice("format", &["text", "json"])? == Some("json");
                if keyboard_only
                    && (!json
                        || [
                            "reach",
                            "interactive_only",
                            "refs",
                            "reading_order",
                            "include_offscreen",
                        ]
                        .iter()
                        .any(|name| args.has(name)))
                {
                    return Err(args.invalid(
                        "keyboard_only",
                        "used only with format: json and no other filters",
                    ));
                }
                let interactive_only = args.bool("interactive_only")?.unwrap_or(false);
                let refs = args.bool("refs")?.unwrap_or(false);
                let reading_order = args.bool("reading_order")?.unwrap_or(false);
                let include_offscreen = args.bool("include_offscreen")?.unwrap_or(false);
                let reach = if let Some(value) = args.value("reach") {
                    if refs || interactive_only || reading_order || include_offscreen {
                        return Err(
                            args.invalid("reach", "used without snapshot or reading filters")
                        );
                    }
                    let invalid = || {
                        args.invalid(
                            "reach",
                            "1 to 64 touch targets with a role, label or identifier, and frame",
                        )
                    };
                    let query = tether_reach::Query {
                        targets: serde_json::from_value(value.clone()).map_err(|_| invalid())?,
                    };
                    if !query.valid() || value.to_string().len() > tether_reach::BODY_LIMIT {
                        return Err(invalid());
                    }
                    Some(query.targets)
                } else {
                    None
                };
                if reading_order && (refs || interactive_only) {
                    return Err(ToolFailure::Invalid(
                        "describe_ui: \"reading_order\" lists what the screen reader stops on, so it takes neither \"refs\" nor \"interactive_only\".".into(),
                    ));
                }
                Self::DescribeUi {
                    reach,
                    keyboard_only,
                    interactive_only,
                    refs,
                    include_offscreen,
                    reading_order,
                    json,
                }
            }
            Tool::Settle => Self::Settle(SettleOptions {
                allow_changing_text: args.bool("allow_changing_text")?.unwrap_or(false),
                ..settle_options(false)?
            }),
            Tool::Tap => Self::Tap {
                target: if args.has("if_checked") {
                    let invalid_guard =
                        || invalid("tap: if_checked requires a boolean and a ref alone.".into());
                    let expected = args.bool("if_checked")?.ok_or_else(invalid_guard)?;
                    let TapTarget::Ref(reference) = target()? else {
                        return Err(invalid_guard());
                    };
                    if args.has("intent") || crate::ax_refs::ref_number(&reference).is_none() {
                        return Err(invalid_guard());
                    }
                    TapRequest::Checked {
                        reference,
                        expected,
                    }
                } else if let Some(intent) = args.string("intent")? {
                    let intent = intent.trim();
                    if intent.is_empty()
                        || intent.chars().count() > 256
                        || intent.chars().any(char::is_control)
                        || [
                            "x",
                            "y",
                            "ref",
                            "label",
                            "identifier",
                            "role",
                            "state",
                            "value",
                            "at",
                        ]
                        .iter()
                        .any(|key| args.has(key))
                    {
                        return Err(args.invalid(
                            "intent",
                            "one short tap goal (1–256 characters), without another target",
                        ));
                    }
                    TapRequest::Intent(intent.to_owned())
                } else {
                    TapRequest::Direct(target()?)
                },
                settle: after_gesture()?,
            },
            Tool::DoubleTap => Self::DoubleTap {
                target: target()?,
                settle: after_gesture()?,
            },
            Tool::LongPress => Self::LongPress {
                target: target()?,
                duration_ms: ms("duration_ms", defaults::LONG_PRESS_MS)?,
                settle: after_gesture()?,
            },
            Tool::Swipe => Self::Swipe {
                motion: motion()?,
                duration_ms: ms("duration_ms", defaults::SWIPE_MS)?,
            },
            Tool::Drag if args.has("from") || args.has("to") => {
                if ["from_x", "from_y", "to_x", "to_y", "path"]
                    .iter()
                    .any(|key| args.has(key))
                {
                    return Err(invalid(
                        "drag: element endpoints cannot be mixed with a path or coordinates."
                            .into(),
                    ));
                }
                Self::DragElements {
                    from: super::targeting::endpoint(args, "from")?,
                    to: super::targeting::endpoint(args, "to")?,
                    hold_ms: args
                        .int("hold_ms", 0, 10_000)?
                        .unwrap_or(defaults::DRAG_HOLD_MS as i64)
                        as u64,
                    duration_ms: ms("duration_ms", 500)?,
                }
            }
            Tool::Drag => Self::Drag {
                motion: motion()?,
                hold_ms: args
                    .int("hold_ms", 0, 10_000)?
                    .map(|v| v as u64)
                    .unwrap_or(defaults::DRAG_HOLD_MS),
                duration_ms: ms("duration_ms", 500)?,
            },
            Tool::Pinch => {
                let center = if ["x", "y", "ref", "label", "identifier"]
                    .iter()
                    .any(|key| args.has(key))
                {
                    Some(target()?)
                } else {
                    None
                };
                let scale = args.required_number("scale")?;
                if !(0.1..=10.0).contains(&scale) {
                    return Err(args.invalid("scale", "from 0.1 to 10"));
                }
                Self::Pinch {
                    center,
                    scale,
                    duration_ms: ms("duration_ms", 500)?,
                }
            }
            Tool::Gesture => Self::Gesture(super::gesture::Gesture::parse(args)?),
            Tool::FoldTimeline => Self::FoldTimeline(super::timeline::FoldTimeline::parse(args)?),
            Tool::Scroll => {
                let direction = match args.choice("direction", &["up", "down", "left", "right"])? {
                    Some("up") => ScrollDirection::Up,
                    Some("down") => ScrollDirection::Down,
                    Some("left") => ScrollDirection::Left,
                    Some("right") => ScrollDirection::Right,
                    _ => return Err(invalid("scroll: \"direction\" is required.".into())),
                };
                let distance = args
                    .number("distance")?
                    .unwrap_or(defaults::SCROLL_DISTANCE);
                if distance <= 0.0 || distance > 1.0 {
                    return Err(invalid(
                        "scroll: \"distance\" must be greater than 0 and at most 1.".into(),
                    ));
                }
                Self::Scroll {
                    direction,
                    distance,
                    stop_before_lift: args.bool("stop_before_lift")?.unwrap_or(false),
                    search: super::targeting::ScrollSearch::parse(args)?,
                }
            }
            Tool::TypeText => {
                // Ignoring a target would type into whatever field has the keyboard.
                if let Some(key) = ["label", "identifier", "ref", "x", "y"]
                    .into_iter()
                    .find(|key| args.has(key))
                {
                    return Err(invalid(format!(
                        "type_text: it types into the field that has the keyboard and takes no \"{key}\". Use fill with fields [{{\"ref\": \"@e2\", \"text\": \"…\"}}] to choose the field. Nothing was typed."
                    )));
                }
                // An empty string is a legal (if pointless) text, so do not use required_string.
                let Some(text) = args.string("text")? else {
                    return Err(invalid("type_text: \"text\" is required.".into()));
                };
                let hardware = args
                    .string("layout")?
                    .map(|name| KeyboardLayout::parse(&name)?.prepare(&text))
                    .transpose()
                    .map_err(|error| invalid(format!("type_text: {error}")))?;
                let typing = match args.choice("typing", &["auto", "direct", "keys"])? {
                    Some("direct") => TypingRoute::Direct,
                    Some("keys") => TypingRoute::Keys,
                    _ => TypingRoute::Auto,
                };
                if typing == TypingRoute::Direct && hardware.is_some() {
                    return Err(invalid(
                        "type_text: \"layout\" sends keystrokes, so it cannot go with \"typing\": \"direct\". Nothing was typed."
                            .into(),
                    ));
                }
                Self::TypeText {
                    text,
                    hardware,
                    typing,
                    submit: args.bool("submit")?.unwrap_or(false),
                    clear: args.bool("clear")?.unwrap_or(false),
                }
            }
            Tool::Fill => {
                let Some(items) = args.object_array("fields")? else {
                    return Err(invalid(
                        "fill: \"fields\" is required, such as [{\"ref\": \"@e2\", \"text\": \"…\"}].".into(),
                    ));
                };
                if items.is_empty() || items.len() > 50 {
                    return Err(args.invalid("fields", "an array of 1 to 50 fields"));
                }
                let mut fields = Vec::new();
                for (index, item) in items.iter().enumerate() {
                    let number = index + 1;
                    let object = item.as_object().expect("checked by object_array");
                    let field = Args::new("fill", object);
                    let label = field.non_empty("label")?;
                    let identifier = field.non_empty("identifier")?;
                    let reference = field.non_empty("ref")?;
                    let target = match (label, identifier, reference) {
                        (Some(label), None, None) => TapTarget::Element(ElementQuery::Label(label)),
                        (None, Some(identifier), None) => {
                            TapTarget::Element(ElementQuery::Identifier(identifier))
                        }
                        (None, None, Some(reference))
                            if crate::ax_refs::is_element_ref(&reference) =>
                        {
                            TapTarget::Ref(reference)
                        }
                        (None, None, Some(reference)) => {
                            return Err(invalid(format!(
                                "fill: field {number} has ref {reference:?}; a ref looks like @e2, from describe_ui with refs=true."
                            )));
                        }
                        (None, None, None) if object.contains_key("id") => {
                            return Err(invalid(format!(
                                "fill: field {number} has \"id\"; the key is \"identifier\". Nothing was done."
                            )));
                        }
                        _ => {
                            return Err(invalid(format!(
                                "fill: field {number} needs exactly one of label, identifier or ref."
                            )));
                        }
                    };
                    let Some(text) = field.string("text")? else {
                        return Err(invalid(format!("fill: field {number} needs \"text\".")));
                    };
                    fields.push(FillField {
                        target,
                        text,
                        clear: field.bool("clear")?.unwrap_or(true),
                    });
                }
                Self::Fill {
                    fields,
                    submit: args.bool("submit")?.unwrap_or(false),
                }
            }
            Tool::PressKey if args.has("sequence") => {
                if args.has("key") || args.has("modifiers") {
                    return Err(invalid(
                        "press_key: give sequence alone, or key with optional modifiers.".into(),
                    ));
                }
                let sequence = args.string_array("sequence")?.expect("present");
                Self::KeySequence {
                    strokes: keyboard::key_sequence(&sequence)
                        .map_err(|error| invalid(format!("press_key: {error}")))?,
                }
            }
            Tool::PressKey => {
                let name = args.required_string("key")?;
                if name == "ime_action" {
                    if args.string_array("modifiers")?.is_some() {
                        return Err(invalid("press_key: ime_action takes no modifiers.".into()));
                    }
                    return Ok(Self::ImeAction);
                }
                let modifiers = args.string_array("modifiers")?.unwrap_or_default();
                Self::PressKey {
                    stroke: keyboard::named_stroke(&name, &modifiers)
                        .map_err(|error| invalid(format!("press_key: {error}")))?,
                    name,
                    modifiers: modifiers.iter().map(|m| m.to_lowercase()).collect(),
                }
            }
            Tool::PressButton => {
                let names: Vec<&'static str> = BUTTON_NAMES.iter().map(|(n, _)| *n).collect();
                let Some(name) = args.choice("button", &names)? else {
                    return Err(invalid("press_button: \"button\" is required.".into()));
                };
                let button = BUTTON_NAMES
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, b)| *b)
                    .expect("listed");
                let hold_ms = args
                    .int("hold_ms", 1, MAX_BUTTON_HOLD_MS as i64)?
                    .map(|v| v as u64);
                Self::PressButton {
                    button,
                    name,
                    hold_ms,
                }
            }
            Tool::RotateCrown => {
                let amount = args.required_number("amount")?;
                if amount == 0.0 || amount.abs() > MAX_CROWN_AMOUNT {
                    return Err(args.invalid(
                        "amount",
                        &format!("a number of crown units from -{MAX_CROWN_AMOUNT} to {MAX_CROWN_AMOUNT}, not 0"),
                    ));
                }
                Self::RotateCrown {
                    amount,
                    duration_ms: args
                        .int("duration_ms", 0, 5_000)?
                        .map(|v| v as u64)
                        .unwrap_or(DEFAULT_CROWN_DURATION_MS),
                }
            }
            Tool::SystemAction => {
                let mut names: Vec<&'static str> =
                    SystemAction::ALL.iter().map(|a| a.tool_name()).collect();
                names.push(super::emulator_events::TOUCH_FINGERPRINT);
                let Some(name) = args.choice("action", &names)? else {
                    return Err(args.required_error("action"));
                };
                match SystemAction::ALL
                    .into_iter()
                    .find(|a| a.tool_name() == name)
                {
                    Some(action) => Self::SystemAction { action },
                    None => Self::EmulatorEvents(super::emulator_events::Call::fingerprint(args)?),
                }
            }
            Tool::SetPickerValue => {
                let target = target()?;
                if matches!(target, TapTarget::Point(_)) {
                    return Err(invalid(
                        "set_picker_value: give a wheel selector or ref.".into(),
                    ));
                }
                let value = args.required_string("value")?;
                if value.trim().is_empty() {
                    return Err(args.invalid("value", "a non-blank wheel value"));
                }
                Self::SetPickerValue {
                    target,
                    value,
                    next: args
                        .choice("direction", &["next", "previous"])?
                        .map(|s| s == "next"),
                    max_steps: args
                        .int("max_steps", 1, 60)?
                        .unwrap_or(defaults::PICKER_STEPS) as u8,
                }
            }
            Tool::SetSlider => {
                let value = args.required_number("value")?;
                if !(0.0..=100.0).contains(&value) {
                    return Err(args.invalid("value", "a percentage from 0 to 100"));
                }
                let target = target()?;
                if matches!(target, TapTarget::Point(_)) {
                    return Err(invalid("set_slider: give a slider selector or ref.".into()));
                }
                Self::SetSlider { target, value }
            }
            Tool::AssertUi => Self::AssertUi {
                query: super::targeting::query(args, true, true)?
                    .ok_or_else(|| invalid("assert_ui: give an element selector.".into()))?,
                predicate: args
                    .choice("predicate", super::targeting::PREDICATES)?
                    .unwrap_or("visible")
                    .into(),
            },
            Tool::WaitFor => {
                let WaitCondition {
                    query,
                    timeout_ms,
                    gone,
                } = WaitCondition::parse(args, false)?;
                let interactive_only = args.bool("interactive_only")?.unwrap_or(false);
                let json = args.choice("format", &["text", "json"])? == Some("json");
                let return_ui = args.bool("return_ui")?.unwrap_or(false);
                if interactive_only && !return_ui {
                    return Err(invalid(
                        "wait_for: interactive_only requires return_ui.".into(),
                    ));
                }
                Self::WaitFor {
                    query,
                    timeout_ms,
                    gone,
                    screen: return_ui.then_some(ScreenRequest {
                        interactive_only,
                        json,
                    }),
                }
            }
            Tool::ListApps => Self::ListApps {
                include_system: args.bool("include_system")?.unwrap_or(false),
                running_only: args.bool("running_only")?.unwrap_or(false),
                json: args.choice("format", &["text", "json"])? == Some("json"),
            },
            Tool::LaunchApp => {
                let bundle_id = args.non_empty("bundle_id")?;
                let name = args
                    .non_empty("name")?
                    .map(|name| name.trim().to_owned())
                    .filter(|name| !name.is_empty());
                if bundle_id.is_none() && name.is_none() {
                    return Err(invalid(
                        "launch_app: give \"bundle_id\" or \"name\" of the app.".into(),
                    ));
                }
                if bundle_id.is_some() && name.is_some() {
                    return Err(invalid(
                        "launch_app: give \"bundle_id\" or \"name\", not both.".into(),
                    ));
                }
                let (arguments, android_extras) = launch_arguments(args)?;
                let terminate_running =
                    args.bool("terminate_running")?.unwrap_or(false) || !android_extras.is_empty();
                Self::LaunchApp {
                    bundle_id,
                    name,
                    environment: parse_environment(args)?,
                    arguments,
                    android_extras,
                    terminate_running,
                    overrides: parse_launch_overrides(args)?,
                    wait: args
                        .int("wait_seconds", 1, 120)?
                        .map(|seconds| Duration::from_secs(seconds as u64)),
                }
            }
            Tool::TerminateApp => Self::TerminateApp {
                bundle_id: args.required_string("bundle_id")?,
            },
            Tool::InstallApp => {
                let path = expand_tilde(&args.required_string("path")?, home);
                if !path.starts_with('/') {
                    return Err(invalid(
                        "install_app: \"path\" must be an absolute path on this Mac.".into(),
                    ));
                }
                Self::InstallApp { path }
            }
            Tool::UninstallApp => Self::UninstallApp {
                bundle_id: args.required_string("bundle_id")?,
            },
            Tool::ClearAppData => {
                let bundle_id = args.required_string("bundle_id")?;
                if !exact_app_id(&bundle_id) {
                    return Err(invalid(
                        "clear_app_data requires an exact bundle ID or package name.".into(),
                    ));
                }
                Self::ClearAppData { bundle_id }
            }
            Tool::OpenUrl => {
                let text = args.required_string("url")?;
                if !is_url_with_scheme(&text) {
                    return Err(invalid(format!(
                        "open_url: \"{text}\" is not a valid URL with a scheme."
                    )));
                }
                Self::OpenUrl { url: text }
            }
            Tool::GetForegroundApp => Self::GetForegroundApp,
            Tool::LookinStatus
            | Tool::LookinHierarchy
            | Tool::LookinViewAttributes
            | Tool::LookinViewImage
            | Tool::LookinFindViews
            | Tool::LookinModifyView => Self::Lookin(LookinCall::parse(tool, args)?),
            Tool::NetworkStart
            | Tool::NetworkStop
            | Tool::NetworkStatus
            | Tool::NetworkRequests
            | Tool::NetworkRequest
            | Tool::NetworkClear
            | Tool::NetworkExportHar
            | Tool::NetworkSetConditions => Self::Network(NetworkCall::parse(tool, args, home)?),
            Tool::GetDeviceSettings
            | Tool::SetDeviceSetting
            | Tool::SetLocation
            | Tool::ClearLocation
            | Tool::PlayRoute => Self::Settings(SettingsCall::parse(tool, args)?),
            Tool::SendPushNotification
            | Tool::SetAppPermission
            | Tool::SetStatusBar
            | Tool::ClearStatusBar
            | Tool::ResetKeychain => Self::AppActions(AppActionsCall::parse(tool, args)?),
            Tool::ListAppPermissions
            | Tool::SetCaDebug
            | Tool::SimulateMemoryWarning
            | Tool::AddMedia
            | Tool::PasteText
            | Tool::GetPasteboard
            | Tool::GetCameraFeed
            | Tool::ListCameras => {
                Self::SimulatorControls(super::simulator_controls::Call::parse(tool, args, home)?)
            }
            Tool::CopySelection | Tool::GetClipboard | Tool::SetClipboard => {
                Self::Clipboard(super::clipboard::Call::parse(tool, args)?)
            }
            Tool::SetCameraFeed => Self::Camera(CameraCall::parse(args, home)?),
            Tool::SimulateBiometric
            | Tool::SetRadio
            | Tool::SetTimeZone
            | Tool::ListContacts
            | Tool::ImportContacts
            | Tool::ClearContacts
            | Tool::ClearPhotos
            | Tool::ListNotifications
            | Tool::ClearNotifications
            | Tool::SimulateMedia
            | Tool::SplitView => Self::Utility(super::utilities::Call::parse(tool, args, home)?),
            Tool::IncomingCall | Tool::IncomingSms => {
                Self::EmulatorEvents(super::emulator_events::Call::parse(tool, args)?)
            }
            Tool::GetUserDefaults | Tool::SetUserDefault | Tool::DeleteUserDefault => {
                Self::UserDefaults(UserDefaultsCall::parse(tool, args)?)
            }
            Tool::SetDeviceLanguage => Self::Language(LanguageCall::parse(args)?),
            Tool::ListAppFiles | Tool::ReadAppFile | Tool::WriteAppFile => {
                Self::AppFiles(AppFilesCall::parse(tool, args, home)?)
            }
            Tool::BuildHistory => {
                Self::BuildHistory(super::build_history::parse(args, chrono::Local::now())?)
            }
            Tool::AccessibilityAudit => Self::Accessibility(super::accessibility::parse(args)?),
            Tool::GetAlert | Tool::HandleAlert => Self::Alert(super::alert::parse(tool, args)?),
            Tool::Rotate | Tool::GoBack | Tool::HideKeyboard | Tool::ToggleKeyboard => {
                Self::Navigation(NavigationCall::parse(tool, args)?)
            }
            Tool::CreateSimulator
            | Tool::RenameSimulator
            | Tool::CloneSimulator
            | Tool::EraseSimulator
            | Tool::DeleteSimulator
            | Tool::ListSimulatorModels
            | Tool::ListSimulatorRuntimes
            | Tool::DescribeSimulator
            | Tool::BuildSharedCache
            | Tool::WipeEmulatorData
            | Tool::EditEmulator
            | Tool::DuplicateEmulator => Self::Simulators(SimulatorsCall::parse(tool, args)?),
            Tool::ListEmulatorSnapshots
            | Tool::SaveEmulatorSnapshot
            | Tool::LoadEmulatorSnapshot
            | Tool::DeleteEmulatorSnapshot => {
                Self::Snapshots(super::snapshots::SnapshotsCall::parse(tool, args)?)
            }
            Tool::SelectDevice
            | Tool::StartMirroring
            | Tool::StopMirroring
            | Tool::ReconnectMirroring
            | Tool::RemoveDeviceFromList
            | Tool::UnpairDevice => Self::Window(WindowCall::parse(tool, args)?),
            Tool::GetTetherSettings | Tool::SetTetherSetting | Tool::ExportDiagnostics => {
                Self::Tether(TetherCall::parse(tool, args, home)?)
            }
            Tool::SetUpDeviceControl | Tool::RemoveDeviceControl => {
                Self::Control(super::device_control::ControlCall::parse(tool, args)?)
            }
            Tool::ManageBrowserClients => {
                Self::ManageBrowser(super::browser::parse_management(args)?)
            }
            Tool::StartBrowserPairing => Self::Browser(BrowserCall::parse(args)?),
            Tool::RequestReview
            | Tool::ListReviews
            | Tool::GetReview
            | Tool::ResolveNote
            | Tool::SaveReview => Self::Review(ReviewCall::parse(tool, args)?),
            Tool::ListWebviews
            | Tool::InspectWebviewElement
            | Tool::GetWebviewHtml
            | Tool::GetWebviewConsole
            | Tool::EvaluateWebviewJs
            | Tool::OpenWebInspector => Self::Web(super::webview::parse(tool, args)?),
            Tool::DownloadAppData => Self::DownloadAppData {
                bundle_id: args.required_string("bundle_id")?,
                destination: path_arg("destination")?,
            },
            Tool::BufferStart
            | Tool::BufferStop
            | Tool::BufferStatus
            | Tool::BufferList
            | Tool::BufferFrame
            | Tool::BufferDump => Self::Buffer(super::buffer::BufferCall::parse(tool, args, home)?),
            Tool::StartRecording => Self::StartRecording {
                path: path_arg("path")?,
                write_index: args.bool("write_index")?.unwrap_or(false),
            },
            Tool::StopRecording => Self::StopRecording,
            Tool::RecordingStatus => Self::RecordingStatus,
            Tool::ListCrashReports => Self::ListCrashReports {
                kind: match args.choice("kind", &["crash", "hang", "diagnostic", "all"])? {
                    Some("crash") => Some(ReportKind::Crash),
                    Some("hang") => Some(ReportKind::Hang),
                    Some("diagnostic") => Some(ReportKind::Diagnostic),
                    _ => None,
                },
                app: args.non_empty("app")?,
                limit: args.int("limit", 1, 200)?.unwrap_or(defaults::REPORT_LIMIT) as usize,
                json: args.choice("format", &["text", "json"])? == Some("json"),
                wait_seconds: args
                    .int("wait_seconds", 0, MAX_REPORT_WAIT_SECONDS as i64)?
                    .unwrap_or(0) as u64,
            },
            Tool::ReadCrashReport => Self::ReadCrashReport {
                report: ReportChoice::parse(args)?,
                raw: args.bool("raw")?.unwrap_or(false),
                json: args.choice("format", &["text", "json"])? == Some("json"),
            },
            Tool::ReadLogs => {
                let names: Vec<&'static str> = LogLevel::ALL.iter().map(|l| l.as_str()).collect();
                let level = args
                    .choice("level", &names)?
                    .and_then(|n| LogLevel::ALL.into_iter().find(|l| l.as_str() == n));
                Self::ReadLogs {
                    filter: LogFilter {
                        process: args.non_empty("process")?,
                        subsystem: args.non_empty("subsystem")?,
                        message_contains: args.non_empty("text")?,
                        minimum_level: level.unwrap_or(defaults::LOG_LEVEL),
                    },
                    last_seconds: args
                        .int("last_seconds", 1, 86_400)?
                        .unwrap_or(defaults::LOG_SECONDS) as u64,
                    limit: args.int("limit", 1, 1000)?.unwrap_or(defaults::LOG_LINES) as u32,
                    json: args.choice("format", &["text", "json"])? == Some("json"),
                }
            }
            Tool::ListSchemes => Self::ListSchemes {
                project: path_arg("project")?.ok_or_else(|| args.required_error("project"))?,
            },
            Tool::BuildAndRun => Self::BuildAndRun {
                project: path_arg("project")?.ok_or_else(|| args.required_error("project"))?,
                scheme: args.non_empty("scheme")?,
                configuration: args
                    .non_empty("configuration")?
                    .unwrap_or_else(|| "Debug".into()),
            },
            Tool::RequestUser => Self::RequestUser {
                message: args.required_string("message")?,
                reason: match args
                    .choice("reason", &["authentication", "device_locked", "other"])?
                {
                    Some("authentication") => HandoffReason::Authentication,
                    Some("device_locked") => HandoffReason::DeviceLocked,
                    _ => HandoffReason::AgentRequest,
                },
            },
            Tool::UnlockDevice => Self::Unlock(super::unlock::UnlockCall::parse(args)?),
            Tool::Batch => {
                let return_ui = args.bool("return_ui")?.unwrap_or(false);
                let Some(items) = args.object_array("steps")? else {
                    return Err(args.required_error("steps"));
                };
                if items.is_empty() || items.len() > 200 {
                    return Err(args.invalid("steps", "an array of 1 to 200 steps"));
                }
                let mut steps = Vec::new();
                for (index, item) in items.iter().enumerate() {
                    let number = index + 1;
                    let object = item.as_object().expect("checked by object_array");
                    let step = Args::new("batch", object);
                    let step_error =
                        |message: String| invalid(format!("batch: step {number}: {message}"));
                    let tool_name = step
                        .required_string("tool")
                        .map_err(|_| step_error(format!("\"tool\" is required. {STEP_SHAPE}")))?;
                    let Some(step_tool) = Tool::from_name(&tool_name) else {
                        return Err(step_error(format!("unknown tool \"{tool_name}\".")));
                    };
                    if matches!(
                        step_tool,
                        Tool::Batch
                            | Tool::RunSteps
                            | Tool::RunOnDevices
                            | Tool::RunGoal
                            | Tool::RequestUser
                            | Tool::UnlockDevice
                            | Tool::RequestReview
                            | Tool::WatchFrame
                            | Tool::CreateSimulator
                            | Tool::RenameSimulator
                            | Tool::CloneSimulator
                            | Tool::EraseSimulator
                            | Tool::DeleteSimulator
                            | Tool::ListSimulatorModels
                            | Tool::BuildSharedCache
                            | Tool::WipeEmulatorData
                            | Tool::EraseDevice
                            | Tool::ClearAppData
                            | Tool::EditEmulator
                            | Tool::DuplicateEmulator
                            | Tool::LoadEmulatorSnapshot
                            | Tool::DeleteEmulatorSnapshot
                            | Tool::GetTetherSettings
                            | Tool::SetTetherSetting
                            | Tool::ExportDiagnostics
                            | Tool::SetUpDeviceControl
                            | Tool::RemoveDeviceControl
                            | Tool::StartBrowserPairing
                            | Tool::ManageBrowserClients
                    ) {
                        return Err(step_error(format!(
                            "{tool_name} cannot run inside a batch."
                        )));
                    }
                    let mut arguments = match step.value("arguments") {
                        None => Map::new(),
                        Some(Value::Object(map)) => map.clone(),
                        Some(_) => {
                            return Err(step_error("\"arguments\" must be an object.".into()));
                        }
                    };
                    // A step may also carry the tool's arguments beside its name.
                    let schema = step_tool.input_schema();
                    for (key, value) in object {
                        if STEP_KEYS.contains(&key.as_str()) {
                            continue;
                        }
                        if schema["properties"].get(key).is_none() {
                            return Err(step_error(format!("unknown key {key:?}. {STEP_SHAPE}")));
                        }
                        if arguments.insert(key.clone(), value.clone()).is_some() {
                            return Err(step_error(format!("give {key:?} only once.")));
                        }
                    }
                    if arguments.contains_key("device") {
                        return Err(step_error(
                            "give device once, for the whole batch, not in a step.".into(),
                        ));
                    }
                    if let Some(condition) = step.value("wait_for")
                        && arguments
                            .insert("wait_for".into(), condition.clone())
                            .is_some()
                    {
                        return Err(step_error("give wait_for only once.".into()));
                    }
                    if arguments.contains_key("wait_for") && !step_tool.supports_observation() {
                        return Err(step_error(format!(
                            "{tool_name} does not support wait_for."
                        )));
                    }
                    let when = step_condition(&step, "when")
                        .map_err(|e| step_error(e.to_string()))?
                        .map(|(condition, _)| condition);
                    let repeat_until = step_condition(&step, "repeat_until")
                        .map_err(|e| step_error(e.to_string()))?
                        .map(|(condition, max_times)| RepeatUntil {
                            condition,
                            max_times: max_times.expect("parsed for repeat_until"),
                        });
                    if repeat_until.is_some() {
                        if !step_tool.supports_observation() {
                            return Err(step_error(format!(
                                "{tool_name} cannot repeat: repeat_until works with the actions that support wait_for."
                            )));
                        }
                        if ["wait_for", "return_ui", "return_diff"]
                            .iter()
                            .any(|key| arguments.contains_key(*key))
                        {
                            return Err(step_error(
                                "give repeat_until without wait_for, return_ui or return_diff: it reads the screen after every run itself.".into(),
                            ));
                        }
                    }
                    if return_ui && index + 1 == items.len() {
                        if !step_tool.supports_observation() {
                            return Err(step_error(format!(
                                "{tool_name} does not support return_ui."
                            )));
                        }
                        let last = Args::new(&tool_name, &arguments);
                        if last.bool("return_ui")? == Some(false) {
                            return Err(step_error(
                                "the final action has return_ui false, but the batch returns its screen. Remove return_ui from the final action, or from the batch.".into(),
                            ));
                        }
                        arguments.insert("return_ui".into(), Value::Bool(true));
                    }
                    let mut parsed = ParsedCall::parse(step_tool, &arguments, home)
                        .map_err(|e| step_error(e.to_string()))?;
                    let ui = ScreenRequest {
                        interactive_only: parsed
                            .observation
                            .as_ref()
                            .is_some_and(|o| o.interactive_only),
                        json: parsed.observation.as_ref().is_some_and(|o| o.json),
                    };
                    if repeat_until.is_some() {
                        // Each run is judged by the batch on its own reads, and the screen it
                        // returns for return_ui is the read that met the condition.
                        parsed.observation = None;
                    }
                    let include_image = step
                        .bool("include_image")
                        .map_err(|e| step_error(e.to_string()))?;
                    steps.push(BatchStep {
                        parsed,
                        include_image: include_image.unwrap_or(index + 1 == items.len()),
                        when,
                        repeat_until,
                        ui,
                    });
                }
                if return_ui && let Some(ui) = steps.last().map(|s| s.ui) {
                    // A wait that runs out in the middle of the batch stops it, and the agent
                    // gets the screen it was left at, as the final action's return_ui would.
                    for step in &mut steps {
                        if let Some(o) = step.parsed.observation.as_deref_mut()
                            && o.wait.is_some()
                            && !o.snapshot
                            && !o.diff
                        {
                            o.screen_on_timeout = Some(ui);
                        }
                    }
                }
                Self::Batch { steps, return_ui }
            }
            Tool::RunSteps => {
                let Some(text) = args.string("commands")? else {
                    return Err(args.required_error("commands"));
                };
                let lines = step_lines("run_steps", &text)?;
                Self::RunSteps { lines }
            }
            Tool::RunOnDevices => Self::RunOnDevices {
                runs: device_runs(args)?,
            },
            Tool::RunGoal => {
                let Some(goal) = args.non_empty("goal")? else {
                    return Err(args.required_error("goal"));
                };
                let app = args.non_empty("app")?;
                let most = crate::goal::MOST_STEPS as i64;
                let max_steps = args
                    .int("max_steps", 1, most)?
                    .map_or(crate::goal::DEFAULT_STEPS, |steps| steps as usize);
                // The file holds whatever the commands typed: a name of its own keeps it from
                // replacing a file meant for something else.
                let save = path_arg("save")?;
                if save
                    .as_ref()
                    .is_some_and(|path| path.extension().and_then(|e| e.to_str()) != Some("steps"))
                {
                    return Err(invalid("run_goal: \"save\" must end in .steps.".into()));
                }
                Self::RunGoal {
                    goal,
                    app,
                    max_steps,
                    save,
                }
            }
        })
    }

    /// Whether the call puts a finger on the screen, usually after reading the screen to find the
    /// place. See [`DeviceSession::prepare_for_input`](crate::device::DeviceSession).
    pub fn lands_a_touch(&self) -> bool {
        matches!(
            self,
            Self::Tap { .. }
                | Self::DoubleTap { .. }
                | Self::LongPress { .. }
                | Self::Swipe { .. }
                | Self::DragElements { .. }
                | Self::Drag { .. }
                | Self::Pinch { .. }
                | Self::Gesture(_)
                | Self::Scroll { .. }
                | Self::SetPickerValue { .. }
                | Self::SetSlider { .. }
                | Self::Fill { .. }
                | Self::Alert(AlertCall::Handle { .. })
                | Self::Navigation(NavigationCall::GoBack)
        )
    }

    /// Whether the call's arguments are text the person might have typed (a password, a code):
    /// the activity list shows no failure details for it. See `ToolSession::finish_failure`.
    pub fn carries_typed_text(&self) -> bool {
        match self {
            Self::TypeText { .. } | Self::Fill { .. } | Self::KeySequence { .. } => true,
            Self::RunSteps { lines } => types_text(lines),
            Self::RunOnDevices { runs } => runs.iter().any(|run| types_text(&run.lines)),
            // A goal names the accounts and values the model types.
            Self::RunGoal { .. } => true,
            Self::UserDefaults(call) => call.carries_secret(),
            Self::Clipboard(super::clipboard::Call::Set { .. }) => true,
            _ => false,
        }
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        let abbreviated = |text: &str| format::quoted(text, 40);
        match self {
            Self::ListDevices { booted_only, .. } => {
                if *booted_only {
                    "List booted devices".into()
                } else {
                    "List devices".into()
                }
            }
            Self::BootDevice { cold: false } => "Boot device".into(),
            Self::BootDevice { cold: true } => "Cold boot device".into(),
            Self::ShutdownDevice => "Shut down device".into(),
            Self::RestartDevice { slim: None } => "Restart device".into(),
            Self::RestartDevice { slim: Some(true) } => "Restart as a slim simulator".into(),
            Self::RestartDevice { slim: Some(false) } => "Restart as a full simulator".into(),
            Self::EraseDevice => "Erase device".into(),
            Self::ReleaseDevice => "Release device".into(),
            Self::Screenshot { .. } => "Take screenshot".into(),
            Self::SaveScreenshot { .. } => "Save screenshot".into(),
            Self::WatchFrame(_) => super::watch::RUNNING_SUMMARY.into(),
            Self::DescribeUi { .. } => "Read UI tree".into(),
            Self::Settle(_) => "Wait for the screen to settle".into(),
            Self::Tap { target, .. } => match target {
                TapRequest::Direct(t) => format!("Tap {}", t.describe()),
                TapRequest::Checked {
                    reference,
                    expected,
                } => format!("Tap {reference} if checked is {expected}"),
                TapRequest::Intent(_) => "Choose a control to tap".into(),
            },
            Self::DoubleTap { target, .. } => format!("Double tap {}", target.describe()),
            Self::LongPress { target, .. } => format!("Long press {}", target.describe()),
            Self::Swipe { motion, .. } => format!("Swipe {}", motion.describe()),
            Self::AssertUi { query, predicate } => format!("Assert {} {predicate}", query.short()),
            Self::SetPickerValue { target, .. } => format!("Set picker {}", target.describe()),
            Self::SetSlider { target, value } => format!("Set {} to {value}%", target.describe()),
            Self::DragElements { from, to, .. } => {
                format!("Drag {} to {}", from.describe(), to.describe())
            }
            Self::Drag { motion, .. } => format!("Drag {}", motion.describe()),
            Self::Pinch { scale, .. } => format!("Pinch ×{}", format::number(*scale)),
            Self::Gesture(call) => call.summary(),
            Self::FoldTimeline(call) => call.summary(),
            Self::Scroll { direction, .. } => format!("Scroll {}", direction.as_str()),
            // Only how much, never what: the text may be a password, and the list is on screen.
            Self::TypeText {
                text,
                submit,
                clear,
                ..
            } => {
                let count = text.chars().count();
                format!(
                    "{} {count} character{}{}",
                    if *clear { "Clear and type" } else { "Type" },
                    if count == 1 { "" } else { "s" },
                    if *submit { " and submit" } else { "" }
                )
            }
            Self::Fill { fields, .. } => {
                if fields.len() == 1 {
                    "Fill 1 field".into()
                } else {
                    format!("Fill {} fields", fields.len())
                }
            }
            Self::ImeAction => "Press keyboard action".into(),
            Self::KeySequence { strokes } => match strokes.len() {
                1 => "Press 1 key".into(),
                count => format!("Press a sequence of {count} keys"),
            },
            // A single character with at most Shift is typing, one key at a time.
            Self::PressKey {
                name, modifiers, ..
            } if name.chars().count() == 1 && modifiers.iter().all(|m| m == "shift") => {
                "Press a character key".into()
            }
            Self::PressKey {
                name, modifiers, ..
            } => {
                let mut keys = modifiers.clone();
                keys.push(name.clone());
                format!("Press {}", keys.join("+"))
            }
            Self::PressButton {
                name,
                hold_ms: None,
                ..
            } => format!("Press {} button", name.replace('_', " ")),
            Self::PressButton {
                name,
                hold_ms: Some(hold_ms),
                ..
            } => format!("Hold {} button for {hold_ms} ms", name.replace('_', " ")),
            Self::RotateCrown { amount, .. } => format!("Turn the Digital Crown by {amount}"),
            Self::SystemAction { action } => match action {
                SystemAction::Shake => "Shake device".into(),
                SystemAction::ToggleMute => "Toggle ring/silent".into(),
                other => format!("Open {}", other.display_name()),
            },
            Self::WaitFor { query, gone, .. } => {
                format!(
                    "Wait for {}{}",
                    query.short(),
                    if *gone { " to disappear" } else { "" }
                )
            }
            Self::ListApps { .. } => "List apps".into(),
            Self::LaunchApp {
                bundle_id, name, ..
            } => format!(
                "Launch {}",
                bundle_id.as_deref().or(name.as_deref()).unwrap_or("app")
            ),
            Self::TerminateApp { bundle_id } => format!("Terminate {bundle_id}"),
            Self::InstallApp { path } => format!("Install {}", last_component(path)),
            Self::UninstallApp { bundle_id } => format!("Uninstall {bundle_id}"),
            Self::ClearAppData { bundle_id } => format!("Clear data for {bundle_id}"),
            Self::OpenUrl { url } => format!("Open {url}"),
            Self::GetForegroundApp => "Read foreground app".into(),
            Self::DownloadAppData { bundle_id, .. } => format!("Download data of {bundle_id}"),
            Self::StartRecording { .. } => "Start recording".into(),
            Self::StopRecording => "Stop recording".into(),
            Self::RecordingStatus => "Recording status".into(),
            Self::ListCrashReports { .. } => "List crash reports".into(),
            Self::ReadCrashReport {
                report: ReportChoice::Id(id),
                ..
            } => format!("Read crash report {id}"),
            Self::ReadCrashReport { .. } => "Read the newest crash report".into(),
            Self::ReadLogs { .. } => "Read logs".into(),
            Self::Lookin(call) => call.summary(),
            Self::Network(call) => call.summary(),
            Self::Buffer(call) => call.tool.title().into(),
            Self::Settings(call) => call.summary(),
            Self::AppActions(call) => call.summary(),
            Self::Camera(call) => call.summary(),
            Self::SimulatorControls(call) => call.summary().into(),
            Self::Clipboard(call) => call.summary().into(),
            Self::Utility(call) => call.summary(),
            Self::EmulatorEvents(call) => call.summary(),
            Self::UserDefaults(call) => call.summary(),
            Self::Language(call) => call.summary(),
            Self::AppFiles(call) => call.summary(),
            Self::BuildHistory(call) => super::build_history::summary(call),
            Self::Accessibility(call) => super::accessibility::summary(call),
            Self::Alert(call) => super::alert::summary(call),
            Self::Navigation(call) => call.summary(),
            Self::Simulators(call) => call.summary(),
            Self::Snapshots(call) => call.summary(),
            Self::Window(call) => call.summary(),
            Self::Tether(call) => call.summary(),
            Self::Control(call) => call.summary(),
            Self::Browser(call) => call.summary(),
            Self::ManageBrowser(action) => action.summary(),
            Self::Review(call) => call.summary(),
            Self::Web(call) => super::webview::summary(call),
            Self::ListSchemes { project } => format!(
                "List schemes of {}",
                last_component(&project.to_string_lossy())
            ),
            Self::BuildAndRun {
                project, scheme, ..
            } => {
                format!(
                    "Build and run {}",
                    scheme
                        .clone()
                        .unwrap_or_else(|| last_component(&project.to_string_lossy()))
                )
            }
            Self::RequestUser { message, .. } => format!("Ask the user: {}", abbreviated(message)),
            Self::Unlock(call) => call.summary().into(),
            Self::Batch { steps, .. } => {
                if steps.len() == 1 {
                    "Batch of 1 step".into()
                } else {
                    format!("Batch of {} steps", steps.len())
                }
            }
            Self::RunSteps { lines } => {
                if lines.len() == 1 {
                    "Run 1 command".into()
                } else {
                    format!("Run {} commands", lines.len())
                }
            }
            Self::RunOnDevices { runs } => format!("Run commands on {} devices", runs.len()),
            // Not the goal itself: it may hold a password.
            Self::RunGoal { app: Some(app), .. } => format!("Run a goal in {app}"),
            Self::RunGoal { app: None, .. } => "Run a goal".into(),
        }
    }
}

pub fn last_component(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    trimmed
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_owned()
}

/// Roughly what Foundation's `URL(string:)` accepts, with a scheme: no spaces, and a scheme of
/// a letter followed by letters, digits, `+`, `-` or `.`.
fn is_url_with_scheme(text: &str) -> bool {
    if text.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((scheme, _)) = text.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(tool: &str, args: Value) -> Result<ParsedCall, String> {
        ParsedCall::parse(
            Tool::from_name(tool).unwrap(),
            args.as_object().unwrap(),
            Path::new("/Users/test"),
        )
        .map_err(|e| e.to_string())
    }

    #[test]
    fn an_argument_spelled_like_one_of_the_tools_is_refused_and_others_are_ignored() {
        assert_eq!(
            parse("launch_app", json!({"bundleID": "com.example.Notes"})).unwrap_err(),
            "launch_app: unknown argument \"bundleID\"; the argument is \"bundle_id\". Nothing was done."
        );
        assert_eq!(
            parse("list_apps", json!({"device-id": "A"})).unwrap_err(),
            "list_apps: unknown argument \"device-id\"; the argument is \"device\". Nothing was done."
        );
        assert_eq!(
            parse("tap", json!({"udid": "A", "x": 1, "y": 1})).unwrap_err(),
            "tap: unknown argument \"udid\"; the argument is \"device\". Nothing was done."
        );
        let step = parse(
            "batch",
            json!({"steps": [{"tool": "tap", "arguments": {"x": 1, "y": 1, "Return_UI": true}}]}),
        )
        .unwrap_err();
        assert!(step.contains("unknown argument \"Return_UI\""), "{step}");
        assert_eq!(
            parse("tap", json!({"id": "sign_in"})).unwrap_err(),
            "tap: unknown argument \"id\"; the argument is \"identifier\". Nothing was done."
        );
        assert!(parse("tap", json!({"x": 1, "y": 1, "why": "test"})).is_ok());
        // A tool without a device argument does not refuse one it would not have used.
        assert!(parse("list_devices", json!({"device_id": "A"})).is_ok());
        // Every documented argument of every tool is its own spelling.
        for tool in Tool::ALL {
            let schema = tool.input_schema();
            let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
                continue;
            };
            assert!(
                misspelled_argument(tool, properties).is_ok(),
                "{}",
                tool.name()
            );
        }
    }

    #[test]
    fn a_batch_step_may_hold_its_arguments_beside_the_tool_and_errors_show_the_shape() {
        let calls = |steps: Value| match parse("batch", json!({"steps": steps})).unwrap().call {
            ToolCall::Batch { steps, .. } => steps,
            other => panic!("{other:?}"),
        };
        let wait = json!({"identifier": "next"});
        assert_eq!(
            calls(json!([{"tool": "tap", "identifier": "go", "wait_for": wait}])),
            calls(json!([{"tool": "tap", "arguments": {"identifier": "go"}, "wait_for": wait}]))
        );
        let error = |step: Value| parse("batch", json!({"steps": [step]})).unwrap_err();
        assert_eq!(
            error(json!({"action": "tap", "identifier": "go"})),
            "batch: step 1: \"tool\" is required. A step looks like {\"tool\": \"tap\", \"arguments\": {\"ref\": \"@e2\"}}."
        );
        assert_eq!(
            error(json!({"tool": "tap", "args": {"identifier": "go"}})),
            "batch: step 1: unknown key \"args\". A step looks like {\"tool\": \"tap\", \"arguments\": {\"ref\": \"@e2\"}}."
        );
        assert_eq!(
            calls(json!([{"tool": "tap", "arguments": {"ref": "@e2"}, "return_ui": true}])),
            calls(json!([{"tool": "tap", "arguments": {"ref": "@e2", "return_ui": true}}]))
        );
        assert_eq!(
            error(json!({"tool": "tap", "arguments": {"ref": "@e2"}, "ref": "@e3"})),
            "batch: step 1: give \"ref\" only once."
        );
        // The rules for arguments hold wherever they are written.
        assert!(
            error(json!({"tool": "tap", "ref": "@e2", "device": "A"})).contains("give device once")
        );
        assert!(error(json!({"tool": "erase_device"})).contains("cannot run inside a batch"));
    }

    #[test]
    fn typing_at_a_target_is_refused_instead_of_typing_wherever_the_keyboard_is() {
        for target in ["label", "identifier", "ref"] {
            let error = parse("type_text", json!({"text": "a", target: "@e2"})).unwrap_err();
            assert!(error.contains("Use fill"), "{error}");
            assert!(error.ends_with("Nothing was typed."), "{error}");
        }
        assert!(parse("type_text", json!({"text": "a"})).is_ok());
        assert_eq!(
            parse("fill", json!({"ref": "@e2", "text": "a"})).unwrap_err(),
            "fill: \"fields\" is required, such as [{\"ref\": \"@e2\", \"text\": \"…\"}]."
        );
    }

    #[test]
    fn named_launch_arguments_preserve_types_and_do_not_change_plain_arguments() {
        let parsed = parse("launch_app",json!({"bundle_id":"com.example.Notes","arguments":{
            "a":["en","a,b","quoted \"word\""],"b":true,"c":2147483647,"d":-2147483649_i64,"e":"001","f":"Bob's desk"
        }})).unwrap();
        let ToolCall::LaunchApp {
            arguments,
            android_extras,
            terminate_running,
            ..
        } = parsed.call
        else {
            panic!()
        };
        assert!(terminate_running);
        assert_eq!(
            arguments,
            [
                "-a",
                r#"(en,"a,b","quoted \"word\"")"#,
                "-b",
                "true",
                "-c",
                "2147483647",
                "-d",
                "-2147483649",
                "-e",
                "001",
                "-f",
                "Bob's desk"
            ]
        );
        assert_eq!(
            android_extras,
            [
                "--esa",
                "a",
                r#"en,a\,b,quoted "word""#,
                "--ez",
                "b",
                "true",
                "--ei",
                "c",
                "2147483647",
                "--el",
                "d",
                "-2147483649",
                "--es",
                "e",
                "001",
                "--es",
                "f",
                "Bob's desk"
            ]
        );
        let parsed = parse(
            "launch_app",
            json!({"bundle_id":"com.example.Notes","arguments":["-debug","false"]}),
        )
        .unwrap();
        let ToolCall::LaunchApp {
            arguments,
            android_extras,
            terminate_running,
            ..
        } = parsed.call
        else {
            panic!()
        };
        assert_eq!(arguments, ["-debug", "false"]);
        assert!(android_extras.is_empty());
        assert!(!terminate_running);
    }

    #[test]
    fn malformed_named_launch_arguments_are_rejected_without_values_in_errors() {
        for arguments in [
            json!({"-bad":"sentinel"}),
            json!({"":"sentinel"}),
            json!({"bad key":1}),
            json!({"key":1.2}),
            json!({"key":null}),
            json!({"key":u64::MAX}),
            json!({"key":["sentinel",2]}),
            json!({"key":[]}),
            json!({"key":"sentinel\0"}),
            json!({"key":"x".repeat(65536)}),
        ] {
            let error = parse(
                "launch_app",
                json!({"bundle_id":"com.example.Notes","arguments":arguments}),
            )
            .unwrap_err();
            assert!(!error.contains("sentinel"));
        }
    }

    #[test]
    fn targets_need_exactly_one_kind() {
        assert_eq!(
            parse("tap", json!({"x": 1, "y": 2})).unwrap().call,
            ToolCall::Tap {
                target: TapRequest::Direct(TapTarget::Point(Point::new(1.0, 2.0))),
                settle: None,
            }
        );
        assert_eq!(
            parse("tap", json!({"x": 1, "label": "a"})).unwrap_err(),
            "tap: x and label each name a target, and they may point at different places, so nothing was sent. Give one: remove x, or remove label."
        );
        assert_eq!(
            parse("tap", json!({})).unwrap_err(),
            "tap: give coordinates (x and y), a selector (label, identifier, role or state), or a ref."
        );
        assert_eq!(
            parse("tap", json!({"x": 1})).unwrap_err(),
            "tap: x and y must be given together."
        );
        assert_eq!(
            parse("tap", json!({"device": " A ", "label": "OK"}))
                .unwrap()
                .device
                .as_deref(),
            Some("A")
        );
    }

    #[test]
    fn swipe_takes_a_line_or_a_path() {
        let line = parse(
            "swipe",
            json!({"from_x": 1, "from_y": 2, "to_x": 3, "to_y": 4}),
        )
        .unwrap();
        assert_eq!(
            line.call,
            ToolCall::Swipe {
                motion: Motion::Line(Point::new(1.0, 2.0), Point::new(3.0, 4.0)),
                duration_ms: 300
            }
        );
        assert_eq!(
            parse("swipe", json!({"from_x": 1})).unwrap_err(),
            "swipe: \"from_y\" is required."
        );
        let path = parse(
            "drag",
            json!({"path": [{"x": 1, "y": 2}, {"x": 3, "y": 4}, {"x": 5, "y": 6}], "hold_ms": 0}),
        )
        .unwrap();
        assert!(
            matches!(path.call, ToolCall::Drag { motion: Motion::Path(ref p), hold_ms: 0, duration_ms: 500 } if p.len() == 3)
        );
        assert!(parse("swipe", json!({"path": [{"x": 1, "y": 2}]})).is_err());
        assert_eq!(
            parse(
                "swipe",
                json!({"path": [{"x": 1, "y": 2}, {"x": 1, "y": 3}], "to_x": 4})
            )
            .unwrap_err(),
            "swipe: give either path or from_x, from_y, to_x and to_y, not both."
        );
    }

    #[test]
    fn original_validation_messages() {
        assert_eq!(
            parse("scroll", json!({})).unwrap_err(),
            "scroll: \"direction\" is required."
        );
        assert_eq!(
            parse("scroll", json!({"direction": "down", "distance": 2})).unwrap_err(),
            "scroll: \"distance\" must be greater than 0 and at most 1."
        );
        assert_eq!(
            parse("type_text", json!({})).unwrap_err(),
            "type_text: \"text\" is required."
        );
        assert!(parse("type_text", json!({"text": ""})).is_ok());
        assert!(matches!(
            parse("type_text", json!({"text": "a"})).unwrap().call,
            ToolCall::TypeText { clear: false, .. }
        ));
        assert!(matches!(
            parse("type_text", json!({"text": "a", "clear": true}))
                .unwrap()
                .call,
            ToolCall::TypeText { clear: true, .. }
        ));
        assert_eq!(
            parse("press_key", json!({"key": "banana"})).unwrap_err(),
            "press_key: unknown key \"banana\". Use one of backspace, delete, down, end, enter, esc, escape, forwarddelete, home, left, pagedown, pageup, return, right, space, tab, up or a single character."
        );
        assert_eq!(
            parse("press_key", json!({"key": "a", "modifiers": ["hyper"]})).unwrap_err(),
            "press_key: unknown modifier \"hyper\". Use shift, control, option or command."
        );
        assert_eq!(
            parse("press_button", json!({})).unwrap_err(),
            "press_button: \"button\" is required."
        );
        assert_eq!(
            parse("install_app", json!({"path": "relative/x.app"})).unwrap_err(),
            "install_app: \"path\" must be an absolute path on this Mac."
        );
        assert_eq!(
            parse("install_app", json!({"path": "~/x.app"}))
                .unwrap()
                .call,
            ToolCall::InstallApp {
                path: "/Users/test/x.app".into()
            }
        );
        assert_eq!(
            parse("open_url", json!({"url": "not a url"})).unwrap_err(),
            "open_url: \"not a url\" is not a valid URL with a scheme."
        );
        assert!(parse("open_url", json!({"url": "myapp://open?x=1"})).is_ok());
        assert_eq!(
            parse("boot_device", json!({})).unwrap_err(),
            "boot_device: \"device\" is required."
        );
        assert_eq!(
            parse("long_press", json!({"x": 1, "y": 1, "duration_ms": 0})).unwrap_err(),
            "long_press: \"duration_ms\" must be a whole number from 1 to 60000."
        );
    }

    #[test]
    fn fill_and_batch() {
        let fill = parse("fill", json!({"fields": [{"label": "Email", "text": "a@b.c"}, {"identifier": "pw", "text": "x", "clear": false}], "submit": true})).unwrap();
        let ToolCall::Fill {
            fields,
            submit: true,
        } = fill.call
        else {
            panic!()
        };
        assert_eq!(
            fields[1],
            FillField {
                target: TapTarget::Element(ElementQuery::Identifier("pw".into())),
                text: "x".into(),
                clear: false
            }
        );
        let ToolCall::Fill { fields, .. } =
            parse("fill", json!({"fields": [{"ref": "@e12", "text": "a"}]}))
                .unwrap()
                .call
        else {
            panic!()
        };
        assert_eq!(fields[0].target, TapTarget::Ref("@e12".into()));
        for field in [
            json!({"label": "a", "identifier": "b", "text": "x"}),
            json!({"label": "a", "ref": "@e2", "text": "x"}),
            json!({"identifier": "b", "ref": "@e2", "text": "x"}),
            json!({"text": "x"}),
        ] {
            assert_eq!(
                parse("fill", json!({"fields": [field]})).unwrap_err(),
                "fill: field 1 needs exactly one of label, identifier or ref."
            );
        }
        assert_eq!(
            parse("fill", json!({"fields": [{"id": "email", "text": "x"}]})).unwrap_err(),
            "fill: field 1 has \"id\"; the key is \"identifier\". Nothing was done."
        );
        assert_eq!(
            parse("fill", json!({"fields": [{"ref": "e2", "text": "x"}]})).unwrap_err(),
            "fill: field 1 has ref \"e2\"; a ref looks like @e2, from describe_ui with refs=true."
        );
        assert_eq!(
            parse("fill", json!({"fields": [{"label": "a"}]})).unwrap_err(),
            "fill: field 1 needs \"text\"."
        );

        let batch = parse(
            "batch",
            json!({"device": "X", "steps": [
                {"tool": "tap", "arguments": {"x": 1, "y": 2}},
                {"tool": "screenshot"},
            ]}),
        )
        .unwrap();
        let ToolCall::Batch { steps, .. } = batch.call else {
            panic!()
        };
        assert_eq!(
            (steps[0].include_image, steps[1].include_image),
            (false, true)
        );
        assert_eq!(
            parse("batch", json!({"steps": [{"tool": "tap", "arguments": {"x": 1, "y": 2}}, {"tool": "tap", "arguments": {"x": 1}}]})).unwrap_err(),
            "batch: step 2: tap: x and y must be given together."
        );
    }

    #[test]
    fn new_tool_arguments() {
        assert_eq!(
            parse("pinch", json!({"scale": 20})).unwrap_err(),
            "pinch: \"scale\" must be from 0.1 to 10."
        );
        assert_eq!(
            parse("save_screenshot", json!({"path": "/tmp/x.gif"})).unwrap_err(),
            "save_screenshot: \"path\" must end in .png, .jpg or .jpeg, or be a folder."
        );
        for save in [
            "/Users/someone/flows/pay.txt",
            "/Users/someone/flows/pay",
            "/Users/someone/.ssh/config",
        ] {
            assert_eq!(
                parse("run_goal", json!({"goal": "Pay", "save": save})).unwrap_err(),
                "run_goal: \"save\" must end in .steps."
            );
        }
        assert!(matches!(
            parse(
                "run_goal",
                json!({"goal": "Pay", "save": "/Users/someone/flows/pay.steps"})
            )
            .unwrap()
            .call,
            ToolCall::RunGoal { save: Some(_), .. }
        ));
        assert_eq!(
            parse("system_action", json!({"action": "Control_Center"}))
                .unwrap()
                .call,
            ToolCall::SystemAction {
                action: SystemAction::ControlCenter
            }
        );
        let logs = parse(
            "read_logs",
            json!({"level": "error", "process": "NotesDemo"}),
        )
        .unwrap();
        let ToolCall::ReadLogs {
            filter,
            last_seconds: 300,
            limit: 100,
            json: false,
        } = logs.call
        else {
            panic!()
        };
        assert_eq!(filter.minimum_level, LogLevel::Error);
        assert!(
            !parse("request_user", json!({"message": "Unlock"}))
                .unwrap()
                .needs_device()
        );
        assert!(
            parse("request_user", json!({"message": "Unlock", "device": "A"}))
                .unwrap()
                .needs_device()
        );
    }
}
