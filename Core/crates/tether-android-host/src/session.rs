//! The device session of one emulator the worker runs: every tool Tether has for an Android
//! emulator, over the worker's own adb server, the emulator's gRPC port and its console. The
//! commands, limits and sentences follow the Swift `AndroidSession`; where this one does less,
//! it says "This device does not support …" as every other device does.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use async_trait::async_trait;
use image::{DynamicImage, ImageFormat as Codec, imageops::FilterType};
use tether_core::app_actions::{PermissionChange, PrivacyService, StatusBarOverride};
use tether_core::device::DeviceSession;
use tether_core::locale::{DeviceLocale, LocaleChange};
use tether_core::model::{
    AppInfo, AppLaunchOptions, Capabilities, DeviceDescriptor, DeviceError, DeviceResult,
    DeviceUtility, DiagnosticReport, DisplayInfo, EmulatorEvent, EncodedScreenshot, HardwareButton,
    HidKey, ImageFormat, ImageResolution, KeyPhase, KeyboardDismissal, LogEntry, LogFilter, Point,
    ScreenshotRequest, Size, SystemAction, TouchPhase, TouchPoint, UiElement,
};
use tether_core::orientation::DeviceOrientation;
use tether_core::settings::{
    Appearance, DeviceSetting, DeviceSettingsState, DeviceSettingsSupport, GeoLocation,
    MAX_NETWORK_LATENCY_MS, MAX_SIGNAL_STRENGTH, SettingKey, SettingSupport,
};
use tokio::task::JoinHandle;

use crate::HostError;
use crate::adb::{Adb, EXEC_LIMIT, REQUEST_LIMIT};
use crate::console::Console;
use crate::gate::Gate;
use crate::grpc::{Grpc, KeyEventType, Touch};
use crate::guest::status_bar;
use crate::parse::{self, AndroidKey, LogProcesses, shell_quoted};
use crate::reader::{Agent, check};
use crate::services::DeviceServices;
use crate::tree::Geometry;

/// How long a new signal strength may take to reach the device.
const SIGNAL_SETTLE_TIME: Duration = Duration::from_secs(30);
const NO_CONSOLE: &str = "The emulator's console is not reachable.";
/// How long a tree read waits after a finger lifts, so the app has answered the touch (the
/// Swift session waits as long when it has no picture to watch).
const TOUCH_RESPONSE: Duration = Duration::from_millis(120);
/// The longest gesture that is left to `input`, below the time a command may take.
const LONGEST_INPUT: Duration = Duration::from_secs(50);
/// The longest shell command a request carries, after `shell,v2,raw:`.
const COMMAND_LIMIT: usize = REQUEST_LIMIT - 16;

/// What a session is opened with.
pub struct SessionParts {
    pub descriptor: DeviceDescriptor,
    pub adb: Adb,
    pub serial: String,
    pub grpc_port: Option<u16>,
    /// The bearer token of the gRPC port, from the emulator's announcement.
    pub grpc_token: Option<String>,
    pub console_port: Option<u16>,
    /// The console's token, from the emulator's HOME.
    pub console_token: Option<String>,
    /// Without a gRPC port, send touches with Android's `input` program: one finger, and a
    /// gesture that Tether paces itself is slower. Otherwise a touch is refused then.
    pub touch_by_input: bool,
    pub agent_dex: Option<std::path::PathBuf>,
    /// The lease's end, which every request of the session passes.
    pub gate: Arc<Gate>,
}

#[derive(Debug, Default)]
struct State {
    pixel_width: f64,
    pixel_height: f64,
    scale: f64,
    orientation: DeviceOrientation,
    fingers: HashMap<u8, i64>,
    next_identifier: i64,
    simulated_location: Option<GeoLocation>,
    route: Option<JoinHandle<()>>,
    requested_signal: Option<(u8, Instant)>,
    fast_read_began: Option<Instant>,
    touch_ended: Option<Instant>,
}

/// An open emulator.
pub struct AndroidSession {
    registration: String,
    descriptor: DeviceDescriptor,
    adb: Adb,
    serial: String,
    grpc: Option<Arc<Grpc>>,
    console_port: Option<u16>,
    token: Option<String>,
    console: tokio::sync::Mutex<Option<Console>>,
    touch_by_input: bool,
    agent: Agent,
    api_level: u32,
    state: Arc<Mutex<State>>,
    gate: Arc<Gate>,
    /// One screen read or paste at a time: Android allows one UiAutomation client, and the
    /// helper shares the clipboard.
    ui: tokio::sync::Mutex<()>,
    /// How old a key may get before Android drops it.
    stale_after: Duration,
    /// How many characters the next `input text` is given. The first one types a single character,
    /// because the keyboard app may only start with it, on a device that is still busy starting.
    keys_at_once: AtomicUsize,
}

/// Android's own limit. `input` says nothing of a dropped key and succeeds.
const STALE_KEY: Duration = Duration::from_secs(10);

impl std::fmt::Debug for AndroidSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AndroidSession")
            .field("serial", &self.serial)
            .finish_non_exhaustive()
    }
}

impl Drop for AndroidSession {
    fn drop(&mut self) {
        if let Some(route) = self.state().route.take() {
            route.abort();
        }
    }
}

impl AndroidSession {
    /// A fresh start of a retained Android slot owns a new input connection.
    pub fn registration(&self) -> &str {
        &self.registration
    }

    /// The adb services of this device, which end with the session.
    pub fn services(&self) -> DeviceServices {
        DeviceServices::new(self.adb.clone(), self.serial.clone())
    }

    /// Asks the device for its screen and Android version and opens the session.
    pub async fn open(parts: SessionParts) -> Result<Self, DeviceError> {
        Self::open_registered(parts, uuid::Uuid::new_v4().to_string()).await
    }

    pub(crate) async fn open_registered(
        mut parts: SessionParts,
        registration: String,
    ) -> Result<Self, DeviceError> {
        parts.adb = parts.adb.gated(parts.gate.clone());
        let probe = check(
            &parts.adb,
            &parts.serial,
            &format!(
                "wm size; wm density; {}; echo api=$(getprop ro.build.version.sdk)",
                parse::ROTATIONS
            ),
            Duration::from_secs(15),
            "reading the display",
        )
        .await?;
        let (width, height) = parse::screen_size(&probe).ok_or_else(|| {
            DeviceError::OperationFailed("Android did not report its screen size.".into())
        })?;
        let scale = parse::scale(parse::density(&probe).unwrap_or(160));
        let api_level = probe
            .lines()
            .find_map(|line| line.trim().strip_prefix("api="))
            .and_then(|api| api.trim().parse().ok())
            .unwrap_or(0);
        let orientation =
            parse::orientation(i64::from(parse::display_rotation(&probe).unwrap_or(0)));
        // `wm size` reports the physical size, which does not turn with the screen.
        let (native_width, native_height) = (width, height);
        Ok(Self {
            registration,
            descriptor: parts.descriptor,
            adb: parts.adb,
            serial: parts.serial,
            grpc: parts
                .grpc_port
                .map(|port| Arc::new(Grpc::new(port, parts.grpc_token).gated(parts.gate.clone()))),
            console_port: parts.console_port,
            token: parts.console_token,
            console: tokio::sync::Mutex::new(None),
            touch_by_input: parts.touch_by_input && parts.grpc_port.is_none(),
            gate: parts.gate,
            ui: tokio::sync::Mutex::new(()),
            agent: Agent::new(parts.agent_dex),
            api_level,
            state: Arc::new(Mutex::new(State {
                pixel_width: f64::from(native_width),
                pixel_height: f64::from(native_height),
                scale,
                orientation,
                next_identifier: 1,
                ..State::default()
            })),
            stale_after: STALE_KEY,
            keys_at_once: AtomicUsize::new(1),
        })
    }

    /// Ends the session with its lease: nothing it sends passes any more, the route stops, and
    /// the call waits up to `limit` for requests under way. Those still running after that are
    /// cut, so none can reach whatever uses the emulator's ports next. Then the console and gRPC
    /// connections close. Says whether all requests finished by themselves.
    pub async fn end(&self, limit: Duration) -> bool {
        self.gate.end();
        if let Some(route) = self.state().route.take() {
            route.abort();
        }
        let drained = self.gate.drained(limit).await;
        self.gate.cut();
        // A cut request lets go of the connections as soon as its task runs again.
        self.gate.drained(Duration::from_secs(1)).await;
        if let Ok(mut slot) = self.console.try_lock() {
            slot.take();
        }
        if let Some(grpc) = &self.grpc {
            let _ = tokio::time::timeout(Duration::from_secs(1), grpc.close()).await;
        }
        drained
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        lock(&self.state)
    }

    async fn check(&self, command: &str, operation: &str) -> DeviceResult<String> {
        check(
            &self.adb,
            &self.serial,
            command,
            Duration::from_secs(60),
            operation,
        )
        .await
    }

    /// Runs an `input` command that types. Its keys carry the time it started and are taken one
    /// after the other, so one that ends within the limit had no key dropped for its age. Returns
    /// how long it took.
    async fn check_keys(&self, command: &str, operation: &str) -> DeviceResult<Duration> {
        let started = Instant::now();
        self.check(command, operation).await?;
        let took = started.elapsed();
        if took < self.stale_after {
            return Ok(took);
        }
        Err(DeviceError::TimedOut(format!(
            "Android to take the keys, which it drops when they are {} seconds old",
            STALE_KEY.as_secs()
        )))
    }

    pub(crate) fn adb(&self) -> &Adb {
        &self.adb
    }

    pub(crate) fn serial(&self) -> &str {
        &self.serial
    }

    pub(crate) fn grpc(&self) -> Option<&Arc<Grpc>> {
        self.grpc.as_ref()
    }

    pub(crate) fn gate(&self) -> &Arc<Gate> {
        &self.gate
    }

    /// Whether this machine has Tether's on-device program.
    pub(crate) fn has_helper(&self) -> bool {
        self.agent.available()
    }

    /// Puts Tether's on-device program on the device unless it is there.
    pub(crate) async fn deploy_helper(&self) -> Result<(), HostError> {
        self.agent.deploy(&self.adb, &self.serial).await
    }

    pub(crate) fn forget_helper(&self) {
        self.agent.forget();
    }

    pub(crate) fn api_level(&self) -> u32 {
        self.api_level
    }

    pub(crate) async fn shell(
        &self,
        command: &str,
        limit: Duration,
    ) -> DeviceResult<crate::adb::ShellOutput> {
        Ok(self.adb.shell(&self.serial, command, limit).await?)
    }

    /// Sends one console command over a connection kept for the session.
    async fn console(&self, command: &str) -> DeviceResult<String> {
        let Some(port) = self.console_port else {
            return Err(DeviceError::Unsupported("the emulator console".into()));
        };
        let work = async {
            let mut slot = self.console.lock().await;
            // Out of the slot while the command runs: a command given up halfway (a timeout, a
            // cancelled call) drops the connection with its late reply, so the next command
            // never reads the reply meant for this one.
            let console = match slot.take() {
                Some(console) => console,
                None => {
                    Console::connect(port, self.token.as_deref(), Duration::from_secs(10)).await?
                }
            };
            let result = console.command(command).await;
            // A refusal ("KO") leaves the connection in step; anything else closes it.
            if matches!(result, Ok(_) | Err(HostError::Console(_))) {
                *slot = Some(console);
            }
            result
        };
        Ok(self.gate.run(work).await?)
    }

    fn dark_mode_is_locked(&self) -> bool {
        self.api_level > 0 && self.api_level <= 29
    }

    /// Where `input` puts a finger for `at`, which is a place on the upright screen: it counts
    /// pixels on the screen as it is held.
    fn input_point(&self, at: Point, orientation: DeviceOrientation) -> (i64, i64) {
        let state = self.state();
        let (right, bottom) = (
            (state.pixel_width as i64 - 1).max(0),
            (state.pixel_height as i64 - 1).max(0),
        );
        let x = ((at.x * state.scale).round() as i64).clamp(0, right);
        let y = ((at.y * state.scale).round() as i64).clamp(0, bottom);
        match orientation {
            DeviceOrientation::Portrait => (x, y),
            DeviceOrientation::LandscapeLeft => (y, right - x),
            DeviceOrientation::PortraitUpsideDown => (right - x, bottom - y),
            DeviceOrientation::LandscapeRight => (bottom - y, x),
        }
    }

    /// The touches of one finger through `input motionevent`.
    async fn input_touches(&self, touches: &[TouchPoint]) -> DeviceResult<()> {
        if touches.iter().any(|touch| touch.finger != 0) {
            return Err(DeviceError::Unsupported(
                "touching with more than one finger".into(),
            ));
        }
        for touch in touches {
            let orientation = match touch.phase {
                TouchPhase::Began => self.read_orientation().await?,
                _ => self.orientation(),
            };
            let (x, y) = self.input_point(touch.location, orientation);
            let event = match touch.phase {
                TouchPhase::Began => "DOWN",
                TouchPhase::Moved => "MOVE",
                TouchPhase::Ended => "UP",
                TouchPhase::Cancelled => "CANCEL",
            };
            self.check(
                &format!("input motionevent {event} {x} {y}"),
                "touching the screen",
            )
            .await?;
            if matches!(touch.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                self.state().touch_ended = Some(Instant::now());
            }
        }
        Ok(())
    }

    async fn read_orientation(&self) -> DeviceResult<DeviceOrientation> {
        let report = self
            .shell(parse::ROTATIONS, Duration::from_secs(10))
            .await?;
        let rotation = report
            .succeeded()
            .then(|| parse::display_rotation(&report.output()))
            .flatten()
            .ok_or_else(|| {
                DeviceError::OperationFailed("Android did not report a display rotation.".into())
            })?;
        let orientation = parse::orientation(i64::from(rotation));
        self.state().orientation = orientation;
        Ok(orientation)
    }

    async fn press_key(&self, key: AndroidKey) -> DeviceResult<()> {
        if let Some(grpc) = &self.grpc
            && let Some(name) = key.grpc_name()
        {
            return Ok(grpc.send_key_name(name).await?);
        }
        self.check(
            &format!("input keyevent {}", key.key_code()),
            &format!("pressing {}", key.raw_name()),
        )
        .await
        .map(drop)
    }

    async fn keyboard_is_shown(&self) -> DeviceResult<bool> {
        let output = self
            .shell(
                "dumpsys input_method | grep -E 'mInputShown|isInputShown|mImeWindowVis'",
                Duration::from_secs(15),
            )
            .await?
            .output();
        parse::keyboard_shown(&output).ok_or_else(|| {
            DeviceError::Unsupported(
                "telling whether the keyboard is showing on this Android version".into(),
            )
        })
    }

    async fn process_id(&self, package: &str) -> Option<i32> {
        let output = self
            .shell(
                &format!("pidof {}", shell_quoted(package)),
                Duration::from_secs(10),
            )
            .await
            .ok()?
            .output();
        output.split_whitespace().next()?.parse().ok()
    }

    async fn send_location(&self, location: GeoLocation) -> DeviceResult<()> {
        send_location(self.grpc.as_deref(), self, location).await
    }

    async fn current_user(&self) -> DeviceResult<u32> {
        let current = check(
            &self.adb,
            &self.serial,
            "am get-current-user",
            Duration::from_secs(5),
            "checking the active user",
        )
        .await?;
        current.trim().parse().map_err(|_| {
            DeviceError::OperationFailed("Cannot determine the active emulator user.".into())
        })
    }

    async fn signal_strength(&self) -> Option<u8> {
        if let Some((level, at)) = self.state().requested_signal
            && at.elapsed() < SIGNAL_SETTLE_TIME
        {
            return Some(level);
        }
        let output = self
            .shell(
                "dumpsys telephony.registry | grep -m1 'mSignalStrength='",
                Duration::from_secs(10),
            )
            .await
            .ok()?
            .output();
        parse::signal_level(&output)
    }
}

async fn send_location(
    grpc: Option<&Grpc>,
    session: &AndroidSession,
    location: GeoLocation,
) -> DeviceResult<()> {
    if !location.is_valid() {
        return Err(DeviceError::OperationFailed(
            "That location is not on Earth.".into(),
        ));
    }
    if let Some(grpc) = grpc {
        return Ok(grpc
            .set_gps(location.latitude, location.longitude, 0.0)
            .await?);
    }
    if session.console_port.is_none() {
        return Err(DeviceError::Unsupported(
            "simulating a location on this Android device".into(),
        ));
    }
    session
        .console(&format!(
            "geo fix {} {}",
            location.longitude, location.latitude
        ))
        .await
        .map(drop)
}

/// Great-circle distance in metres.
fn distance(a: GeoLocation, b: GeoLocation) -> f64 {
    let radius = 6_371_000.0;
    let d_lat = (b.latitude - a.latitude).to_radians();
    let d_lon = (b.longitude - a.longitude).to_radians();
    let h = (d_lat / 2.0).sin().powi(2)
        + a.latitude.to_radians().cos()
            * b.latitude.to_radians().cos()
            * (d_lon / 2.0).sin().powi(2);
    2.0 * radius * h.sqrt().min(1.0).asin()
}

/// The Android permissions behind a service, as in the Swift `AndroidAppActions`.
pub fn android_permissions(service: PrivacyService, api_level: u32) -> Option<Vec<&'static str>> {
    const FINE: &str = "android.permission.ACCESS_FINE_LOCATION";
    const COARSE: &str = "android.permission.ACCESS_COARSE_LOCATION";
    Some(match service {
        PrivacyService::Location => vec![FINE, COARSE],
        PrivacyService::LocationAlways => {
            let mut list = vec![FINE, COARSE];
            if api_level == 0 || api_level >= 29 {
                list.push("android.permission.ACCESS_BACKGROUND_LOCATION");
            }
            list
        }
        PrivacyService::Contacts | PrivacyService::ContactsLimited => vec![
            "android.permission.READ_CONTACTS",
            "android.permission.WRITE_CONTACTS",
        ],
        PrivacyService::Calendar => vec![
            "android.permission.READ_CALENDAR",
            "android.permission.WRITE_CALENDAR",
        ],
        PrivacyService::Photos | PrivacyService::PhotosAdd => {
            if api_level >= 33 {
                vec![
                    "android.permission.READ_MEDIA_IMAGES",
                    "android.permission.READ_MEDIA_VIDEO",
                ]
            } else {
                vec![
                    "android.permission.READ_EXTERNAL_STORAGE",
                    "android.permission.WRITE_EXTERNAL_STORAGE",
                ]
            }
        }
        PrivacyService::MediaLibrary => {
            if api_level >= 33 {
                vec!["android.permission.READ_MEDIA_AUDIO"]
            } else {
                vec!["android.permission.READ_EXTERNAL_STORAGE"]
            }
        }
        PrivacyService::Microphone => vec!["android.permission.RECORD_AUDIO"],
        PrivacyService::Motion if api_level >= 29 => {
            vec!["android.permission.ACTIVITY_RECOGNITION"]
        }
        PrivacyService::Camera => vec!["android.permission.CAMERA"],
        PrivacyService::Notifications if api_level >= 33 => {
            vec!["android.permission.POST_NOTIFICATIONS"]
        }
        PrivacyService::All => {
            let mut all: Vec<&'static str> = [
                PrivacyService::Location,
                PrivacyService::Contacts,
                PrivacyService::Calendar,
                PrivacyService::Photos,
                PrivacyService::Microphone,
                PrivacyService::MediaLibrary,
                PrivacyService::Camera,
                PrivacyService::Notifications,
            ]
            .into_iter()
            .filter_map(|service| android_permissions(service, api_level))
            .flatten()
            .collect();
            all.sort_unstable();
            all.dedup();
            all
        }
        _ => return None,
    })
}

/// Decodes a PNG screencap (anything before its signature skipped), turns it, scales it and
/// encodes it as the request asks.
pub fn encode_screenshot(
    png: &[u8],
    turns_to_native: u8,
    request: &ScreenshotRequest,
    scale: f64,
) -> DeviceResult<EncodedScreenshot> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let start = png
        .windows(SIGNATURE.len())
        .position(|window| window == SIGNATURE)
        .ok_or_else(|| DeviceError::OperationFailed("screencap returned no image.".into()))?;
    let image = image::load_from_memory_with_format(&png[start..], Codec::Png)
        .map_err(|_| DeviceError::OperationFailed("screencap returned no image.".into()))?;
    let native = turn(image, turns_to_native);
    let native_points = Size::new(
        f64::from(native.width()) / scale,
        f64::from(native.height()) / scale,
    );
    let mut picture = turn(native, request.quarter_turns);
    let point_size = if request.quarter_turns % 2 == 1 {
        Size::new(native_points.height, native_points.width)
    } else {
        native_points
    };
    let (mut width, mut height) = match request.resolution {
        ImageResolution::Native => (f64::from(picture.width()), f64::from(picture.height())),
        ImageResolution::Points => (point_size.width, point_size.height),
    };
    if let Some(limit) = request.max_long_edge {
        let ratio = (f64::from(limit) / width.max(height)).min(1.0);
        width *= ratio;
        height *= ratio;
    }
    let (width, height) = (
        (width.round() as u32).max(1),
        (height.round() as u32).max(1),
    );
    if (width, height) != (picture.width(), picture.height()) {
        picture = picture.resize_exact(width, height, FilterType::Triangle);
    }
    let mut data = Vec::new();
    match request.format {
        ImageFormat::Png => picture
            .write_to(&mut Cursor::new(&mut data), Codec::Png)
            .map_err(|error| {
                DeviceError::OperationFailed(format!("Could not encode the screenshot: {error}"))
            })?,
        ImageFormat::Jpeg { quality } => {
            let quality = (quality.clamp(0.0, 1.0) * 100.0).round().clamp(1.0, 100.0) as u8;
            let rgb = picture.to_rgb8();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, quality)
                .encode_image(&rgb)
                .map_err(|error| {
                    DeviceError::OperationFailed(format!(
                        "Could not encode the screenshot: {error}"
                    ))
                })?;
        }
    }
    Ok(EncodedScreenshot {
        data,
        format: request.format,
        image_width: width,
        image_height: height,
        point_size,
        scale,
    })
}

fn turn(image: DynamicImage, clockwise_quarter_turns: u8) -> DynamicImage {
    match clockwise_quarter_turns % 4 {
        1 => image.rotate90(),
        2 => image.rotate180(),
        3 => image.rotate270(),
        _ => image,
    }
}

#[async_trait]
impl DeviceSession for AndroidSession {
    fn device(&self) -> DeviceDescriptor {
        self.descriptor.clone()
    }

    fn capabilities(&self) -> Capabilities {
        let mut capabilities = Capabilities::DISPLAY
            | Capabilities::TOUCH
            | Capabilities::KEYBOARD
            | Capabilities::HARDWARE_BUTTONS
            | Capabilities::UI_TREE
            | Capabilities::APPS
            | Capabilities::OPEN_URL
            | Capabilities::SYSTEM_ACTIONS
            | Capabilities::LOGS
            | Capabilities::ROTATION
            | Capabilities::SETTINGS
            | Capabilities::DIAGNOSTIC_REPORTS;
        if self.grpc.is_some() {
            capabilities = capabilities | Capabilities::MULTI_TOUCH;
        }
        if self.grpc.is_some() || self.console_port.is_some() {
            capabilities = capabilities | Capabilities::LOCATION;
        }
        if self.console_port.is_some() {
            capabilities = capabilities | Capabilities::EMULATOR_EVENTS;
        }
        capabilities
    }

    fn display_info(&self) -> Option<DisplayInfo> {
        let state = self.state();
        Some(DisplayInfo {
            pixel_width: state.pixel_width,
            pixel_height: state.pixel_height,
            scale: state.scale,
        })
    }

    fn ui_tree_age(&self) -> Option<Duration> {
        self.state().fast_read_began.map(|began| began.elapsed())
    }

    fn orientation(&self) -> DeviceOrientation {
        self.state().orientation
    }

    async fn current_orientation(&self) -> DeviceResult<DeviceOrientation> {
        self.read_orientation().await
    }

    async fn rotate_to(&self, orientation: DeviceOrientation) -> DeviceResult<()> {
        let rotation = parse::rotation(orientation);
        let command = if self.api_level >= 30 {
            format!(
                "wm user-rotation lock {rotation} 2>/dev/null || (settings put system accelerometer_rotation 0 && settings put system user_rotation {rotation})"
            )
        } else {
            format!(
                "settings put system accelerometer_rotation 0 && settings put system user_rotation {rotation}"
            )
        };
        self.check(&command, "rotating the screen").await?;
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            if self.read_orientation().await? == orientation {
                return Ok(());
            }
            tether_core::device::pause(Duration::from_millis(150)).await?;
        }
        Err(DeviceError::TimedOut(
            "the screen to rotate (the app in front may not allow that orientation)".into(),
        ))
    }

    async fn screenshot(&self, request: ScreenshotRequest) -> DeviceResult<EncodedScreenshot> {
        let png = self
            .adb
            .exec(
                &self.serial,
                "screencap -p",
                Duration::from_secs(20),
                EXEC_LIMIT,
            )
            .await?;
        // screencap shows the screen as it is held; turn it back to the native picture.
        let orientation = self
            .read_orientation()
            .await
            .unwrap_or_else(|_| self.orientation());
        let turns = (4 - orientation.quarter_turns_to_upright()) % 4;
        let scale = self.state().scale;
        tokio::task::spawn_blocking(move || encode_screenshot(&png, turns, &request, scale))
            .await
            .map_err(|error| DeviceError::OperationFailed(error.to_string()))?
    }

    async fn send_touch(&self, phase: TouchPhase, at: Point) -> DeviceResult<()> {
        self.send_touches(&[TouchPoint::new(0, phase, at)]).await
    }

    async fn tap(&self, at: Point) -> DeviceResult<()> {
        self.long_press(at, Duration::from_millis(60)).await
    }

    async fn long_press(&self, at: Point, duration: Duration) -> DeviceResult<()> {
        if self.touch_by_input {
            return self.swipe(at, at, duration).await;
        }
        tether_core::device::hold_touch(self, at, duration).await
    }

    /// With `input` as one command, which keeps its own time and lifts the finger itself, also
    /// when the caller stops waiting for it.
    async fn swipe(&self, from: Point, to: Point, duration: Duration) -> DeviceResult<()> {
        if !self.touch_by_input {
            return tether_core::device::drag_touch(self, from, to, duration).await;
        }
        let orientation = self.read_orientation().await?;
        let ((from_x, from_y), (to_x, to_y)) = (
            self.input_point(from, orientation),
            self.input_point(to, orientation),
        );
        let time = duration.as_millis().min(LONGEST_INPUT.as_millis());
        self.check(
            &format!("input swipe {from_x} {from_y} {to_x} {to_y} {time}"),
            "touching the screen",
        )
        .await?;
        self.state().touch_ended = Some(Instant::now());
        Ok(())
    }

    async fn send_touches(&self, touches: &[TouchPoint]) -> DeviceResult<()> {
        if self.touch_by_input {
            return self.input_touches(touches).await;
        }
        let Some(grpc) = &self.grpc else {
            return Err(DeviceError::Unsupported(
                "streaming multi-touch input without gRPC or the Android mirror agent".into(),
            ));
        };
        let events: Vec<Touch> = {
            let mut state = self.state();
            touches
                .iter()
                .map(|touch| {
                    let identifier = match state.fingers.get(&touch.finger) {
                        Some(&existing) => existing,
                        None => {
                            let identifier = state.next_identifier;
                            state.next_identifier += 1;
                            state.fingers.insert(touch.finger, identifier);
                            identifier
                        }
                    };
                    let lifted = matches!(touch.phase, TouchPhase::Ended | TouchPhase::Cancelled);
                    if lifted {
                        state.fingers.remove(&touch.finger);
                        state.touch_ended = Some(Instant::now());
                    }
                    let x = ((touch.location.x * state.scale).round() as i64)
                        .clamp(0, (state.pixel_width as i64 - 1).max(0));
                    let y = ((touch.location.y * state.scale).round() as i64)
                        .clamp(0, (state.pixel_height as i64 - 1).max(0));
                    Touch {
                        x,
                        y,
                        identifier,
                        pressure: if lifted { 0 } else { 1 },
                    }
                })
                .collect()
        };
        Ok(grpc.send_touches(&events).await?)
    }

    async fn send_key(&self, key: HidKey, phase: KeyPhase) -> DeviceResult<()> {
        if let Some(grpc) = &self.grpc {
            let kind = match phase {
                KeyPhase::Down => KeyEventType::Down,
                KeyPhase::Up => KeyEventType::Up,
            };
            return Ok(grpc.send_key_usage(key.0, kind).await?);
        }
        match (phase, parse::android_key_code(key.0)) {
            (KeyPhase::Down, Some(code)) => self
                .check(&format!("input keyevent {code}"), "pressing a key")
                .await
                .map(drop),
            (KeyPhase::Up, _) => Ok(()),
            (KeyPhase::Down, None) => Err(DeviceError::Unsupported(format!(
                "sending key usage {} on Android",
                key.0
            ))),
        }
    }

    async fn type_text(&self, text: &str) -> DeviceResult<()> {
        // Never as the emulator's own keyboard events over gRPC: it sends a whole text in one
        // burst, and Linux drops everything a reader has not taken once 64 events wait, about 15
        // characters. Neither the emulator nor Android reports that. `input` answers when the
        // focused window has taken each key, or when Android dropped it: see `check_keys`.
        let lines_are_ascii = text.chars().all(|c| c == '\n' || (' '..='~').contains(&c));
        if !lines_are_ascii {
            // `input text` drops what is not ASCII without a word, so only the helper types it.
            if !self.agent.available() {
                return Err(DeviceError::OperationFailed(
                    "Typing text other than plain ASCII needs Tether's Android helper, which this \
                     worker does not have. Nothing was typed."
                        .into(),
                ));
            }
            let encoded = text.len().div_ceil(3) * 4;
            if encoded + 120 > COMMAND_LIMIT {
                return Err(DeviceError::OperationFailed(format!(
                    "That text is too long to type at once ({} bytes). Type it in pieces of at \
                     most {} bytes. Nothing was typed.",
                    text.len(),
                    (COMMAND_LIMIT - 120) / 4 * 3
                )));
            }
            let _ui = self.ui.lock().await;
            return self
                .agent
                .paste_text(&self.adb, &self.serial, text)
                .await
                .map_err(|error| not_arrived(0, text.chars().count(), error));
        }
        let total = text.chars().count();
        let mut typed = 0;
        for (index, line) in text.split('\n').enumerate() {
            if index > 0 {
                self.check_keys("input keyevent 66", "pressing Enter")
                    .await
                    .map_err(|error| not_arrived(typed, total, error))?;
                typed += 1;
            }
            let line: Vec<char> = line.chars().collect();
            let mut rest = line.as_slice();
            while !rest.is_empty() {
                let (command, length) =
                    parse::text_command(rest, self.keys_at_once.load(Ordering::Relaxed));
                let took = self
                    .check_keys(&command, "typing")
                    .await
                    .map_err(|error| not_arrived(typed, total, error))?;
                self.keys_at_once
                    .store(keys_at_once(length, took), Ordering::Relaxed);
                typed += length;
                rest = &rest[length..];
            }
        }
        Ok(())
    }

    async fn press_button(&self, button: HardwareButton) -> DeviceResult<()> {
        let Some(key) = AndroidKey::for_button(button) else {
            return Err(DeviceError::Unsupported(format!(
                "the {} button",
                button.raw_name()
            )));
        };
        self.press_key(key).await
    }

    async fn system_back(&self) -> DeviceResult<()> {
        self.press_key(AndroidKey::Back).await
    }

    async fn hide_keyboard(&self) -> DeviceResult<KeyboardDismissal> {
        if !self.keyboard_is_shown().await? {
            return Ok(KeyboardDismissal::NotShown);
        }
        self.press_key(AndroidKey::Back).await?;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            tether_core::device::pause(Duration::from_millis(200)).await?;
            if !self.keyboard_is_shown().await? {
                return Ok(KeyboardDismissal::Hidden);
            }
        }
        Err(DeviceError::OperationFailed(
            "Pressed Back, but the keyboard is still showing.".into(),
        ))
    }

    async fn perform(&self, action: SystemAction) -> DeviceResult<()> {
        match action {
            SystemAction::NotificationCenter => self
                .check(
                    "cmd statusbar expand-notifications",
                    "opening the notification shade",
                )
                .await
                .map(drop),
            SystemAction::ControlCenter => self
                .check("cmd statusbar expand-settings", "opening Quick Settings")
                .await
                .map(drop),
            _ => Err(DeviceError::Unsupported(action.raw_name().into())),
        }
    }

    async fn ui_tree(&self) -> DeviceResult<UiElement> {
        let _ui = self.ui.lock().await;
        let ended = self.state().touch_ended;
        if let Some(wait) = ended.and_then(|ended| TOUCH_RESPONSE.checked_sub(ended.elapsed())) {
            tether_core::device::pause(wait).await?;
        }
        let geometry = {
            let state = self.state();
            Geometry {
                native_pixels: Size::new(state.pixel_width, state.pixel_height),
                scale: state.scale,
                orientation: state.orientation,
            }
        };
        let began = Instant::now();
        let tree = self.agent.tree(&self.adb, &self.serial, geometry).await?;
        self.state().fast_read_began = self.agent.available().then_some(began);
        Ok(tree)
    }

    async fn installed_apps(&self) -> DeviceResult<Vec<AppInfo>> {
        let output = self
            .check("pm list packages -f --show-versioncode", "listing apps")
            .await?;
        Ok(parse::packages(&output))
    }

    async fn running_apps(&self) -> DeviceResult<Vec<String>> {
        let output = self.check("ps -A -o NAME", "listing running apps").await?;
        let running: std::collections::HashSet<String> =
            parse::running_packages(&output).into_iter().collect();
        let installed = parse::packages(&self.check("pm list packages", "listing apps").await?);
        let mut apps: Vec<String> = installed
            .into_iter()
            .map(|app| app.bundle_id)
            .filter(|id| running.contains(id))
            .collect();
        apps.sort();
        Ok(apps)
    }

    async fn foreground_app(&self) -> DeviceResult<Option<AppInfo>> {
        let output = self
            .shell(
                "dumpsys activity activities | grep -E 'ResumedActivity'",
                Duration::from_secs(15),
            )
            .await?
            .output();
        let Some(package) = parse::foreground_package(&output) else {
            return Ok(None);
        };
        Ok(Some(AppInfo {
            name: parse::friendly_app_name(&package),
            process_id: self.process_id(&package).await,
            bundle_id: package,
            version: None,
            is_system_app: false,
            is_developer_app: false,
            is_removable: false,
        }))
    }

    async fn launch_app(
        &self,
        bundle_id: &str,
        options: &AppLaunchOptions,
    ) -> DeviceResult<Option<i32>> {
        if !options.environment.is_empty() {
            // An Android app reads no environment from its start; dropping the variables
            // without a word would let a test pass for the wrong reason.
            return Err(DeviceError::Unsupported(
                "launch environment variables on Android (pass arguments instead)".into(),
            ));
        }
        require_package(bundle_id)?;
        let package = shell_quoted(bundle_id);
        if options.terminate_running {
            self.terminate_app(bundle_id).await?;
        }
        let locale = parse::locale_override(options);
        if self.api_level >= 33
            && let Some(tag) = &locale
        {
            let _ = self
                .shell(
                    &format!(
                        "cmd locale set-app-locales {package} --locales {}",
                        shell_quoted(tag)
                    ),
                    Duration::from_secs(10),
                )
                .await;
        }
        let resolved = self
            .shell(
                &format!(
                    "cmd package resolve-activity --brief -a android.intent.action.MAIN -c android.intent.category.LAUNCHER {package}"
                ),
                Duration::from_secs(60),
            )
            .await?;
        let Some(component) = parse::launchable_activity(&resolved.output()) else {
            return Err(DeviceError::OperationFailed(format!(
                "{bundle_id} is not installed or has no launcher activity."
            )));
        };
        let mut command = format!("am start -W -n {}", shell_quoted(&component));
        for extra in &options.android_extras {
            command.push(' ');
            command.push_str(&shell_quoted(extra));
        }
        let arguments: Vec<&String> = options
            .arguments
            .iter()
            .filter(|argument| *argument != "-AppleLanguages" && *argument != "-AppleLocale")
            .collect();
        if !arguments.is_empty() && locale.is_none() {
            let joined = arguments
                .iter()
                .map(|argument| argument.replace(',', "\\,"))
                .collect::<Vec<_>>()
                .join(",");
            command.push_str(&format!(
                " --esa tether.arguments {}",
                shell_quoted(&joined)
            ));
        }
        let output = self
            .check(&command, &format!("launching {bundle_id}"))
            .await?;
        if output.contains("Error:") {
            return Err(DeviceError::OperationFailed(format!(
                "Failed launching {bundle_id}: {}",
                output.trim()
            )));
        }
        Ok(self.process_id(bundle_id).await)
    }

    async fn terminate_app(&self, bundle_id: &str) -> DeviceResult<()> {
        require_package(bundle_id)?;
        self.check(
            &format!("am force-stop {}", shell_quoted(bundle_id)),
            &format!("stopping {bundle_id}"),
        )
        .await
        .map(drop)
    }

    async fn install_app(&self, path: &Path) -> DeviceResult<()> {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("");
        if !extension.eq_ignore_ascii_case("apk") {
            let what = if extension.is_empty() {
                "this file".to_owned()
            } else {
                format!(".{extension} files")
            };
            return Err(DeviceError::Unsupported(format!(
                "installing {what} on Android (use an .apk)"
            )));
        }
        // Streamed from the file while the reply is read: a device that refuses early (no
        // space, a bad package) answers before the whole file is sent.
        let file = tokio::fs::File::open(path)
            .await
            .map_err(|error| DeviceError::OperationFailed(error.to_string()))?;
        let size = file
            .metadata()
            .await
            .map_err(|error| DeviceError::OperationFailed(error.to_string()))?
            .len();
        let output = self
            .adb
            .exec_with_input(
                &self.serial,
                &format!("cmd package install -r -t -S {size}"),
                Some(tokio::io::AsyncReadExt::take(file, size)),
                Duration::from_secs(180),
                64 * 1024,
            )
            .await?;
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Some(failure) = parse::install_failure(&String::from_utf8_lossy(&output)) {
            return Err(DeviceError::OperationFailed(format!(
                "Could not install {name}: {failure}"
            )));
        }
        Ok(())
    }

    async fn uninstall_app(&self, bundle_id: &str) -> DeviceResult<()> {
        require_package(bundle_id)?;
        let output = self
            .shell(
                &format!("pm uninstall {}", shell_quoted(bundle_id)),
                Duration::from_secs(60),
            )
            .await?;
        if !output.output().contains("Success") {
            return Err(DeviceError::OperationFailed(format!(
                "Could not remove {bundle_id}: {}",
                output.failure_message()
            )));
        }
        Ok(())
    }

    async fn clear_app_data(&self, package: &str) -> DeviceResult<()> {
        if !is_exact_package(package) {
            return Err(DeviceError::Unsupported(
                "clearing data without an exact Android emulator package".into(),
            ));
        }
        let user = self.current_user().await?;
        let installed = check(
            &self.adb,
            &self.serial,
            &format!("pm list packages -3 -U --user {user}"),
            Duration::from_secs(10),
            "checking installed apps",
        )
        .await?;
        let entries: Vec<&str> = installed.lines().map(str::trim).collect();
        let prefix = format!("package:{package} uid:");
        let matches: Vec<&&str> = entries
            .iter()
            .filter(|line| line.starts_with(&prefix))
            .collect();
        let uid = match matches.as_slice() {
            [entry] => entry[prefix.len()..].parse::<u32>().ok(),
            _ => None,
        }
        .filter(|uid| {
            uid / 100_000 == user
                && (10_000..20_000).contains(&(uid % 100_000))
                && entries
                    .iter()
                    .filter(|line| line.ends_with(&format!(" uid:{uid}")))
                    .count()
                    == 1
        })
        .ok_or_else(|| {
            DeviceError::OperationFailed(
                "Only an installed, non-system app with its own user ID can have its data cleared."
                    .into(),
            )
        })?;
        let all = check(
            &self.adb,
            &self.serial,
            &format!("pm list packages -U --user {user}"),
            Duration::from_secs(10),
            "checking the app’s user ID",
        )
        .await?;
        let owners: Vec<&str> = all
            .lines()
            .map(str::trim)
            .filter(|line| line.ends_with(&format!(" uid:{uid}")))
            .collect();
        if owners != [format!("{prefix}{uid}").as_str()] || self.current_user().await? != user {
            return Err(DeviceError::OperationFailed(
                "Cannot confirm the same user and a unique app ID.".into(),
            ));
        }
        let result = self
            .shell(
                &format!("pm clear --user {user} {}", shell_quoted(package)),
                Duration::from_secs(30),
            )
            .await?;
        if !result.succeeded() || result.output().trim() != "Success" {
            return Err(DeviceError::OperationFailed(format!(
                "Android did not confirm clearing data for {package}."
            )));
        }
        Ok(())
    }

    async fn open_url(&self, url: &str) -> DeviceResult<()> {
        let command = parse::open_url_command(url).map_err(DeviceError::OperationFailed)?;
        let result = self.shell(&command, Duration::from_secs(60)).await?;
        let refusal =
            parse::activity_start_failure(&format!("{}\n{}", result.output(), result.error_text()));
        if !result.succeeded() || refusal.is_some() {
            return Err(DeviceError::OperationFailed(format!(
                "Failed opening {url}: {}",
                refusal.unwrap_or_else(|| result.failure_message())
            )));
        }
        Ok(())
    }

    async fn recent_logs(
        &self,
        filter: &LogFilter,
        interval: Duration,
        limit: u32,
    ) -> DeviceResult<Vec<LogEntry>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        // The entries carry the guest's clock, which need not agree with this machine's.
        let guest_now = self
            .check("date +%s", "reading the device's clock")
            .await?
            .trim()
            .parse::<u64>()
            .map_err(|_| {
                DeviceError::OperationFailed("Android did not report its clock.".into())
            })?;
        let output = self
            .adb
            .exec(
                &self.serial,
                &LogProcesses::command(filter),
                Duration::from_secs(60),
                EXEC_LIMIT,
            )
            .await?;
        let listing = self
            .shell("ps -A -o PID,UID,NAME", Duration::from_secs(10))
            .await
            .map(|output| output.output())
            .unwrap_or_default();
        let mut processes = LogProcesses::new(&listing);
        // One second more than asked: `date +%s` drops the fraction.
        let since = (SystemTime::UNIX_EPOCH + Duration::from_secs(guest_now))
            .checked_sub(interval + Duration::from_secs(1))
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let text = String::from_utf8_lossy(&output);
        let mut entries = Vec::new();
        for line in text.lines().rev() {
            let Some(entry) = parse::log_entry(line) else {
                continue;
            };
            if entry.date < since {
                continue;
            }
            if let Some(resolved) = processes.resolve(entry, filter, true) {
                entries.push(resolved);
                if entries.len() == limit as usize {
                    break;
                }
            }
        }
        entries.reverse();
        Ok(entries)
    }

    async fn settings(&self) -> DeviceResult<DeviceSettingsState> {
        let script = [
            "echo night=$(cmd uimode night 2>/dev/null | tr '\\n' ' ')",
            "echo font=$(settings get system font_scale 2>/dev/null)",
            "echo anim=$(settings get global animator_duration_scale 2>/dev/null)",
            "echo contrast=$(settings get secure high_text_contrast_enabled 2>/dev/null)",
            "echo dalt_on=$(settings get secure accessibility_display_daltonizer_enabled 2>/dev/null)",
            "echo dalt_mode=$(settings get secure accessibility_display_daltonizer 2>/dev/null)",
            "echo vol=$(cmd media_session volume --stream 3 --get 2>/dev/null | grep -m1 'volume is' || true)",
            "echo air=$(settings get global airplane_mode_on 2>/dev/null)",
            "echo wifi=$(cmd wifi status 2>/dev/null | head -n 1)",
            "echo wifi_on=$(settings get global wifi_on 2>/dev/null)",
        ]
        .join("; ");
        let output = self.shell(&script, Duration::from_secs(15)).await?.output();
        let value = |key: &str| -> Option<String> {
            output
                .lines()
                .find_map(|line| line.strip_prefix(&format!("{key}=")))
                .map(str::to_owned)
        };
        let number = |key: &str| -> Option<f64> {
            parse::setting(value(key).as_deref()).and_then(|value| value.parse().ok())
        };
        let integer = |key: &str| -> Option<i64> {
            parse::setting(value(key).as_deref()).and_then(|value| value.parse().ok())
        };
        let font_scale = number("font").unwrap_or(1.0);
        let animation_scale = number("anim").unwrap_or(1.0);
        let volume = value("vol")
            .as_deref()
            .and_then(parse::media_volume)
            .map(|(current, max)| f64::from(current) / f64::from(max));
        let mut settings = DeviceSettingsState {
            appearance: if self.dark_mode_is_locked() {
                None
            } else {
                Some(
                    value("night")
                        .as_deref()
                        .and_then(parse::night_mode)
                        .unwrap_or(Appearance::Light),
                )
            },
            content_size: Some(parse::content_size(font_scale)),
            increase_contrast: Some(integer("contrast") == Some(1)),
            reduce_motion: Some(animation_scale == 0.0),
            slow_animations: Some(animation_scale >= 5.0),
            color_filter: Some(parse::color_filter(
                integer("dalt_on") == Some(1),
                integer("dalt_mode"),
            )),
            volume,
            simulated_location: self.state().simulated_location,
            ..DeviceSettingsState::default()
        };
        settings.airplane_mode = integer("air").map(|on| on != 0);
        if settings.airplane_mode == Some(true) {
            settings.wifi_on_in_airplane_mode =
                parse::wifi_is_on(value("wifi").as_deref(), value("wifi_on").as_deref());
        }
        if self.console_port.is_some() {
            if let Ok(reply) = self.console("power display").await
                && let Some(battery) = parse::battery(&reply)
            {
                settings.battery_level = Some(battery.level);
                settings.charger = Some(battery.charger);
                settings.battery_status = Some(battery.status);
                settings.battery_health = Some(battery.health);
            }
            if let Ok(reply) = self.console("network status").await
                && let Some((speed, latency)) = parse::network_status(&reply)
            {
                settings.network_speed = Some(speed);
                settings.network_latency = Some(latency);
            }
            if let Ok(reply) = self.console("gsm status").await {
                let (data, voice) = parse::cellular_status(&reply);
                settings.cellular_data = data;
                settings.cellular_voice = voice;
                settings.signal_strength = self.signal_strength().await;
            }
        }
        Ok(settings)
    }

    async fn settings_support(&self) -> DeviceSettingsSupport {
        let mut support =
            DeviceSettingsSupport::none("Android does not expose this setting to Tether.");
        support.set(
            SettingKey::Appearance,
            if self.dark_mode_is_locked() {
                SettingSupport::Unsupported(
                    "Android 10 and earlier let only system apps switch dark mode, so Tether cannot from outside."
                        .into(),
                )
            } else {
                SettingSupport::Supported
            },
        );
        for key in [
            SettingKey::ContentSize,
            SettingKey::ReduceMotion,
            SettingKey::SlowAnimations,
            SettingKey::IncreaseContrast,
            SettingKey::ColorFilter,
            SettingKey::Volume,
            SettingKey::AirplaneMode,
        ] {
            support.set(key, SettingSupport::Supported);
        }
        let console = if self.console_port.is_some() {
            SettingSupport::Supported
        } else {
            SettingSupport::Unsupported(NO_CONSOLE.into())
        };
        for key in [
            SettingKey::BatteryLevel,
            SettingKey::Charger,
            SettingKey::BatteryStatus,
            SettingKey::BatteryHealth,
            SettingKey::NetworkSpeed,
            SettingKey::NetworkLatency,
            SettingKey::CellularData,
            SettingKey::CellularVoice,
            SettingKey::SignalStrength,
        ] {
            support.set(key, console.clone());
        }
        support.set(
            SettingKey::SimulatedLocation,
            if self.grpc.is_some() || self.console_port.is_some() {
                SettingSupport::Supported
            } else {
                SettingSupport::Unsupported(
                    "Neither the emulator's gRPC port nor its console is reachable.".into(),
                )
            },
        );
        support
    }

    async fn apply_setting(&self, setting: DeviceSetting) -> DeviceResult<()> {
        let animation_scale = |scale: &str| {
            format!(
                "settings put global window_animation_scale {scale} && settings put global transition_animation_scale {scale} && settings put global animator_duration_scale {scale}"
            )
        };
        match setting {
            DeviceSetting::Appearance(appearance) => {
                if self.dark_mode_is_locked() {
                    return Err(DeviceError::Unsupported(
                        "dark mode on Android 10 and earlier (only system apps may switch it)"
                            .into(),
                    ));
                }
                let word = if appearance == Appearance::Dark {
                    "yes"
                } else {
                    "no"
                };
                let output = self
                    .check(
                        &format!("cmd uimode night {word}"),
                        "changing the appearance",
                    )
                    .await?;
                if let Some(now) = parse::night_mode(&output)
                    && now != appearance
                {
                    return Err(DeviceError::OperationFailed(format!(
                        "Android kept {} mode.",
                        if now == Appearance::Dark {
                            "dark"
                        } else {
                            "light"
                        }
                    )));
                }
            }
            DeviceSetting::ContentSize(size) => {
                self.check(
                    &format!("settings put system font_scale {}", parse::font_scale(size)),
                    "changing the text size",
                )
                .await?;
            }
            DeviceSetting::ReduceMotion(enabled) => {
                self.check(
                    &animation_scale(if enabled { "0" } else { "1" }),
                    "changing Reduce Motion",
                )
                .await?;
            }
            DeviceSetting::SlowAnimations(enabled) => {
                self.check(
                    &animation_scale(if enabled { "10" } else { "1" }),
                    "changing Slow Animations",
                )
                .await?;
            }
            DeviceSetting::IncreaseContrast(enabled) => {
                self.check(
                    &format!(
                        "settings put secure high_text_contrast_enabled {}",
                        u8::from(enabled)
                    ),
                    "changing Increase Contrast",
                )
                .await?;
            }
            DeviceSetting::ColorFilter(filter) => match parse::daltonizer_mode(filter) {
                Some(mode) => {
                    self.check(
                        &format!(
                            "settings put secure accessibility_display_daltonizer {mode} && settings put secure accessibility_display_daltonizer_enabled 1"
                        ),
                        "changing the colour filter",
                    )
                    .await?;
                }
                None => {
                    self.check(
                        "settings put secure accessibility_display_daltonizer_enabled 0",
                        "clearing the colour filter",
                    )
                    .await?;
                }
            },
            DeviceSetting::Volume(level) => {
                let probe = self
                    .shell(
                        "cmd media_session volume --stream 3 --get",
                        Duration::from_secs(10),
                    )
                    .await?
                    .output();
                let max = parse::media_volume(&probe).map_or(15, |(_, max)| max);
                let target = (level.clamp(0.0, 1.0) * f64::from(max)).round() as u32;
                self.check(
                    &format!("cmd media_session volume --stream 3 --set {target}"),
                    "changing the volume",
                )
                .await?;
            }
            DeviceSetting::BatteryLevel(_)
            | DeviceSetting::Charger(_)
            | DeviceSetting::BatteryStatus(_)
            | DeviceSetting::BatteryHealth(_) => {
                if self.console_port.is_none() {
                    return Err(DeviceError::Unsupported(
                        "an emulated battery (a real Android device reports its own)".into(),
                    ));
                }
                if let Some(command) = parse::power_command(&setting) {
                    self.console(&command).await?;
                }
            }
            DeviceSetting::NetworkSpeed(speed) => {
                if self.console_port.is_none() {
                    return Err(DeviceError::Unsupported(
                        "slowing the network link of a real device".into(),
                    ));
                }
                if !speed.is_valid() {
                    return Err(DeviceError::OperationFailed(format!(
                        "A network speed is 0 (no limit) or 1 to {} kbps.",
                        tether_core::settings::MAX_NETWORK_KBPS as u64
                    )));
                }
                self.console(&parse::network_speed_command(speed)).await?;
            }
            DeviceSetting::NetworkLatency(latency) => {
                if self.console_port.is_none() {
                    return Err(DeviceError::Unsupported(
                        "delaying the network link of a real device".into(),
                    ));
                }
                if !latency.is_valid() {
                    return Err(DeviceError::OperationFailed(format!(
                        "A network latency is 0 to {MAX_NETWORK_LATENCY_MS} ms, the minimum no more than the maximum."
                    )));
                }
                self.console(&parse::network_delay_command(latency)).await?;
            }
            DeviceSetting::CellularData(_)
            | DeviceSetting::CellularVoice(_)
            | DeviceSetting::SignalStrength(_) => {
                if self.console_port.is_none() {
                    return Err(DeviceError::Unsupported(
                        "setting the cellular radio of a real device".into(),
                    ));
                }
                if let DeviceSetting::SignalStrength(level) = setting
                    && level > MAX_SIGNAL_STRENGTH
                {
                    return Err(DeviceError::OperationFailed(
                        "A signal strength is 0 to 4.".into(),
                    ));
                }
                if let Some(command) = parse::cellular_command(&setting) {
                    self.console(&command).await?;
                }
                if let DeviceSetting::SignalStrength(level) = setting {
                    self.state().requested_signal = Some((level, Instant::now()));
                }
            }
            DeviceSetting::AirplaneMode(on) => {
                self.check(
                    &format!(
                        "cmd connectivity airplane-mode {}",
                        if on { "enable" } else { "disable" }
                    ),
                    "changing airplane mode",
                )
                .await?;
            }
            _ => {
                return Err(DeviceError::Unsupported("this setting on Android".into()));
            }
        }
        Ok(())
    }

    async fn set_simulated_location(&self, location: Option<GeoLocation>) -> DeviceResult<()> {
        {
            let mut state = self.state();
            if let Some(route) = state.route.take() {
                route.abort();
            }
            state.simulated_location = location;
        }
        if let Some(location) = location {
            self.send_location(location).await?;
        }
        Ok(())
    }

    async fn play_route(&self, route: &[GeoLocation], speed: f64) -> DeviceResult<()> {
        let Some(&first) = route.first() else {
            return Ok(());
        };
        self.send_location(first).await?;
        let Some(grpc) = self.grpc.clone() else {
            // Moving along a route needs gRPC: each step is a call that must not wait on the
            // session.
            return Err(DeviceError::Unsupported(
                "playing a route without the emulator's gRPC port".into(),
            ));
        };
        let points: Vec<GeoLocation> = route.to_vec();
        let shared = self.state.clone();
        let task = tokio::spawn(async move {
            let mut previous = first;
            for point in points.into_iter().skip(1) {
                let steps = ((distance(previous, point) / speed.max(0.1)) as u32).max(1);
                for step in 1..=steps {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let progress = f64::from(step) / f64::from(steps);
                    let here = GeoLocation::new(
                        previous.latitude + (point.latitude - previous.latitude) * progress,
                        previous.longitude + (point.longitude - previous.longitude) * progress,
                    );
                    // A route that started as the lease ended goes no further.
                    if matches!(
                        grpc.set_gps(here.latitude, here.longitude, 0.0).await,
                        Err(HostError::Ended | HostError::Gone)
                    ) {
                        return;
                    }
                    lock(&shared).simulated_location = Some(here);
                }
                previous = point;
            }
        });
        let mut state = self.state();
        if let Some(old) = state.route.replace(task) {
            old.abort();
        }
        state.simulated_location = Some(first);
        Ok(())
    }

    async fn change_permission(
        &self,
        change: PermissionChange,
        service: PrivacyService,
        bundle_id: Option<&str>,
    ) -> DeviceResult<()> {
        if change == PermissionChange::Reset && bundle_id.is_none() {
            return self
                .check("pm reset-permissions", "resetting app permissions")
                .await
                .map(drop);
        }
        let Some(bundle_id) = bundle_id.filter(|id| !id.trim().is_empty()) else {
            return Err(DeviceError::OperationFailed(format!(
                "Name an Android package to {} {} permission for.",
                change.as_str(),
                service.as_str()
            )));
        };
        require_package(bundle_id)?;
        if change == PermissionChange::Reset {
            return self.reset_permissions(service, bundle_id).await;
        }
        let Some(permissions) =
            android_permissions(service, self.api_level).filter(|list| !list.is_empty())
        else {
            return Err(DeviceError::Unsupported(format!(
                "changing the {} permission on Android",
                service.as_str()
            )));
        };
        let subcommand = if change == PermissionChange::Grant {
            "grant"
        } else {
            "revoke"
        };
        let mut succeeded = false;
        let mut last_error = None;
        for permission in permissions {
            let result = self
                .shell(
                    &format!("pm {subcommand} {} {permission}", shell_quoted(bundle_id)),
                    Duration::from_secs(15),
                )
                .await?;
            if result.succeeded() {
                succeeded = true;
            } else {
                last_error = Some(result.failure_message());
            }
        }
        if !succeeded {
            return Err(DeviceError::OperationFailed(format!(
                "Could not {subcommand} {} for {bundle_id}: {}.",
                service.as_str(),
                last_error.unwrap_or_else(|| "the app may not declare that permission".into())
            )));
        }
        Ok(())
    }

    async fn list_app_permissions(
        &self,
        bundle_id: Option<&str>,
    ) -> DeviceResult<serde_json::Value> {
        self.app_permissions(bundle_id).await
    }

    async fn set_status_bar_override(
        &self,
        status_bar: Option<&StatusBarOverride>,
    ) -> DeviceResult<()> {
        check(
            &self.adb,
            &self.serial,
            &status_bar::commands(status_bar).join(" && "),
            Duration::from_secs(20),
            "updating the Android status bar",
        )
        .await
        .map(drop)
    }

    async fn simulate_memory_warning(&self) -> DeviceResult<()> {
        self.warn_of_low_memory().await
    }

    async fn device_utility(&self, request: &DeviceUtility) -> DeviceResult<String> {
        self.utility(request).await
    }

    async fn locale(&self) -> DeviceResult<DeviceLocale> {
        self.device_locale().await
    }

    async fn set_locale(&self, _locale: &DeviceLocale) -> DeviceResult<LocaleChange> {
        Err(self.language_is_fixed())
    }

    async fn diagnostic_reports(&self) -> DeviceResult<Vec<DiagnosticReport>> {
        self.crash_reports().await
    }

    async fn read_diagnostic_report(&self, id: &str) -> DeviceResult<Vec<u8>> {
        self.crash_report(id).await
    }

    async fn send_emulator_event(&self, event: &EmulatorEvent) -> DeviceResult<()> {
        if self.console_port.is_none() {
            return Err(DeviceError::Unsupported(event.unsupported_feature().into()));
        }
        let Some(command) = parse::event_command(event) else {
            return Err(DeviceError::OperationFailed(match event {
                EmulatorEvent::FingerprintTouch { .. } => {
                    "A finger on the sensor is numbered 1 to 10.".into()
                }
                EmulatorEvent::IncomingSms { .. } => "A phone number is + and 1 to 15 digits, and a message 1 to 500 characters without control characters other than a line break.".into(),
                _ => "A phone number is + and 1 to 15 digits.".into(),
            }));
        };
        self.console(&command).await?;
        if let EmulatorEvent::FingerprintTouch { .. } = event {
            tether_core::device::pause(Duration::from_millis(500)).await?;
            self.console("finger remove").await?;
        }
        Ok(())
    }
}

fn lock(state: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// `com.example.app`: letters, digits and underscores in two or more dotted parts.
/// Refuses a name that is not a package name before it reaches a command on the device: quoting
/// keeps a shell from reading it, and `pm` and `am` would still take a leading dash as an option.
fn require_package(name: &str) -> DeviceResult<()> {
    let valid = name.len() <= 255
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    if valid {
        Ok(())
    } else {
        Err(DeviceError::OperationFailed(
            "Use an Android package name, such as com.example.app. Nothing was done.".into(),
        ))
    }
}

fn is_exact_package(package: &str) -> bool {
    package.len() <= 255
        && package.split('.').count() >= 2
        && package.split('.').all(|part| {
            let mut chars = part.chars();
            chars.next().is_some_and(|c| c.is_ascii_alphabetic())
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

/// How many characters the next `input text` is given after one that typed `keys` in `took`: as many
/// as should take half the time after which Android drops them.
fn keys_at_once(keys: usize, took: Duration) -> usize {
    let each = took.as_secs_f64() / keys.max(1) as f64;
    let fit = STALE_KEY.as_secs_f64() / 2.0 / each.max(0.001);
    (fit as usize).clamp(1, parse::TEXT_COMMAND_LENGTH)
}

/// The verdict on text that did not all arrive.
fn not_arrived(typed: usize, total: usize, error: DeviceError) -> DeviceError {
    let reason = error.to_string();
    if matches!(error, DeviceError::TimedOut(_)) {
        // The device may have typed the piece and answered too late.
        return DeviceError::OperationFailed(format!(
            "At least {typed} of {total} characters were typed, and perhaps more: {reason} Read \
             the field before typing again."
        ));
    }
    if typed == 0 {
        DeviceError::OperationFailed(format!("Nothing was typed: {reason}"))
    } else {
        DeviceError::OperationFailed(format!(
            "Typed the first {typed} of {total} characters; the rest did not arrive: {reason}"
        ))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut image = image::RgbaImage::new(width, height);
        // The top-left pixel red, to tell the turns apart.
        image.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        let mut data = b"WARNING: linker noise\n".to_vec();
        DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut data), Codec::Png)
            .unwrap();
        data
    }

    #[test]
    fn turns_and_scales_a_screenshot_as_asked() {
        // A landscape screencap (shown 40×20) of a portrait 20×40 display at scale 2.
        let shot = png(40, 20);
        let request = ScreenshotRequest::new(ImageFormat::Png, ImageResolution::Native);
        let native = encode_screenshot(&shot, 3, &request, 2.0).unwrap();
        assert_eq!((native.image_width, native.image_height), (20, 40));
        assert_eq!(native.point_size, Size::new(10.0, 20.0));
        let upright = ScreenshotRequest {
            quarter_turns: 1,
            ..ScreenshotRequest::new(ImageFormat::Jpeg { quality: 0.8 }, ImageResolution::Points)
        };
        let shown = encode_screenshot(&shot, 3, &upright, 2.0).unwrap();
        assert_eq!((shown.image_width, shown.image_height), (20, 10));
        assert_eq!(shown.point_size, Size::new(20.0, 10.0));
        assert!(shown.data.starts_with(&[0xFF, 0xD8]));
        let limited = encode_screenshot(
            &shot,
            3,
            &ScreenshotRequest {
                max_long_edge: Some(10),
                ..request
            },
            2.0,
        )
        .unwrap();
        assert_eq!((limited.image_width, limited.image_height), (5, 10));
    }

    #[test]
    fn refuses_a_screencap_without_an_image() {
        let request = ScreenshotRequest::new(ImageFormat::Png, ImageResolution::Native);
        assert!(encode_screenshot(b"error: closed", 0, &request, 1.0).is_err());
    }

    #[test]
    fn maps_services_to_android_permissions() {
        assert_eq!(
            android_permissions(PrivacyService::LocationAlways, 28)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            android_permissions(PrivacyService::LocationAlways, 35)
                .unwrap()
                .len(),
            3
        );
        assert!(android_permissions(PrivacyService::Siri, 35).is_none());
        assert!(android_permissions(PrivacyService::Notifications, 32).is_none());
        assert!(android_permissions(PrivacyService::Motion, 28).is_none());
        let all = android_permissions(PrivacyService::All, 35).unwrap();
        assert!(all.contains(&"android.permission.CAMERA"));
        assert!(all.contains(&"android.permission.POST_NOTIFICATIONS"));
        assert!(all.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn accepts_only_exact_package_names() {
        assert!(is_exact_package("dev.tether.lakeside"));
        assert!(!is_exact_package("lakeside"));
        assert!(!is_exact_package("dev.tether.*"));
        assert!(!is_exact_package("dev.tether.x; rm -rf /"));
    }

    use crate::fake_adb::{FakeAdb, Reply};

    pub(crate) const PROBE: &str =
        "Physical size: 1080x2340\nPhysical density: 440\n  mCurrentRotation=ROTATION_0\napi=35\n";
    const TREE: &str = "  mCurrentRotation=ROTATION_0\n<?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy rotation=\"0\"><node index=\"0\" text=\"Sign in\" resource-id=\"\" class=\"android.widget.Button\" package=\"com.example.lakeside\" content-desc=\"\" clickable=\"true\" enabled=\"true\" bounds=\"[100,100][500,200]\" /></hierarchy>";

    fn descriptor() -> DeviceDescriptor {
        DeviceDescriptor {
            id: "TetherTest-00000000-0000-0000-0000-00000000A001".into(),
            name: "Phone (Android 15)".into(),
            kind: tether_core::model::DeviceKind::Emulator,
            platform: tether_core::model::DevicePlatform::Android,
            os_version: "15".into(),
            model_name: "Phone".into(),
            model_identifier: None,
            state: tether_core::model::DeviceState::Booted,
            backend_id: "android-host".into(),
            unavailability_reason: None,
            simulator: Default::default(),
        }
    }

    /// A session over a fake device that answers the open probe and then `answer`.
    pub async fn session_with(
        answer: impl Fn(&str) -> Reply + Send + Sync + 'static,
        grpc_port: Option<u16>,
        console_port: Option<u16>,
    ) -> (AndroidSession, FakeAdb) {
        let adb = FakeAdb::start(move |command| {
            if command.starts_with("wm size;") {
                Reply::ok(PROBE)
            } else {
                answer(command)
            }
        })
        .await;
        let session = AndroidSession::open(parts(&adb, grpc_port, console_port))
            .await
            .unwrap();
        (session, adb)
    }

    pub(crate) fn parts(
        adb: &FakeAdb,
        grpc_port: Option<u16>,
        console_port: Option<u16>,
    ) -> SessionParts {
        SessionParts {
            descriptor: descriptor(),
            adb: adb.adb(),
            serial: "emulator-5600".into(),
            grpc_port,
            grpc_token: Some("secret".into()),
            console_port,
            console_token: Some("secret".into()),
            touch_by_input: false,
            agent_dex: None,
            gate: Gate::new(None),
        }
    }

    #[tokio::test]
    async fn a_session_from_an_ended_lease_reaches_nothing_on_the_next_device() {
        let folder = std::sync::Arc::new(tempfile::tempdir().unwrap());
        let socket = folder.path().join("adb.sock");
        let first = FakeAdb::start_at(socket.clone(), folder.clone(), |command| {
            if command.starts_with("wm size;") {
                Reply::ok(PROBE)
            } else {
                Reply::ok("")
            }
        });
        let (grpc_port, grpc_calls) = crate::grpc::tests::fake_grpc("secret").await;
        let (console_port, console_seen) =
            crate::console::tests::fake_console("secret", vec![]).await;
        let session = AndroidSession::open(parts(&first, Some(grpc_port), Some(console_port)))
            .await
            .unwrap();
        assert!(session.end(Duration::from_secs(1)).await);
        // The next lease's device: same socket, same serial, same ports.
        drop(first);
        let second = FakeAdb::start_at(socket, folder, |_| Reply::ok(""));
        let before = grpc_calls.lock().unwrap().len();
        assert!(session.ui_tree().await.is_err());
        assert!(
            session
                .launch_app("com.example.lakeside", &AppLaunchOptions::default())
                .await
                .is_err()
        );
        assert!(
            session
                .send_touch(TouchPhase::Began, Point::new(1.0, 1.0))
                .await
                .is_err()
        );
        assert!(
            session
                .apply_setting(DeviceSetting::BatteryLevel(50))
                .await
                .is_err()
        );
        assert!(session.type_text("hello").await.is_err());
        assert!(second.commands().is_empty(), "{:?}", second.commands());
        assert_eq!(grpc_calls.lock().unwrap().len(), before);
        assert!(console_seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_reply_to_a_command_given_up_never_answers_the_next() {
        let (port, _) = crate::console::tests::fake_console(
            "secret",
            vec![("power display", "SLOW first"), ("gsm status", "second")],
        )
        .await;
        let (session, _adb) = session_with(|_| Reply::ok(""), None, Some(port)).await;
        let given_up =
            tokio::time::timeout(Duration::from_millis(100), session.console("power display"))
                .await;
        assert!(given_up.is_err());
        assert_eq!(session.console("gsm status").await.unwrap(), "second");
    }

    #[tokio::test]
    async fn a_call_still_waiting_when_the_lease_ends_never_connects() {
        let (port, seen) = crate::console::tests::fake_console(
            "secret",
            vec![("power display", "SLOW first"), ("gsm status", "second")],
        )
        .await;
        let (session, _adb) = session_with(|_| Reply::ok(""), None, Some(port)).await;
        let session = Arc::new(session);
        let call = |command: &'static str| {
            let session = session.clone();
            tokio::spawn(async move { session.console(command).await })
        };
        let slow = call("power display");
        tokio::time::sleep(Duration::from_millis(50)).await;
        // Passed the gate, and waits for the console the slow command holds.
        let waiting = call("gsm status");
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!session.end(Duration::from_millis(50)).await);
        // Both are over when `end` returns: whatever gets the port next hears nothing of them.
        for call in [slow, waiting] {
            let error = call.await.unwrap().unwrap_err().to_string();
            assert!(error.contains("lease of this device has ended"), "{error}");
        }
        assert!(!seen.lock().unwrap().iter().any(|line| line == "gsm status"));
    }

    #[tokio::test]
    async fn a_closed_console_is_opened_again() {
        let (port, seen) = crate::console::tests::fake_console("secret", vec![]).await;
        let (session, _adb) = session_with(|_| Reply::ok(""), None, Some(port)).await;
        session.console("gsm status").await.unwrap();
        // The emulator ends the connection ("quit" makes the fake close it).
        assert!(session.console("quit").await.is_err());
        session.console("gsm status").await.unwrap();
        assert_eq!(
            seen.lock()
                .unwrap()
                .iter()
                .filter(|line| *line == "gsm status")
                .count(),
            2
        );
    }

    #[tokio::test]
    async fn a_tree_read_after_a_tap_waits_for_the_app_to_answer() {
        let (grpc_port, _) = crate::grpc::tests::fake_grpc("secret").await;
        let (session, adb) = session_with(
            |command| {
                if command.contains("uiautomator dump") {
                    Reply::ok(TREE)
                } else {
                    Reply::ok("")
                }
            },
            Some(grpc_port),
            None,
        )
        .await;
        session.tap(Point::new(10.0, 10.0)).await.unwrap();
        let started = Instant::now();
        session.ui_tree().await.unwrap();
        assert!(
            started.elapsed() >= Duration::from_millis(100),
            "{:?}",
            started.elapsed()
        );
        assert!(adb.saw("uiautomator dump"));
        // Without a new touch there is nothing to wait for.
        let started = Instant::now();
        session.ui_tree().await.unwrap();
        assert!(started.elapsed() < TOUCH_RESPONSE + Duration::from_secs(2));
    }

    #[tokio::test]
    async fn a_route_reports_where_the_device_is() {
        let (grpc_port, calls) = crate::grpc::tests::fake_grpc("secret").await;
        let (session, _adb) = session_with(|_| Reply::ok(""), Some(grpc_port), None).await;
        let start = GeoLocation::new(59.0, 18.0);
        let end = GeoLocation::new(59.0001, 18.0);
        session.play_route(&[start, end], 1000.0).await.unwrap();
        assert_eq!(session.state().simulated_location, Some(start));
        // Skip the second between steps. The clock runs again before the step's call, whose
        // socket a paused clock would not wait for.
        tokio::time::pause();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::time::resume();
        for _ in 0..500 {
            if session.state().simulated_location == Some(end) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(session.state().simulated_location, Some(end));
        assert_eq!(calls.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn text_that_cannot_arrive_is_refused_before_anything_is_typed() {
        let (session, adb) = session_with(|_| Reply::ok(""), None, None).await;
        let error = session.type_text("café").await.unwrap_err().to_string();
        assert!(error.contains("needs Tether's Android helper"), "{error}");
        assert!(error.contains("Nothing was typed"), "{error}");
        assert!(!adb.saw("input text"), "{:?}", adb.commands());
    }

    #[tokio::test]
    async fn text_that_stops_halfway_says_how_much_arrived() {
        let (session, _adb) = session_with(
            |command| {
                if command.contains("world") {
                    Reply::failed("Error: no focus", 1)
                } else {
                    Reply::ok("")
                }
            },
            None,
            None,
        )
        .await;
        let error = session
            .type_text("hello\nworld")
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with("Typed the first 6 of 11 characters"),
            "{error}"
        );
    }

    #[test]
    fn a_late_answer_does_not_claim_that_nothing_was_typed() {
        let late = not_arrived(0, 5, DeviceError::TimedOut("sendKey".into())).to_string();
        assert!(!late.contains("Nothing was typed"), "{late}");
        assert!(late.contains("Read the field"), "{late}");
        let refused = not_arrived(0, 5, DeviceError::OperationFailed("no focus".into()));
        assert_eq!(refused.to_string(), "Nothing was typed: no focus");
    }

    #[tokio::test]
    async fn refuses_a_launch_environment_it_cannot_pass() {
        let (session, adb) = session_with(|_| Reply::ok(""), None, None).await;
        let options = AppLaunchOptions {
            environment: vec![("MODE".into(), "test".into())],
            ..AppLaunchOptions::default()
        };
        let error = session
            .launch_app("com.example.lakeside", &options)
            .await
            .unwrap_err();
        assert!(matches!(error, DeviceError::Unsupported(_)), "{error}");
        assert!(!adb.saw("am start"));
    }

    #[tokio::test]
    async fn reads_logs_by_the_devices_clock() {
        // The guest's clock is years behind this machine's.
        let (session, _adb) = session_with(
            |command| {
                if command == "date +%s" {
                    Reply::ok("1000000000\n")
                } else if command.starts_with("logcat") {
                    Reply::ok(
                        "999999000.000  100  100 I Lakeside: too old\n999999990.500  100  100 I Lakeside: sign_in failed reason=empty_fields\n",
                    )
                } else {
                    Reply::ok("")
                }
            },
            None,
            None,
        )
        .await;
        let every = LogFilter {
            minimum_level: tether_core::model::LogLevel::Info,
            ..LogFilter::default()
        };
        let entries = session
            .recent_logs(&every, Duration::from_secs(60), 10)
            .await
            .unwrap();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert!(entries[0].message.contains("sign_in failed"));
    }

    #[tokio::test]
    async fn reads_the_display_when_it_opens() {
        let (session, _adb) = session_with(|_| Reply::ok(""), None, None).await;
        let info = session.display_info().unwrap();
        assert_eq!((info.pixel_width, info.pixel_height), (1080.0, 2340.0));
        assert_eq!(info.scale, 2.75);
        assert!(!session.capabilities().contains(Capabilities::MULTI_TOUCH));
        assert!(
            !session
                .capabilities()
                .contains(Capabilities::EMULATOR_EVENTS)
        );
    }

    #[tokio::test]
    async fn touches_need_grpc_so_a_finger_is_never_left_down() {
        let (session, adb) = session_with(|_| Reply::ok(""), None, None).await;
        // `input tap` cannot be lifted by a cancelled call; without gRPC a touch is refused.
        assert!(session.tap(Point::new(100.0, 200.0)).await.is_err());
        assert!(!adb.saw("input"), "{:?}", adb.commands());
        let error = session
            .send_touches(&[TouchPoint::new(0, TouchPhase::Began, Point::new(1.0, 1.0))])
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "This device does not support streaming multi-touch input without gRPC or the Android mirror agent."
        );
    }

    #[tokio::test]
    async fn a_device_without_an_emulator_takes_touches_through_input() {
        let turned = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let is_turned = turned.clone();
        let adb = FakeAdb::start(move |command| {
            if command.starts_with("wm size;") {
                Reply::ok(PROBE)
            } else if command.contains("mCurrentRotation") {
                let turned = is_turned.load(std::sync::atomic::Ordering::SeqCst);
                Reply::ok(if turned {
                    "mCurrentRotation=ROTATION_90"
                } else {
                    "mCurrentRotation=ROTATION_0"
                })
            } else {
                Reply::ok("")
            }
        })
        .await;
        let mut parts = parts(&adb, None, None);
        parts.touch_by_input = true;
        let session = AndroidSession::open(parts).await.unwrap();
        let (scale, width) = {
            let state = session.state();
            (state.scale, state.pixel_width as i64)
        };
        let pixel = |points: f64| (points * scale).round() as i64;
        let inputs = || {
            adb.commands()
                .into_iter()
                .filter_map(|command| {
                    let at = command.find("input ")?;
                    Some(command[at..].to_owned())
                })
                .collect::<Vec<_>>()
        };
        let (x, y) = (pixel(100.0), pixel(200.0));
        session.tap(Point::new(100.0, 200.0)).await.unwrap();
        assert_eq!(inputs(), [format!("input swipe {x} {y} {x} {y} 60")]);
        for phase in [TouchPhase::Began, TouchPhase::Moved, TouchPhase::Cancelled] {
            let at = Point::new(100.0, 200.0);
            session.send_touch(phase, at).await.unwrap();
        }
        assert_eq!(
            inputs()[1..],
            ["DOWN", "MOVE", "CANCEL"].map(|event| format!("input motionevent {event} {x} {y}"))
        );
        // Android counts from the corner that is on top now.
        turned.store(true, std::sync::atomic::Ordering::SeqCst);
        session.tap(Point::new(100.0, 200.0)).await.unwrap();
        let across = width - 1 - x;
        assert_eq!(
            inputs()[4],
            format!("input swipe {y} {across} {y} {across} 60")
        );
        let second = TouchPoint::new(1, TouchPhase::Began, Point::new(1.0, 1.0));
        assert!(session.send_touches(&[second]).await.is_err());
        assert!(!session.capabilities().contains(Capabilities::MULTI_TOUCH));
    }

    #[tokio::test]
    async fn sends_touches_over_grpc_with_one_identifier_per_finger() {
        let (port, calls) = crate::grpc::tests::fake_grpc("secret").await;
        let (session, _adb) = session_with(|_| Reply::ok(""), Some(port), None).await;
        assert!(session.capabilities().contains(Capabilities::MULTI_TOUCH));
        session
            .send_touches(&[
                TouchPoint::new(0, TouchPhase::Began, Point::new(10.0, 10.0)),
                TouchPoint::new(1, TouchPhase::Began, Point::new(20.0, 20.0)),
            ])
            .await
            .unwrap();
        session
            .send_touches(&[TouchPoint::new(
                1,
                TouchPhase::Ended,
                Point::new(20.0, 20.0),
            )])
            .await
            .unwrap();
        let calls = calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|(method, _)| method == "sendTouch"));
        let expected = crate::grpc::touch_request(
            &[Touch {
                x: 55,
                y: 55,
                identifier: 2,
                pressure: 0,
            }],
            0,
        );
        assert_eq!(calls[1].1, expected);
    }

    #[tokio::test]
    async fn types_each_line_and_presses_enter_between_them() {
        let (session, adb) = session_with(|_| Reply::ok(""), None, None).await;
        session.type_text("a b\nc").await.unwrap();
        let typed: Vec<String> = adb
            .commands()
            .into_iter()
            .filter(|command| command.starts_with("input"))
            .collect();
        assert_eq!(
            typed,
            [
                "input text 'a'",
                "input text '%sb'",
                "input keyevent 66",
                "input text 'c'"
            ]
        );
    }

    #[test]
    fn a_slow_device_is_given_fewer_characters_at_once() {
        let after = |keys, millis| keys_at_once(keys, Duration::from_millis(millis));
        assert_eq!(after(1, 0), 10);
        assert_eq!(after(1, 300), 10);
        // The keyboard app answers late: Android waits 2.5 seconds for each key.
        assert_eq!(after(1, 2_500), 2);
        assert_eq!(after(2, 5_000), 2);
        assert_eq!(after(1, 9_000), 1);
        // It has started.
        assert_eq!(after(2, 400), 10);
    }

    #[tokio::test]
    async fn text_android_may_have_dropped_for_its_age_is_not_called_typed() {
        let (mut session, adb) = session_with(|_| Reply::ok(""), None, None).await;
        session.stale_after = Duration::ZERO;
        let error = session.type_text("a\nb").await.unwrap_err().to_string();
        assert!(
            error.starts_with("At least 0 of 3 characters were typed"),
            "{error}"
        );
        assert!(error.contains("10 seconds old"), "{error}");
        assert!(!adb.saw("input keyevent 66"), "{:?}", adb.commands());
    }

    #[tokio::test]
    async fn text_does_not_go_through_the_emulators_keyboard() {
        let (port, calls) = crate::grpc::tests::fake_grpc("secret").await;
        let (session, adb) = session_with(|_| Reply::ok(""), Some(port), None).await;
        session.type_text("someone@example.com").await.unwrap();
        assert!(calls.lock().unwrap().is_empty());
        for piece in ["'s'", "'omeone@exa'", "'mple.com'"] {
            assert!(adb.saw(&format!("input text {piece}")), "{piece}");
        }
    }

    #[tokio::test]
    async fn a_failed_command_says_what_failed() {
        let (session, _adb) = session_with(
            |command| {
                if command.starts_with("input text") {
                    Reply::failed("Error: no focused window", 1)
                } else {
                    Reply::ok("")
                }
            },
            None,
            None,
        )
        .await;
        let error = session.type_text("x").await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "Nothing was typed: Failed typing: Error: no focused window"
        );
    }

    #[tokio::test]
    async fn hides_the_keyboard_only_when_android_says_it_shows() {
        let (session, _adb) = session_with(|_| Reply::ok("nothing here"), None, None).await;
        assert_eq!(
            session.hide_keyboard().await.unwrap_err().to_string(),
            "This device does not support telling whether the keyboard is showing on this Android version."
        );
        let (session, _adb) = session_with(|_| Reply::ok("  mInputShown=false"), None, None).await;
        assert_eq!(
            session.hide_keyboard().await.unwrap(),
            KeyboardDismissal::NotShown
        );
    }

    #[tokio::test]
    async fn refuses_files_that_are_not_apks() {
        let (session, adb) = session_with(|_| Reply::ok(""), None, None).await;
        let error = session
            .install_app(Path::new("/tmp/App.ipa"))
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "This device does not support installing .ipa files on Android (use an .apk)."
        );
        let error = session
            .install_app(Path::new("/tmp/archive"))
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("installing this file on Android")
        );
        assert!(!adb.saw("install"));
    }

    #[tokio::test]
    async fn launches_the_launcher_activity_and_reports_its_process() {
        let (session, adb) = session_with(
            |command| match command {
                c if c.starts_with("cmd package resolve-activity") => {
                    Reply::ok("priority=0\ndev.tether.lakeside/.MainActivity\n")
                }
                c if c.starts_with("am start") => Reply::ok("Status: ok\nLaunchState: COLD\n"),
                c if c.starts_with("pidof") => Reply::ok("4242\n"),
                _ => Reply::ok(""),
            },
            None,
            None,
        )
        .await;
        let options = AppLaunchOptions {
            arguments: vec!["--demo".into(), "a,b".into()],
            ..AppLaunchOptions::default()
        };
        let pid = session
            .launch_app("dev.tether.lakeside", &options)
            .await
            .unwrap();
        assert_eq!(pid, Some(4242));
        assert!(
            adb.saw("am start -W -n 'dev.tether.lakeside/.MainActivity' --esa tether.arguments '--demo,a\\,b'"),
            "{:?}",
            adb.commands()
        );
    }

    #[tokio::test]
    async fn a_package_without_a_launcher_is_refused() {
        let (session, _adb) = session_with(|_| Reply::ok("No activity found\n"), None, None).await;
        let error = session
            .launch_app("dev.example.none", &AppLaunchOptions::default())
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "dev.example.none is not installed or has no launcher activity."
        );
    }

    fn clearing(listing: &'static str, all: &'static str) -> impl Fn(&str) -> Reply + Send + Sync {
        move |command| match command {
            "am get-current-user" => Reply::ok("0\n"),
            c if c.starts_with("pm list packages -3 -U") => Reply::ok(listing),
            c if c.starts_with("pm list packages -U") => Reply::ok(all),
            c if c.starts_with("pm clear") => Reply::ok("Success\n"),
            _ => Reply::ok(""),
        }
    }

    #[tokio::test]
    async fn clears_the_data_of_an_app_with_its_own_user_id() {
        let listing =
            "package:dev.tether.lakeside uid:10123\npackage:com.example.other uid:10124\n";
        let (session, adb) = session_with(clearing(listing, listing), None, None).await;
        session.clear_app_data("dev.tether.lakeside").await.unwrap();
        assert!(adb.saw("pm clear --user 0 'dev.tether.lakeside'"));
    }

    #[tokio::test]
    async fn will_not_clear_an_app_that_shares_its_user_id() {
        // Without the check that the uid has one owner, this would clear both apps' data.
        let listing =
            "package:dev.tether.lakeside uid:10123\npackage:com.example.shared uid:10123\n";
        let (session, adb) = session_with(clearing(listing, listing), None, None).await;
        let error = session
            .clear_app_data("dev.tether.lakeside")
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Only an installed, non-system app with its own user ID can have its data cleared."
        );
        assert!(!adb.saw("pm clear"));
        // A system user ID is refused too.
        let system = "package:dev.tether.lakeside uid:1000\n";
        let (session, adb) = session_with(clearing(system, system), None, None).await;
        assert!(session.clear_app_data("dev.tether.lakeside").await.is_err());
        assert!(!adb.saw("pm clear"));
        // And a pattern instead of a package never reaches the device.
        let (session, adb) = session_with(clearing(system, system), None, None).await;
        assert!(matches!(
            session.clear_app_data("dev.tether.*").await,
            Err(DeviceError::Unsupported(_))
        ));
        assert!(
            adb.commands()
                .iter()
                .all(|command| command.starts_with("wm size;"))
        );
    }

    #[tokio::test]
    async fn a_name_that_is_no_package_never_reaches_the_device() {
        let (session, adb) = session_with(|_| Reply::ok(""), None, None).await;
        for name in [
            "",
            "-k",
            "--user",
            "com.example.app; reboot",
            "com.example app",
            "com.example.$(id)",
            "/data/local/tmp/app.apk",
            "com.example/.Main",
        ] {
            let launched = session.launch_app(name, &AppLaunchOptions::default()).await;
            let terminated = session.terminate_app(name).await;
            let removed = session.uninstall_app(name).await;
            let reset = session
                .change_permission(PermissionChange::Reset, PrivacyService::Camera, Some(name))
                .await;
            let granted = session
                .change_permission(PermissionChange::Grant, PrivacyService::Camera, Some(name))
                .await;
            assert!(launched.is_err(), "{name:?}");
            assert!(terminated.is_err(), "{name:?}");
            assert!(removed.is_err(), "{name:?}");
            assert!(reset.is_err(), "{name:?}");
            assert!(granted.is_err(), "{name:?}");
            assert!(session.clear_app_data(name).await.is_err(), "{name:?}");
        }
        assert!(
            adb.commands()
                .iter()
                .all(|command| command.starts_with("wm size;")),
            "{:?}",
            adb.commands()
        );
        session.terminate_app("com.example.app_1").await.unwrap();
        assert!(adb.saw("am force-stop 'com.example.app_1'"));
    }

    #[tokio::test]
    async fn grants_each_android_permission_of_a_service() {
        let (session, adb) = session_with(
            |command| {
                if command.contains("BACKGROUND") {
                    Reply::failed("not a changeable permission", 255)
                } else {
                    Reply::ok("")
                }
            },
            None,
            None,
        )
        .await;
        session
            .change_permission(
                PermissionChange::Grant,
                PrivacyService::LocationAlways,
                Some("dev.tether.lakeside"),
            )
            .await
            .unwrap();
        assert!(adb.saw("pm grant 'dev.tether.lakeside' android.permission.ACCESS_FINE_LOCATION"));
        let error = session
            .change_permission(
                PermissionChange::Grant,
                PrivacyService::Siri,
                Some("dev.tether.lakeside"),
            )
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "This device does not support changing the siri permission on Android."
        );
        let error = session
            .change_permission(PermissionChange::Grant, PrivacyService::Microphone, None)
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Name an Android package to grant microphone permission for."
        );
    }

    #[tokio::test]
    async fn sends_an_sms_through_the_console_and_refuses_a_bad_number() {
        let (port, seen) = crate::console::tests::fake_console("secret", vec![]).await;
        let (session, _adb) = session_with(|_| Reply::ok(""), None, Some(port)).await;
        assert!(
            session
                .capabilities()
                .contains(Capabilities::EMULATOR_EVENTS)
        );
        session
            .send_emulator_event(&EmulatorEvent::IncomingSms {
                number: "+15550100".into(),
                text: "Hello".into(),
            })
            .await
            .unwrap();
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            ["sms send +15550100 Hello"]
        );
        assert!(
            session
                .send_emulator_event(&EmulatorEvent::IncomingCall {
                    number: "+1; kill".into(),
                })
                .await
                .is_err()
        );
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn without_a_console_settings_say_why() {
        let (session, _adb) = session_with(|_| Reply::ok(""), None, None).await;
        let error = session
            .apply_setting(DeviceSetting::BatteryLevel(50))
            .await
            .unwrap_err();
        assert!(matches!(error, DeviceError::Unsupported(_)));
        let support = session.settings_support().await;
        assert_eq!(
            support.entries.get(&SettingKey::NetworkSpeed),
            Some(&SettingSupport::Unsupported(NO_CONSOLE.into()))
        );
    }
}
